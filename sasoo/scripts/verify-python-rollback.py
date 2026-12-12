"""Exercise the real Rust rollback CLI and Python HTTP readers on one disposable library."""

from __future__ import annotations

import argparse
import base64
import json
import os
import runpy
import secrets
import shutil
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
from contextlib import closing, contextmanager
from io import BytesIO
from pathlib import Path

import httpx
from PIL import Image

HERE = Path(__file__).resolve().parent
helpers = runpy.run_path(str(HERE / "compare-backends.py"))
sha, request, rust_server = (helpers[key] for key in ("sha", "request", "listener"))
PDF = helpers["PDF"]
CORE = ("screening", "citation", "visual", "recipe", "deep_dive")
PHASES = sorted((*CORE, "synthesis", "visualization"))
API = "/api/analysis/1/"

# Use the shipped entry point with network access, dotenv and OS credential access disabled.
PYTHON_START = """
import sys, runpy, dotenv, keyring
from keyring.backends.null import Keyring
keyring.set_keyring(Keyring())
dotenv.load_dotenv = lambda *a, **kw: False
def offline(event, args):
    if event in {'socket.connect','socket.getaddrinfo'}:
        raise RuntimeError("Unexpected outbound connection")
sys.addaudithook(offline)
sys.path.insert(0,sys.argv.pop(1))
runpy.run_module("main",run_name="__main__")
"""


def digest(value):
    return sha(
        json.dumps(
            value, sort_keys=True, ensure_ascii=False, separators=(",", ":")
        ).encode()
    )


@contextmanager
def python_server(root, auth, stop):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = str(sock.getsockname()[1])
    env = {
        "HOME": str(root),
        "PATH": os.defpath,
        "SASOO_APP_DATA_ROOT": str(root),
        "SASOO_ENV": "production",
        "SASOO_API_TOKEN": auth,
        "SASOO_SHUTDOWN_TOKEN": stop,
        "PYTHON_KEYRING_BACKEND": "keyring.backends.null.Keyring",
    }
    command = [
        sys.executable,
        "-B",
        "-c",
        PYTHON_START,
        str(HERE.parent / "backend"),
        "--host",
        "127.0.0.1",
        "--port",
        port,
    ]
    with (
        subprocess.Popen(command, cwd=root, env=env, stdout=subprocess.DEVNULL) as proc,
        httpx.Client(
            base_url=f"http://127.0.0.1:{port}", timeout=30, trust_env=False
        ) as client,
    ):
        try:
            for _ in range(400):
                if proc.poll() is not None:
                    raise RuntimeError("FastAPI stopped before readiness")
                try:
                    if client.get("/health").status_code == 200:
                        break
                except httpx.ConnectError:
                    pass
                time.sleep(0.05)
            else:
                raise TimeoutError("FastAPI readiness")
            client.headers["Authorization"] = "Bearer " + auth
            assert (
                Path(client.get("/").json()["library_path"]).resolve()
                == root / "library"
            )
            yield client, proc
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=10)


def shutdown(client, proc, stop):
    result = request(client, "POST", "/shutdown", headers={"X-Shutdown-Token": stop})
    assert result[0] == 200 and proc.wait(timeout=15) == 0


def snapshot(root):
    with closing(
        sqlite3.connect((root / "sasoo.db").as_uri() + "?mode=ro", uri=True)
    ) as db:
        assert db.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
        rows = db.execute("""SELECT id,phase,input_hash,result,model_used,tokens_in,tokens_out,cost_usd
           FROM analysis_results WHERE paper_id=1 ORDER BY phase,id""").fetchall()
        usage = {
            table: db.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0]
            for table in (
                "runtime_requests",
                "runtime_usage_events",
                "runtime_executions",
            )
        }
        return {
            "phases": [row[1] for row in rows],
            "row_count": len(rows),
            "export_count": sum(
                (row[2] or "").startswith("rust-export:") for row in rows
            ),
            "rows_sha256": digest(rows),
            "ledger": usage,
            "png_count": len(list((root / "library").glob("*/paperbanana/*.png"))),
        }


def read(client, path):
    response = client.get(path)
    response.raise_for_status()
    return response.json()


def python_checks(root, auth, stop, expected, png):
    with python_server(root, auth, stop) as (client, proc):
        status = read(client, API + "status")
        results = read(client, API + "results")
        viz = read(client, API + "visualizations")
        image = next(item for item in viz["items"] if item["tool"] == "paperbanana")
        incomplete = {
            i["stage"]: i["reason"]
            for i in status["completion_checks"]
            if i["status"] not in ("completed", "skipped")
        }
        print(
            "Python",
            status["overall_status"],
            status["progress_pct"],
            incomplete,
            flush=True,
        )
        assert (
            status["overall_status"] == "completed"
            and status["progress_pct"] == 100
            and not incomplete
        )
        assert results["status"]["overall_status"] == "completed"
        actual = {key: results[key] for key in CORE}
        assert actual == expected and all(actual.values())
        assert read(client, API + "recipe")["recipe"] == actual["recipe"]
        assert client.get("/api/papers/1/pdf").content == PDF
        url = image["image_url"]
        assert url.startswith("/static/library/")
        blob = client.get(url)
        assert blob.status_code == 200 and blob.headers["content-type"].startswith(
            "image/png"
        )
        assert blob.content == png
        with Image.open(BytesIO(blob.content)) as decoded:
            decoded.verify()
            size = list(decoded.size)
        costs = read(client, "/api/settings/cost")["totals"]
        shutdown(client, proc, stop)
        return {
            "status": status["overall_status"],
            "progress_pct": status["progress_pct"],
            "checks": {i["stage"]: i["status"] for i in status["completion_checks"]},
            "core_sha256": digest(actual),
            "pdf_sha256": sha(PDF),
            "image_sha256": sha(blob.content),
            "image_size_px": size,
            "image_http_status": blob.status_code,
            "cost_totals": costs,
        }


def execute(root, binary, export):
    cassette = Path("synthetic/uploads") / sha(PDF)
    (root / cassette).mkdir(parents=True)
    for filename in (
        ".synthetic-replay",
        "source.pdf",
        "config.json",
        "document.json",
        "full_text.txt",
        "responses.json",
        "options.json",
        "visual.json",
    ):
        shutil.copyfile(export / cassette / filename, root / cassette / filename)
    (root / ".sasoo-rust-development").write_text("isolated-replay-v1\n")
    (root / ".sasoo-rust-isolated-fixture").write_text("synthetic-only\n")
    auth, stop = secrets.token_hex(32), secrets.token_hex(32)
    with rust_server(root, binary, auth, stop) as (client, proc):
        status, _, upload = request(client, "POST", "/api/papers/upload", PDF)
        assert status == 201 and upload["id"] == 1
        assert request(client, "POST", API + "run")[0] == 202
        for _ in range(500):
            results = read(client, API + "results")
            if results["status"]["overall_status"] == "completed":
                break
            time.sleep(0.08)
        else:
            raise TimeoutError("Rust analysis did not complete")
        expected = {k: results["current_results"][k] for k in CORE}
        plan = read(client, API + "visualizations")
        image = next(item for item in plan["items"] if item["tool"] == "paperbanana")
        assert image["image_url"].startswith("data:image/png;base64,")
        png = base64.b64decode(image["image_url"].split(",", 1)[1], validate=True)
        shutdown(client, proc, stop)
    before = snapshot(root)
    assert before["export_count"] == 0
    evidence = {
        "rust_binary_sha256": sha(binary.read_bytes()),
        "driver_sha256": sha(Path(__file__).read_bytes()),
        "rust_core_sha256": digest(expected),
        "rust_inline_png_sha256": sha(png),
        "before": before,
        "passes": [],
    }
    env = {
        "HOME": str(root),
        "SASOO_ENV": "development",
        "SASOO_RUST_ISOLATED_ROOT": str(root),
        "SASOO_APP_DATA_ROOT": str(root),
    }
    for _ in range(2):
        subprocess.run(
            [binary, "--prepare-python-rollback"],
            cwd=root,
            env=env,
            check=True,
            timeout=45,
        )
        after = snapshot(root)
        print("CLI", after, flush=True)
        assert (
            after["ledger"] == before["ledger"]
            and after["phases"] == PHASES
            and after["export_count"] == 7
        )
        observed = python_checks(root, auth, stop, expected, png)
        assert snapshot(root) == after
        evidence["passes"].append({"post_cli": after, "python_http": observed})
    assert evidence["passes"][0] == evidence["passes"][1]
    return evidence


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("--binary", "--export", "--out"):
        parser.add_argument(option, type=Path, required=True)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="sasoo-rollback-") as tmp:
        directory = Path(tmp).resolve()
        binary = directory / "sasoo-backend"
        shutil.copy2(args.binary, binary)
        evidence = execute(directory / "rust", binary, args.export)
    args.out.mkdir(parents=True, exist_ok=True)
    (args.out / "roundtrip.json").write_text(
        json.dumps(evidence, ensure_ascii=False, indent=2) + "\n"
    )


if __name__ == "__main__":
    main()

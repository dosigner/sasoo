"""Use the native upload sandbox, then restart offline for analysis and edits."""

import base64
import hashlib
import json
import secrets
import shutil
import socket
import sqlite3
import subprocess
import sys
import time
import uuid
from contextlib import closing, contextmanager
from pathlib import Path

import httpx

binary, root, out = (Path(x).resolve() for x in sys.argv[1:4])


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


@contextmanager
def serve(d, offline):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    key, stop = secrets.token_hex(24), secrets.token_hex(24)
    env = {
        "HOME": str(d),
        "SASOO_RUST_ISOLATED_ROOT": str(d),
        "SASOO_RUST_DEV_RUNTIME": "1",
        "SASOO_API_TOKEN": key,
        "SASOO_SHUTDOWN_TOKEN": stop,
    }
    cmd = [binary, "--host", "127.0.0.1", "--port", str(port)]
    if offline:
        cmd = [
            "sandbox-exec",
            "-p",
            '(version 1)(allow default)(deny network-outbound)(allow network-outbound (remote ip "localhost:*"))',
            *cmd,
        ]
    p = subprocess.Popen(cmd, cwd=d, env=env)
    try:
        with httpx.Client(
            base_url=f"http://127.0.0.1:{port}",
            headers={"Authorization": "Bearer " + key},
            trust_env=False,
            timeout=160,
        ) as c:
            for _ in range(200):
                if p.poll() is not None:
                    raise RuntimeError("server exited")
                try:
                    if c.get("/health").is_success:
                        break
                except httpx.ConnectError:
                    time.sleep(0.05)
            yield c
            c.post("/shutdown", headers={"x-shutdown-token": stop})
            assert p.wait(timeout=15) == 0
    finally:
        if p.poll() is None:
            p.terminate()
            p.wait(timeout=10)


api = "/api/analysis/1"


def observe(c):
    status = c.get(api + "/status").raise_for_status().json()
    data = c.get(api + "/results").raise_for_status().json()
    s = data["status"]
    assert status == s
    detail = c.get("/api/papers/1").raise_for_status().json()
    filtered = (
        c.get("/api/papers?status=" + s["overall_status"]).raise_for_status().json()
    )
    viz = c.get(api + "/visualizations").raise_for_status().json()
    html = next(item for item in viz["items"] if item["tool"] == "html")
    return {
        "overall": s["overall_status"],
        "progress": s["progress_pct"],
        "checks": {v["stage"]: v["status"] for v in s["completion_checks"]},
        "detail": detail["status"],
        "filter_count": filtered["total"],
        "completed_count": filtered["completed_count"],
        "html": (html.get("execution_check") or {}).get("status"),
        "core": s["analysis_core_status"],
    }


def run(src, dest):
    d = dest / "rust"
    d.mkdir()
    (d / ".sasoo-rust-isolated-fixture").write_text("synthetic-only\n")
    (d / ".sasoo-rust-development").write_text("isolated-replay-v1\n")
    cas = src / "cassette"
    raw = (cas / "source.pdf").read_bytes()
    digest = sha(raw)
    with serve(d, False) as c:
        response = c.post(
            "/api/papers/upload",
            files={"file": ("source.pdf", raw, "application/pdf")},
            headers={"x-sasoo-pdf-operation-id": str(uuid.uuid4())},
        )
        assert response.status_code == 201 and response.json()["text_ready"], (
            response.text[:160]
        )
        assert sha(c.get("/api/papers/1/pdf").content) == digest
        (dest / "extracted.txt").write_text(response.json()["authors"] or "")
        if (src / "authors.txt").exists():
            authors = (src / "authors.txt").read_text()
            change = c.patch("/api/papers/1", json={"authors": authors})
            assert change.status_code == 200 and change.json()["authors"] == authors

    shutil.copytree(cas, d / "synthetic/uploads" / digest)
    with serve(d, True) as c:
        run = c.post(api + "/run")
        assert run.status_code == 202, run.text[:200]
        for _ in range(1200):
            result = c.get(api + "/results").raise_for_status().json()
            if result["status"]["overall_status"] != "running":
                break
            time.sleep(0.1)
        print(
            src.name,
            result["status"]["runtime_state"],
            result["status"]["overall_status"],
            flush=True,
        )
        assert result["status"]["analysis_core_status"] == "completed", result[
            "status"
        ]["completion_checks"]
        (dest / "local.json").write_text(json.dumps(result["current_results"]))
        plan = c.get(api + "/visualizations").raise_for_status().json()
        items = plan["items"]
        png = next(x["image_url"] for x in items if x["tool"] == "paperbanana")
        image = sha(base64.b64decode(png.split(",")[1]))
        target = next(x for x in items if x["tool"] == "html")
        states = [observe(c)]
        report = {
            "run_token": plan["run_token"],
            "html_sha256": sha(target["html_code"].encode()),
            "status": "failed",
            "issues": [],
        }
        path = api + f"/visualizations/{target['id']}/html-check"
        assert c.post(path, json={**report, "html_sha256": "0" * 64}).status_code == 409
        for stage in ("failed", "passed", "timeout", "passed"):
            c.post(path, json={**report, "status": stage}).raise_for_status()
            states.append(observe(c))
    with serve(d, True) as c:
        states.append(observe(c))
        again = c.get(api + "/visualizations").raise_for_status().json()
        assert again["run_token"] == plan["run_token"]
    with closing(
        sqlite3.connect((d / "sasoo.db").as_uri() + "?mode=ro", uri=True)
    ) as db:
        requests = db.execute("SELECT COUNT(*) FROM runtime_requests").fetchone()[0]
        hashes = {}
        for key, path, h in db.execute(
            "SELECT resource_key,relative_path,artifact_sha256 FROM runtime_artifact_versions"
        ):
            assert sha((d / "analysis-artifacts" / path).read_bytes()) == h
            hashes[key] = h
    return {
        "states": states,
        "pdf": digest,
        "tools": sorted(x["tool"] for x in items),
        "png": image,
        "requests": requests,
        "hashes": hashes,
    }


for name in sys.argv[4:]:
    dest = out / name
    dest.mkdir(parents=True)
    (dest / "rust.json").write_text(json.dumps(run(root / name, dest), indent=2))

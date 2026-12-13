"""Run inside sandbox-exec with a fresh HOME. Export only hashes and status."""

import asyncio
import errno
import hashlib
import inspect
import json
import os
import secrets
import shutil
import socket
import sqlite3
import subprocess
import sys
import time
from contextlib import closing
from pathlib import Path

import httpx

main = Path(__file__).resolve().parents[4]
folder = Path(sys.argv[1]).resolve()
base = Path.cwd()
assert not list(base.iterdir()) and base == Path.home()
with socket.socket() as s:
    s.settimeout(1)
    assert s.connect_ex(("192.0.2.1", 443)) == errno.EPERM
cas = folder / "cassette"
pdf = (cas / "source.pdf").read_bytes()


def sha(b):
    return hashlib.sha256(b).hexdigest()


def digest(v):
    return sha(
        json.dumps(
            v, ensure_ascii=False, sort_keys=True, separators=(",", ":")
        ).encode()
    )


assert sha(pdf) == sha((folder / "input.pdf").read_bytes())
responses = json.loads((cas / "responses.json").read_text())
wires = [json.loads(x["body"]) for x in responses]
phases = ["screening", "citation", "visual", "recipe", "deep_dive", "synthesis"]


def name(b):
    return b["id"].split("-")[0].replace("deep", "deep_dive")


expected = [name(w) for w in wires]
assert len(set(expected)) == len(expected)


def rust():
    root = base / "rust"
    root.mkdir()
    (root / ".sasoo-rust-isolated-fixture").write_text("synthetic-only\n")

    shutil.copytree(cas, root / "synthetic/papers/1")
    subprocess.run([folder.parents[1] / "g2_seed", "--exact", "seed"], check=True)
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    key = secrets.token_hex(24)
    stop = secrets.token_hex(24)
    env = {
        "HOME": str(root),
        "SASOO_RUST_ISOLATED_ROOT": str(root),
        "SASOO_RUST_SYNTHETIC_REPLAY": "1",
        "SASOO_API_TOKEN": key,
        "SASOO_SHUTDOWN_TOKEN": stop,
    }
    p = subprocess.Popen(
        [folder.parents[1] / "sasoo-backend", "--host", "127.0.0.1", "--port", str(port)],
        cwd=root,
        env=env,
    )
    try:
        with httpx.Client(
            base_url=f"http://127.0.0.1:{port}",
            headers={"Authorization": "Bearer " + key},
            trust_env=False,
            timeout=160,
        ) as c:
            for _ in range(200):
                if p.poll() is not None:
                    raise RuntimeError("Rust startup")
                try:
                    if c.get("/health").is_success:
                        break
                except httpx.ConnectError:
                    time.sleep(0.05)
            api = "/api/analysis/1"
            run = c.post(api + "/run")
            if run.status_code != 202:
                raise RuntimeError(run.text[:250])
            for _ in range(900):
                result = c.get(api + "/results")
                data = result.json()
                status = data["status"]
                if (
                    status["runtime_state"]
                    in ("completed", "failed", "cancelled", "error", "partial")
                    or status["analysis_core_status"] == "completed"
                ):
                    break
                time.sleep(0.1)
            with closing(
                sqlite3.connect((root / "sasoo.db").as_uri() + "?mode=ro", uri=True)
            ) as db:
                files = {}
                by_stage = {}
                for k, path, h in db.execute(
                    "SELECT resource_key,relative_path,artifact_sha256 FROM runtime_artifact_versions"
                ):
                    raw = (root / "analysis-artifacts" / path).read_bytes()
                    assert sha(raw) == h
                    files[k] = h
                    record = json.loads(raw)
                    if record.get("phase") in phases:
                        by_stage[record["phase"]] = [
                            record[x] for x in ("tokens_in", "tokens_out", "cost_usd")
                        ]
                        assert digest(json.loads(record["result"])) == digest(
                            data["current_results"][record["phase"]]
                        )
                requests = db.execute(
                    "SELECT count(*) FROM runtime_requests"
                ).fetchone()[0]
            c.post("/shutdown", headers={"x-shutdown-token": stop})
            p.wait(timeout=15)
            return {
                "http": [run.status_code, result.status_code],
                "state": status["runtime_state"],
                "overall": status["overall_status"],
                "core": status["analysis_core_status"],
                "checks": {
                    x["stage"]: x["status"] for x in status["completion_checks"]
                },
                "files": files,
                "by_stage": by_stage,
                "requests": requests,
                "usage": [
                    status[k]
                    for k in ("total_tokens_in", "total_tokens_out", "total_cost_usd")
                ],
            }, data["current_results"]
    finally:
        if p.poll() is None:
            p.terminate()
            p.wait(timeout=10)


async def python():
    import dotenv
    import keyring

    dotenv.load_dotenv = lambda *a, **kw: False

    def deny(*a, **kw):
        raise PermissionError("no keyring")

    keyring.get_password = keyring.set_password = keyring.delete_password = deny
    root = base / "python"
    os.environ.update(SASOO_APP_DATA_ROOT=str(root), SASOO_ENV="production")
    sys.path.insert(0, str(main / "sasoo/backend"))
    import main as app
    from models import database as db
    from services import analysis_execution as ex
    from services import document_context

    assert app.app and db.get_library_root() == root / "library"
    paper = root / "library/Synthetic"
    paper.mkdir(parents=True)
    (paper / "source.pdf").write_bytes(pdf)
    text = (cas / "full_text.txt").read_text()
    visual = json.loads((cas / "visual.json").read_text())
    calls = []

    async def provider(*a, **kw):
        return "openai"

    async def snapshot(*a, **kw):
        return visual["contract"], visual["figures"], visual["tables"]

    async def no_items(*a, **kw):
        return []

    async def replay(contents, **kw):
        frame = inspect.currentframe().f_back
        while frame and frame.f_code.co_name not in ["_run_" + ph for ph in phases]:
            frame = frame.f_back
        if not frame:
            raise RuntimeError("Unmapped phase")
        stage = frame.f_code.co_name[5:]
        calls.append([stage, kw.get("model")])
        if stage not in expected or sum(x[0] == stage for x in calls) > 1:
            raise RuntimeError("Missing response for " + stage)
        b = wires[expected.index(stage)]
        u = b["usage"]
        return {
            "text": b["output"][0]["content"][0]["text"],
            "model": b["model"],
            "tokens_in": u["input_tokens"],
            "tokens_out": u["output_tokens"],
            "tokens_cached": u["input_tokens_details"]["cached_tokens"],
            "tokens_cache_write": 0,
            "interaction_id": b["id"],
            "response_status": b["status"],
            "usage_complete": True,
        }

    ex.active_provider = ex.provider_for_role = provider
    ex.call_interaction = replay
    ex.load_or_build_document_context = lambda _: (
        document_context.build_document_context_from_text(text)
    )
    ex._load_visual_snapshot = snapshot
    ex.schedule_paper_artifacts_refresh = ex._run_visualization_items = no_items
    await db.init_db()
    try:
        await db.execute_insert(
            "INSERT INTO papers(id,title,folder_name) VALUES(1,'Synthetic','Synthetic')",
            (),
        )
        for f in visual["figures"]:
            await db.execute_insert(
                "INSERT INTO figures(paper_id,figure_num,quality,confidence,resolver_version) VALUES(1,?,?,?,?)",
                tuple(
                    f[k]
                    for k in ("figure_num", "quality", "confidence", "resolver_version")
                ),
            )
        await ex.run_full_analysis(1)
        rows = await db.fetch_all("SELECT * FROM analysis_results ORDER BY id")
        checks = ex._completion_checks(
            await ex.get_latest_completed_phase_rows(1), "Synthetic"
        )
        for row in rows:
            if row["phase"] == "error":
                print(json.loads(row["result"])["traceback"][-600:])
        return {
            "calls": calls,
            "overall": (await db.fetch_one("SELECT status FROM papers WHERE id=1"))[
                "status"
            ],
            "checks": {x["stage"]: x["status"] for x in checks},
            "usage": [
                sum(row[k] for row in rows)
                if all(row[k] is not None for row in rows)
                else None
                for k in ("tokens_in", "tokens_out", "cost_usd")
            ],
            "by_stage": {
                row["phase"]: [row[k] for k in ("tokens_in", "tokens_out", "cost_usd")]
                for row in rows
            },
        }, {
            row["phase"]: json.loads(row["result"])
            for row in rows
            if row["phase"] in phases
        }
    finally:
        await db.close_db()


py, a = asyncio.run(python())
print("py", py, flush=True)
rs, b = rust()
print("rs", rs, flush=True)


def fields(x, y):
    if not isinstance(x, dict) or not isinstance(y, dict):
        return ["$"] if x != y else []
    return sorted(
        k
        for k in x.keys() | y.keys()
        if k not in x or k not in y or digest(x[k]) != digest(y[k])
    )


diff = {
    k: {
        "python": digest(a[k]) if k in a else None,
        "rust": digest(b[k]) if k in b else None,
        "fields": fields(a.get(k), b.get(k)),
    }
    for k in phases
}


def paths(x, y, path=""):
    if isinstance(x, dict) and isinstance(y, dict):
        return set().union(
            *(
                paths(x[k], y[k], path + "." + k)
                if k in x and k in y
                else {path + "." + k + (" [Rust only]" if k in y else " [Python only]")}
                for k in x.keys() | y.keys()
            )
        )
    if isinstance(x, list) and isinstance(y, list) and len(x) == len(y):
        return set().union(*(paths(i, j, path + "[]") for i, j in zip(x, y)))
    return set() if digest(x) == digest(y) else {path}


# Diagnostic projection only. Always keep the unmodified hashes and paths.
def project(value, path):
    extras = {
        "citation.top_cited[]": {"evidence_page", "evidence_status"},
        "citation.top_cited[].cite_contexts[]": {"evidence_page", "evidence_status"},
        "recipe.parameters[]": {"evidence_status"},
        "visual": {
            "visual_snapshot_origin",
            "visual_snapshot_sha256",
            "visual_source_sha256",
            "visual_state",
        },
    }
    if isinstance(value, dict):
        return {
            k: project(v, path + "." + k)
            for k, v in value.items()
            if k not in extras.get(path, set())
        }
    if isinstance(value, list):
        return [project(v, path + "[]") for v in value]
    return value


for stage in phases:
    diff[stage]["projected_rust"] = digest(project(b[stage], stage))
    diff[stage]["paths"] = sorted(paths(a.get(stage), b.get(stage)))
report = {
    "paper": folder.name,
    "response_hashes": [sha(e["body"].encode()) for e in responses],
    "recipe_evidence": [v.get("evidence_status") for v in b["recipe"]["parameters"]],
    "screening_type": a["screening"].get("paper_type"),
    "source": sha(pdf),
    "pages": len(json.loads((cas / "document.json").read_text())["pages"]),
    "inputs": {
        k: sha((cas / k).read_bytes())
        for k in ("config.json", "full_text.txt", "visual.json", "responses.json")
    },
    "expected": expected,
    "python": py,
    "rust": rs,
    "diff": diff,
    "egress": "EPERM",
}
(base / "result.json").write_text(json.dumps(report, indent=2, ensure_ascii=False))

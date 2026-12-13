"""Run inside sandbox-exec with a fresh HOME. Export only hashes and status."""

import asyncio
import base64
import errno
import hashlib
import inspect
import json
import os
import secrets
import socket
import sys
from pathlib import Path
from types import SimpleNamespace

import httpx

main = Path(sys.argv[2]).resolve()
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


responses = json.loads((cas / "responses.json").read_text())
wires = [json.loads(x["body"]) for x in responses]
phases = ["screening", "citation", "visual", "recipe", "deep_dive", "synthesis"]


def name(b):
    return b["id"].split("-")[0].replace("deep", "deep_dive")


expected = [name(w) for w in wires]
assert len(set(expected)) == len(expected)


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

    text = (cas / "full_text.txt").read_text()
    visual = json.loads((cas / "visual.json").read_text())
    calls = []

    async def provider(*a, **kw):
        return "openai"

    async def snapshot(*a, **kw):
        return visual["contract"], visual["figures"], visual["tables"]

    async def no_items(*a, **kw):
        return []

    from services.viz import figure_gen

    async def image(*args, **kw):
        png = paper / "paperbanana" / "method.png"
        png.parent.mkdir(exist_ok=True)
        png.write_bytes(base64.b64decode(wires[-1]["steps"][0]["content"][0]["data"]))
        return SimpleNamespace(
            path=str(png), provider="fixture", cost_usd=None, duration_s=0, requests=[]
        )

    figure_gen.generate_illustration = image
    plan = {
        "illustrations": [
            {"title": "Method", "purpose": "structure", "importance": 90}
        ],
        "diagrams": [{"title": "Steps", "diagram_type": "flowchart", "importance": 90}],
        "diagram_count": 1,
        "interactive_html": {"title": "Steps", "applicable": True},
    }
    generators = {
        "_plan_visualizations": json.dumps(plan),
        "_generate_single_mermaid": 'flowchart TD\n  s0["광학 경로 정렬"] --> s1["기준 파장 설정"] --> s2["출력 확인"]',
        "_generate_single_html": """<button onclick="this.textContent=this.textContent==='광학 경로 정렬'?'기준 파장 설정':'출력 확인'">광학 경로 정렬</button><script>document.title="Steps"</script>""",
    }

    async def replay(contents, **kw):
        frame = inspect.currentframe().f_back
        while frame and frame.f_code.co_name not in ["_run_" + ph for ph in phases]:
            if frame.f_code.co_name in generators:
                key = frame.f_code.co_name
                calls.append([key, kw.get("model")])
                return {
                    "model": kw["model"],
                    "text": generators[key],
                    "tokens_in": 0,
                    "tokens_out": 0,
                    "interaction_id": key,
                    "response_status": "completed",
                    "usage_complete": True,
                }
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
    ex.schedule_paper_artifacts_refresh = no_items
    await db.init_db()
    try:
        from api import papers
        from services import artifact_status, model_registry, naming_service

        async def no_lookup(*args, **kwargs):
            return None

        async def folder_name(**kwargs):
            return "Synthetic"

        papers.lookup_subfield = no_lookup
        papers.schedule_paper_artifacts_refresh = (
            artifact_status.schedule_paper_artifacts_refresh
        ) = no_items
        naming_service.generate_folder_name = folder_name
        model_registry.active_provider = provider
        token = secrets.token_hex(24)
        os.environ["SASOO_API_TOKEN"] = token
        async with httpx.AsyncClient(
            transport=httpx.ASGITransport(app=app.app),
            base_url="http://127.0.0.1",
            headers={"Authorization": "Bearer " + token},
        ) as client:
            upload = await client.post(
                "/api/papers/upload",
                files={"file": ("source.pdf", pdf, "application/pdf")},
            )
            assert upload.status_code == 201, upload.status_code
            assert upload.json()["folder_name"] == "Synthetic"
            (base / "extracted.txt").write_text(upload.json()["authors"] or "")
            if (folder / "authors.txt").exists():
                authors = (folder / "authors.txt").read_text()
                change = await client.patch("/api/papers/1", json={"authors": authors})
                assert change.status_code == 200 and change.json()["authors"] == authors

            download = await client.get("/api/papers/1/pdf")
            assert download.status_code == 200 and sha(download.content) == sha(pdf)
        for f in visual["figures"]:
            await db.execute_insert(
                "INSERT INTO figures(paper_id,figure_num,quality,confidence,resolver_version) VALUES(1,?,?,?,?)",
                tuple(
                    f[k]
                    for k in ("figure_num", "quality", "confidence", "resolver_version")
                ),
            )
        await ex.run_full_analysis(1)
        from api import analysis_routes as routes
        from models.schemas import HtmlCheckReport

        async def snapshot_status():
            state = await routes.get_analysis_status(1)
            results = await routes.get_analysis_results(1)
            assert state.overall_status == results.status.overall_status
            return {
                "overall": state.overall_status,
                "progress": state.progress_pct,
                "checks": {
                    v["stage"]: v["status"]
                    for v in state.model_dump()["completion_checks"]
                },
            }

        states = [await snapshot_status()]
        saved = await routes.get_visualizations(1)
        payload = saved.model_dump()
        print(
            states,
            [
                (v["tool"], v["status"], v.get("error_message"))
                for v in payload["items"]
            ],
        )
        html = next(v for v in payload["items"] if v["tool"] == "html")
        for status in ("failed", "passed", "timeout", "passed"):
            await routes.report_html_check(
                1,
                html["id"],
                HtmlCheckReport(
                    run_id=saved.run_id,
                    run_token=saved.run_token,
                    status=status,
                    html_sha256=sha(html["html_code"].encode()),
                ),
            )
            states.append(await snapshot_status())
        await db.close_db()
        await db.init_db()
        states.append(await snapshot_status())
        rows = await db.fetch_all(
            "SELECT phase,result FROM analysis_results ORDER BY id"
        )
        stored = {r["phase"]: json.loads(r["result"]) for r in rows}
        (base / "local.json").write_text(json.dumps(stored, ensure_ascii=False))
        return {
            "states": states,
            "upload": upload.status_code,
            "download": download.status_code,
            "calls": calls,
            "pdf": sha(pdf),
            "tools": sorted(v["tool"] for v in saved.model_dump()["items"]),
            "png": sha((paper / "paperbanana/method.png").read_bytes()),
        }
    finally:
        await db.close_db()


(base / "python.json").write_text(json.dumps(asyncio.run(python()), indent=2))

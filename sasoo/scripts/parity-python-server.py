"""Offline FastAPI reference for compare-backends.py. Run only in a fresh child."""

import json
import os
import sys
from pathlib import Path

root = Path(os.environ["SASOO_APP_DATA_ROOT"])
assert (
    root.resolve() == Path.cwd() and root.name == "python" and not list(root.iterdir())
)
assert os.environ["SASOO_ENV"] == "production"
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "backend"))


def offline(event, args):
    if event in {"socket.connect", "socket.getaddrinfo"}:
        raise RuntimeError("No outbound Python connections in parity tests")


sys.addaudithook(offline)
import dotenv

dotenv.load_dotenv = lambda *a, **kw: False
import asyncio

import main
import uvicorn
from api import analysis_routes as routes
from api import papers
from models import database
from services import artifact_status, naming_service

assert (
    database.APP_DATA_ROOT == root and database.get_library_root() == root / "library"
)


async def skip(*args, **kwargs):
    return None


async def folder(**kwargs):
    return "Synthetic"


async def stream(*args, **kwargs):
    yield {"type": "token", "text": "Synthetic reply"}
    yield {"type": "done", "model": kwargs["model"], "tokens_in": 1, "tokens_out": 1}


native_interaction = routes.call_interaction


async def interaction(prompt, **kwargs):
    if (root / "no-provider").exists():
        return await native_interaction(prompt, **kwargs)
    text = (
        json.dumps({"procedure_steps": []})
        if "procedure_steps" in prompt
        else 'flowchart TD\n  s0["Input"]\n  s1["Output"]\n  s0 --> s1'
    )
    return {"text": text, "model": kwargs["model"], "tokens_in": 1, "tokens_out": 1}


async def html(item, *args, **kwargs):
    return {"html_code": item["html_code"], "requests": []}


# Keep route handlers and real SQLite writes. Replace external services and background work.
async def worker(paper_id):
    if (root / "hold").exists():
        cancel = routes._cancel_events[paper_id] = asyncio.Event()
        try:
            await asyncio.wait_for(cancel.wait(), timeout=20)
            await database.execute_update(
                "UPDATE papers SET status='cancelled' WHERE id=?", (paper_id,)
            )
        finally:
            routes._cancel_events.pop(paper_id, None)


async def synthesis(paper_id, *args, **kwargs):
    row = await routes.get_latest_completed_phase_row(paper_id, "synthesis")
    await database.execute_insert(
        "INSERT INTO analysis_results(paper_id,phase,result) VALUES(?, 'synthesis', ?)",
        (paper_id, row["result"]),
    )


routes.key_env_for = lambda provider: (
    "SASOO_ENV" if (root / "offline").exists() else "PARITY_ABSENT"
)
routes.run_full_analysis = worker
artifact_status.schedule_paper_artifacts_refresh = skip
papers.lookup_subfield = skip
papers.schedule_paper_artifacts_refresh = skip
naming_service.generate_folder_name = folder
routes.stream_interaction = stream
routes.call_interaction = interaction
routes._generate_single_html = html
routes._run_synthesis = synthesis
expected = json.loads(
    (
        Path(__file__).resolve().parents[1]
        / "contract-fixtures/rust-backend/inventory.json"
    ).read_text()
)["operations"]
actual = {
    (method.upper(), path)
    for path, methods in main.app.openapi()["paths"].items()
    for method in methods
}
actual.add(("GET", "/static/library/{requested_path:path}"))
assert actual == {(row["method"], row["path"]) for row in expected}
main._shutdown_server = uvicorn.Server(
    uvicorn.Config(main.app, host="127.0.0.1", port=int(sys.argv[1]))
)
main._shutdown_server.run()

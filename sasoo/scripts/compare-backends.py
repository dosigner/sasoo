"""Compare all Python inventory operations over two isolated loopback listeners."""

from __future__ import annotations

import argparse
import base64
import hashlib
import json
import os
import re
import secrets
import shutil
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
import uuid
from contextlib import ExitStack, closing, contextmanager
from io import BytesIO
from pathlib import Path

import httpx
from PIL import Image

APP = Path(__file__).resolve().parents[1]
FIXTURES = APP / "backend-rust/tests/fixtures"
INVENTORY = json.loads(
    (APP / "contract-fixtures/rust-backend/inventory.json").read_text()
)["operations"]
PDF = (FIXTURES / "stage/synthetic-calculator.pdf").read_bytes()
CHART = (FIXTURES / "native-chart.pdf").read_bytes()


def sha(data):
    return hashlib.sha256(data).hexdigest()


@contextmanager
def listener(root, binary, authorization, stop):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = str(sock.getsockname()[1])
    env = {
        "HOME": str(root),
        "SASOO_API_TOKEN": authorization,
        "SASOO_SHUTDOWN_TOKEN": stop,
    }
    if root.name == "python":
        env.update(
            SASOO_ENV="production", SASOO_APP_DATA_ROOT=str(root), PATH=os.defpath
        )
        command = [
            sys.executable,
            "-B",
            str(APP / "scripts/parity-python-server.py"),
            port,
        ]
    else:
        env.update(SASOO_RUST_ISOLATED_ROOT=str(root), SASOO_RUST_DEV_RUNTIME="1")
        command = [binary, "--host", "127.0.0.1", "--port", port]
    with (
        subprocess.Popen(command, cwd=root, env=env, stdout=subprocess.DEVNULL) as proc,
        httpx.Client(
            base_url="http://127.0.0.1:" + port, timeout=45, trust_env=False
        ) as client,
    ):
        try:
            for _ in range(400):
                if proc.poll() is not None:
                    raise RuntimeError(f"{root.name} exited before health")
                try:
                    health = client.get("/health")
                    if health.status_code == 200:
                        break
                except httpx.ConnectError:
                    pass
                time.sleep(0.05)
            else:
                raise TimeoutError(root.name)
            client.headers["Authorization"] = "Bearer " + authorization
            yield client, proc
        finally:
            if proc.poll() is None:
                proc.terminate()
                proc.wait(timeout=10)


def request(client, method, path, body=None, **kwargs):
    if isinstance(body, bytes):
        kwargs.update(
            files={"file": ("Synthetic.pdf", body, "application/pdf")},
            headers={"x-sasoo-pdf-operation-id": str(uuid.uuid4())},
        )
    elif body is not None:
        kwargs.update(json=body)
    response = client.request(method, path, **kwargs)
    kind = response.headers.get("content-type", "").split(";")[0]
    if kind == "application/json" and response.content:
        data = response.json()
    elif kind == "text/event-stream":
        data = [
            json.loads(line[5:])
            for line in response.text.splitlines()
            if line.startswith("data:")
        ]
    else:
        data = sha(response.content) if response.content else None
    return response.status_code, kind, data


def shape(data, prefix=""):
    if isinstance(data, dict):
        fields = {}
        for key, value in data.items():
            fields.update(shape(value, f"{prefix}.{key}"))
        return fields or {prefix: "object"}
    if isinstance(data, list):
        fields = {prefix: "array"}
        for item in data:
            for key, value in shape(item, prefix + "[]").items():
                fields[key] = "|".join(
                    sorted(set(fields.get(key, "").split("|") + [value]) - {""})
                )
        return fields
    return {prefix: "number" if type(data) in (float, int) else type(data).__name__}


def summary(response):
    status, kind, data = response
    record = {"status": status, "mime": kind}
    if kind == "text/event-stream":
        record["events"] = [event["type"] for event in data]
        record["terminal"] = data[-1]["type"] if data else None
    if kind == "application/pdf":
        record["sha256"] = data
    return record


def operation(method, path):
    path = path.split("?", 1)[0]
    matches = []
    for item in INVENTORY:
        pattern = re.sub(
            r"\{[^}]+\}", "[^/]+", item["path"].replace("{requested_path:path}", ".+")
        )
        if item["method"] == method and re.fullmatch(pattern, path):
            matches.append(f"{method} {item['path']}")
    assert len(matches) == 1, matches
    return matches[0]


def run(roots, clients, stop, dbs):
    _, rs = clients
    rows = []

    def both(
        label,
        method,
        path,
        body=None,
        *,
        paths=None,
        bodies=None,
        project=None,
        **kwargs,
    ):
        replies = [
            request(c, method, p, b, **kwargs)
            for c, p, b in zip(clients, paths or [path] * 2, bodies or [body] * 2)
        ]
        a, b = replies
        sa, sb = shape(a[2]), shape(b[2])
        row = {
            "case": label,
            "operation": operation(method, (paths or [path])[0]),
            "python": summary(a),
            "rust": summary(b),
            "missing": sorted(sa.keys() - sb.keys()),
            "added": sorted(sb.keys() - sa.keys()),
            "changed_types": {
                k: [sa[k], sb[k]]
                for k in sorted(sa.keys() & sb.keys())
                if sa[k] != sb[k]
            },
        }
        if project and all(200 <= item[0] < 300 for item in replies):
            row["values"] = [project(item[2]) for item in replies]
        rows.append(row)
        print(label, a[0], b[0], row.get("values"), flush=True)
        return [item[2] for item in replies]

    def sql(query):
        return [db.execute(query).fetchone()[0] for db in dbs]

    def check(name, actual, expected):
        rows[-1].setdefault("effects", {})[name] = actual
        if actual != [expected, expected]:
            rows[-1].setdefault("failed_effects", []).append(name)

    def wait_for(predicate):
        for _ in range(400):
            if predicate():
                return
            time.sleep(0.08)
        raise TimeoutError(rows[-1]["case"])

    papers = "/api/papers"
    api = "/api/analysis/1/"
    fig = "/api/analysis/2/figures"
    both(
        "root",
        "GET",
        "/",
        project=lambda d: [d.get(k) for k in ("service", "status", "version")],
    )
    health = both("health", "GET", "/health", project=lambda d: d["status"])
    assert health[0]["instance_proof"] == health[1]["instance_proof"] != ""
    for item in INVENTORY:
        path = re.sub(r"\{[^}]+\}", "909", item["path"])
        both(
            "auth_" + item["method"] + "_" + item["path"],
            item["method"],
            path,
            headers={"Authorization": ""},
        )
    both(
        "empty_cost",
        "GET",
        "/api/settings/cost",
        project=lambda d: [d["totals"]["total_papers"], d["totals"]["total_cost_usd"]],
    )
    both("bad_pdf", "POST", papers + "/upload", b"broken")
    check("papers", sql("SELECT count(*) FROM papers"), 0)
    uploads = both(
        "upload",
        "POST",
        papers + "/upload",
        PDF,
        project=lambda d: [d["id"], d["title"], d["text_ready"]],
    )
    check("papers", sql("SELECT count(*) FROM papers"), 1)
    folders = [d["folder_name"] for d in uploads]
    both(
        "asset",
        "GET",
        "",
        paths=[f"/static/library/{folder}/Synthetic.pdf" for folder in folders],
        project=lambda d: d,
    )
    check(
        "source",
        [item.get("sha256") for item in (rows[-1]["python"], rows[-1]["rust"])],
        sha(PDF),
    )
    both("pdf", "GET", papers + "/1/pdf", project=lambda d: d)
    check(
        "source",
        [item.get("sha256") for item in (rows[-1]["python"], rows[-1]["rust"])],
        sha(PDF),
    )
    both("upload_chart", "POST", papers + "/upload", CHART, project=lambda d: d["id"])
    both(
        "list",
        "GET",
        papers,
        project=lambda d: [d["total"], sorted(p["id"] for p in d["papers"])],
    )
    both(
        "detail",
        "GET",
        papers + "/1",
        project=lambda d: [d["id"], d["title"], d["status"]],
    )
    both(
        "patch",
        "PATCH",
        papers + "/2",
        {"notes": "parity-note"},
        project=lambda d: d["notes"],
    )
    check("notes", sql("SELECT notes FROM papers WHERE id=2"), "parity-note")
    both("not_found", "GET", papers + "/909")
    both("invalid_page", "GET", papers + "?page=0")
    both(
        "settings",
        "GET",
        "/api/settings",
        project=lambda d: [d.get(k) for k in ("theme", "language", "auto_analyze")],
    )
    both(
        "update_settings",
        "PUT",
        "/api/settings",
        {"theme": "dark"},
        project=lambda d: d.get("theme"),
    )
    check(
        "read_back",
        [request(c, "GET", "/api/settings")[2].get("theme") for c in clients],
        "dark",
    )
    both(
        "agents",
        "GET",
        "/api/agents",
        project=lambda d: sorted(item["name"] for item in d),
    )
    both(
        "agent",
        "GET",
        "/api/agents/photon",
        project=lambda d: [d["name"], sha(d["raw_md"].encode())],
    )
    both("agent_missing", "GET", "/api/agents/not-a-real-agent")
    both("unconfigured", "POST", "/api/analysis/2/run")
    both("cancel_without_id", "POST", api + "cancel")
    (roots[0] / "offline").touch()
    both("run", "POST", api + "run", project=lambda d: [d["paper_id"], d["status"]])
    wait_for(
        lambda: (
            request(rs, "GET", api + "results")[2]["status"]["analysis_core_status"]
            == "completed"
        )
    )
    results = request(rs, "GET", api + "results")[2]["current_results"]
    plan = request(rs, "GET", api + "visualizations")[2]
    with dbs[0] as db:
        db.execute("UPDATE papers SET status='completed' WHERE id=1")
        for phase, value in results.items():
            if value is not None:
                db.execute(
                    "INSERT INTO analysis_results(paper_id,phase,result) VALUES(1,?,?)",
                    (phase, json.dumps(plan if phase == "visualization" else value)),
                )
        db.execute(
            "INSERT INTO figures(id,paper_id,figure_num,caption,page_number) VALUES(1,2,'Image 1','Figure 1: Observations.',1)"
        )
    for db in dbs:
        with db:
            db.execute(
                "UPDATE figures SET detailed_explanation='cached fixture' WHERE paper_id=2 AND id=1"
            )
            db.execute(
                "INSERT INTO tables(paper_id,table_num,caption,page_number,markdown_text) VALUES(1,'Table 1','Example',1,'|x|')"
            )
    both(
        "inline_image_transfer",
        "GET",
        api + "status",
        project=lambda d: [d["overall_status"], d["progress_pct"]],
    )
    # Python validates a local image under the paper folder. Preserve the original bytes.
    plan["planned_items"] = [
        {"id": item["id"], "tool": item["tool"]} for item in plan["items"]
    ]
    image = plan["items"][1]
    image_bytes = base64.b64decode(image["image_url"].split(",", 1)[1], validate=True)
    assert image_bytes == (FIXTURES / "stage/synthetic-method-image.png").read_bytes()
    image_file = roots[0] / "library" / folders[0] / "paperbanana" / "method.png"
    image_file.parent.mkdir(exist_ok=True)
    image_file.write_bytes(image_bytes)
    image["image_path"] = str(image_file)
    image["image_url"] = f"/static/library/{folders[0]}/paperbanana/method.png"
    with dbs[0] as db:
        db.execute(
            "UPDATE analysis_results SET result=? WHERE paper_id=1 AND phase='visualization'",
            (json.dumps(plan),),
        )
    both(
        "status",
        "GET",
        api + "status",
        project=lambda d: [d["overall_status"], d["progress_pct"]],
    )
    both(
        "results",
        "GET",
        api + "results",
        project=lambda d: [
            key
            for key in (
                "screening",
                "citation",
                "visual",
                "recipe",
                "deep_dive",
                "review_map",
            )
            if d.get(key)
        ],
    )
    both(
        "figures",
        "GET",
        fig,
        project=lambda d: [d["total"], d["figures"][0]["caption"]],
    )
    both(
        "tables",
        "GET",
        api + "tables",
        project=lambda d: [d["total"], [t["caption"] for t in d["tables"]]],
    )
    recipes = both(
        "recipe",
        "GET",
        api + "recipe",
        project=lambda d: d["recipe"] == results["recipe"],
    )
    rows[-1]["reproduction"] = [
        {
            "status": d.get("reproduction_check", {}).get("status"),
            "items": len(d.get("reproduction_check", {}).get("items", [])),
        }
        for d in recipes
    ]
    both(
        "mermaid",
        "GET",
        api + "mermaid",
        project=lambda d: d["mermaid_code"].startswith("flowchart"),
    )
    plans = both(
        "visualizations",
        "GET",
        api + "visualizations",
        project=lambda d: [item["tool"] for item in d["items"]],
    )
    token = plan["run_token"]
    check_body = {
        "run_token": token,
        "run_id": plans[0]["run_id"],
        "status": "failed",
        "issues": ["blank frame"],
        "html_sha256": sha(plan["items"][2]["html_code"].encode()),
    }
    check_bodies = [{**check_body, "run_id": p.get("run_id")} for p in plans]
    both(
        "html_check",
        "POST",
        api + "visualizations/3/html-check",
        bodies=check_bodies,
        project=lambda d: d["execution_check"]["status"],
    )
    check(
        "read_back",
        [
            request(c, "GET", api + "visualizations")[2]["items"][2]
            .get("execution_check", {})
            .get("status")
            for c in clients
        ],
        "failed",
    )
    both(
        "stale_html",
        "POST",
        api + "visualizations/3/html-check",
        bodies=[dict(b, html_sha256="0" * 64) for b in check_bodies],
    )
    both(
        "regenerate",
        "POST",
        api + "visualizations/3/regenerate?run_token=" + token,
        project=lambda d: [d["id"], d["status"]],
    )
    repair = {
        "viz_id": 1,
        "run_token": token,
        "mermaid_code": plan["items"][0]["mermaid_code"],
        "error_message": "parse",
    }
    marker = roots[0] / "no-provider"
    marker.touch()
    both("repair_no_credentials", "POST", api + "mermaid/repair", repair)
    marker.unlink()
    # Retain the divergence before supplying the Rust response replay.
    before = (
        dbs[0]
        .execute(
            "SELECT result FROM analysis_results WHERE id=?", (plans[0]["run_id"],)
        )
        .fetchone()[0]
    )
    both("repair_mock_only", "POST", api + "mermaid/repair", repair)
    # Start the matched replay with the same source diagram on both sides.
    with dbs[0] as db:
        db.execute(
            "UPDATE analysis_results SET result=? WHERE id=?",
            (before, plans[0]["run_id"]),
        )
    for client in clients:
        assert (
            request(client, "GET", api + "visualizations")[2]["items"][0][
                "mermaid_code"
            ]
            == repair["mermaid_code"]
        )
    replay = roots[1] / "synthetic/uploads" / sha(PDF) / "mermaid-repair.json"
    replay.write_text(
        json.dumps(
            {k: repair[k] for k in ("run_token", "mermaid_code", "error_message")}
            | {"steps": ["Input", "Output"]}
        )
    )
    both(
        "repair",
        "POST",
        api + "mermaid/repair",
        repair,
        project=lambda d: d["mermaid_code"].strip(),
    )
    check(
        "stored_diagram",
        [
            request(c, "GET", api + "visualizations")[2]["items"][0][
                "mermaid_code"
            ].strip()
            for c in clients
        ],
        'flowchart TD\n  s0["Input"]\n  s1["Output"]\n  s0 --> s1',
    )
    replay.unlink()
    both(
        "synthesis",
        "GET",
        api + "synthesis",
        project=lambda d: (
            d["problem_sentence"] == results["synthesis"]["problem_sentence"]
        ),
    )
    both(
        "resynthesize",
        "POST",
        api + "synthesis",
        project=lambda d: (
            d["problem_sentence"] == results["synthesis"]["problem_sentence"]
        ),
    )
    both(
        "report",
        "GET",
        api + "report",
        project=lambda d: sorted(
            k for k, v in d.items() if isinstance(v, str) and len(v) > 100
        ),
    )
    both(
        "explain",
        "POST",
        fig + "/1/explain",
        project=lambda d: [d["explanation"], d["model_used"]],
    )
    both(
        "explain_sse",
        "POST",
        fig + "/1/explain/stream",
        project=lambda d: d[-1].get("result", {}).get("explanation"),
    )
    both("missing_figure_sse", "POST", fig + "/909/explain/stream")
    both(
        "approved_image_without_permission",
        "POST",
        api + "paperbanana",
        {"run_token": token, "style": "minimal", "language": "ko"},
    )
    covers = both(
        "paperbanana",
        "POST",
        api + "paperbanana",
        {},
        project=lambda d: [d["paper_id"], d["width"], d["height"]],
    )
    sizes = []
    for c, cover in zip(clients, covers):
        if not cover.get("image_url", "").startswith("/static/library/"):
            sizes.append(None)
            continue
        response = c.get(cover["image_url"])
        assert response.status_code == 200 and response.headers[
            "content-type"
        ].startswith("image/png")
        with Image.open(BytesIO(response.content)) as img:
            img.verify()
            sizes.append(list(img.size))
    rows[-1]["png_dimensions"] = sizes
    def plan_contract(data):
        content = data["content"]
        required = {
            "title", "objective", "equipment_checklist", "materials_checklist",
            "procedure_steps", "warnings", "estimated_total_time",
            "estimated_difficulty", "mentor_comments",
        }
        assert required <= content.keys() and content["procedure_steps"]
        return [
            data["paper_id"],
            [[s["step"], s["description"]] for s in content["procedure_steps"]],
            [item["name"] for item in content["equipment_checklist"]],
            [item["name"] for item in content["materials_checklist"]],
            content["warnings"],
        ]

    for method, label in [("POST", "make_plan"), ("GET", "plan")]:
        both(
            label,
            method,
            api + "experiment-plan",
            project=plan_contract,
        )
        check("plans", sql("SELECT count(*) FROM experiment_plans WHERE paper_id=1"), 1)
    both("blank_chat", "POST", api + "chat", {"message": "  "})
    stream = both(
        "chat",
        "POST",
        api + "chat",
        {"message": "dimensionless"},
        project=lambda d: [d[0]["type"], d[-1]["type"], d[-1].get("message_id")],
    )
    check("saved", sql("SELECT count(*) FROM discussion_messages WHERE paper_id=1"), 2)
    discussions = both(
        "discussion",
        "GET",
        api + "discussion",
        project=lambda d: [m["kind"] for m in d["messages"]],
    )
    check(
        "stream_saved",
        [
            bool(d["messages"])
            and d["messages"][-1]["content"]
            == "".join(e.get("content", "") for e in s if e["type"] == "token")
            for d, s in zip(discussions, stream)
        ],
        True,
    )
    both("reset", "POST", api + "discussion/reset", project=lambda d: d["reset_reason"])
    check(
        "resets", sql("SELECT count(*) FROM discussion_messages WHERE kind='reset'"), 1
    )
    both("clear", "DELETE", api + "discussion")
    check("messages", sql("SELECT count(*) FROM discussion_messages"), 0)
    costs = both(
        "cost",
        "GET",
        "/api/settings/cost",
        project=lambda d: [d["totals"]["total_papers"], d["totals"]["total_cost_usd"]],
    )
    totals = costs[1]["totals"]
    rows[-1]["rust_accounting"] = {
        key: totals[key] for key in ("known_cost_usd", "unknown_cost_count")
    }
    if totals["unknown_cost_count"]:
        assert totals["total_cost_usd"] is None
    (roots[0] / "hold").touch()
    rerun = both("rerun", "POST", api + "run")
    cancel = both(
        "cancel",
        "POST",
        api + "cancel",
        {"execution_id": rerun[1].get("execution_id")},
        project=lambda d: d.get("status", d.get("runtime_state")),
    )
    wait_for(
        lambda: (
            sql("SELECT status FROM papers WHERE id=1")[0] == "cancelled"
            and request(rs, "GET", api + "status")[2]["runtime_state"] == "cancelled"
        )
    )
    rows[-1]["status_field"] = [d.get("status") for d in cancel]
    check(
        "cancelled",
        [
            sql("SELECT status FROM papers WHERE id=1")[0],
            request(rs, "GET", api + "status")[2]["runtime_state"],
        ],
        "cancelled",
    )
    both("delete", "DELETE", papers + "/2")
    check("remaining", sql("SELECT count(*) FROM papers WHERE id=2"), 0)
    check("figures", sql("SELECT count(*) FROM figures WHERE paper_id=2"), 0)
    both("bad_shutdown", "POST", "/shutdown")
    both(
        "shutdown",
        "POST",
        "/shutdown",
        headers={"X-Shutdown-Token": stop},
        project=lambda d: d["status"],
    )

    return rows


EXTRA = {
    "approved_image_without_permission",
    "repair_no_credentials",
    "repair_mock_only",
    "empty_cost",
    "bad_pdf",
    "not_found",
    "invalid_page",
    "agent_missing",
    "unconfigured",
    "cancel_without_id",
    "inline_image_transfer",
    "stale_html",
    "missing_figure_sse",
    "blank_chat",
    "bad_shutdown",
    "upload_chart",
    "rerun",
}


def record(args, rows):
    inventory = {item["method"] + " " + item["path"] for item in INVENTORY}
    auth = [r for r in rows if r["case"].startswith("auth_")]
    primary = [
        r for r in rows if r["case"] not in EXTRA and not r["case"].startswith("auth_")
    ]
    assert len(inventory) == len(primary) == 39
    assert {r["operation"] for r in primary} == inventory
    by_name = {r["case"]: r for r in rows}

    def successful(item):
        return 200 <= item["status"] < 300 and item.get("terminal", "done") == "done"

    for r in rows:
        r["primary"] = r in primary
        r["both_success"] = all(successful(r[key]) for key in ("python", "rust"))
        r["same_status"] = r["python"]["status"] == r["rust"]["status"]
        r["same_mime"] = r["python"]["mime"] == r["rust"]["mime"]
        r["same_shape"] = not any(r[k] for k in ("added", "missing", "changed_types"))
        if "values" in r:
            r["same_projection"] = r["values"][0] == r["values"][1]
    counts = {
        "operations": len(primary),
        "paired_cases": len(rows),
        "auth_checks": len(auth),
        "both_success": sum(r["both_success"] for r in primary),
        "same_status": sum(r["same_status"] for r in primary),
        "same_mime": sum(r["same_mime"] for r in primary),
        "same_projection": sum(r.get("same_projection", False) for r in primary),
        "projections": sum("same_projection" in r for r in primary),
        "same_shape": sum(r["same_shape"] for r in primary),
    }
    payload = {
        "counts": counts,
        "sha256": {
            "rust_binary": sha(args.binary.read_bytes()),
            "driver": sha(Path(__file__).read_bytes()),
            "python_server": sha(
                (APP / "scripts/parity-python-server.py").read_bytes()
            ),
            "pdf": sha(PDF),
            "chart": sha(CHART),
            "inventory": sha(
                (APP / "contract-fixtures/rust-backend/inventory.json").read_bytes()
            ),
            "offline_responses": sha(
                (
                    args.export / "synthetic/uploads" / sha(PDF) / "responses.json"
                ).read_bytes()
            ),
        },
        "clean_shutdown": True,
        "cases": rows,
    }
    args.out.mkdir(parents=True, exist_ok=True)
    (args.out / "comparison.json").write_text(
        json.dumps(payload, indent=2, ensure_ascii=False) + "\n"
    )
    print(counts)
    assert len(auth) == 39
    assert all(r["same_mime"] for r in primary)
    assert by_name["empty_cost"]["both_success"]
    assert by_name["cost"]["rust_accounting"]["unknown_cost_count"] > 0
    assert by_name["cost"]["values"][1][1] is None
    assert by_name["empty_cost"]["values"] == [[0, 0], [0, 0]]
    for label in ("settings", "make_plan", "plan"):
        assert by_name[label]["same_projection"], label
    for row in auth:
        assert row["same_status"] and row["python"]["status"] == (
            200 if row["operation"] == "GET /health" else 401
        ), row["operation"]
    for row in rows:
        assert not row.get("failed_effects"), row["case"]
    for row in primary:
        assert row["both_success"] and row["same_status"], row["case"]
    assert by_name["repair_mock_only"]["python"]["status"] == 200
    assert by_name["repair_mock_only"]["rust"]["status"] == 402
    assert by_name["repair"]["same_projection"]
    for label in (
        "bad_pdf",
        "cancel_without_id",
        "bad_shutdown",
        "not_found",
        "stale_html",
        "agent_missing",
        "invalid_page",
        "blank_chat",
    ):
        row = by_name[label]
        assert row["same_status"] and 400 <= row["python"]["status"] < 500, label
    for label in ("chat", "explain_sse", "missing_figure_sse"):
        row = by_name[label]
        assert all(
            row[k]["terminal"] == ("error" if label == "missing_figure_sse" else "done")
            for k in ("python", "rust")
        ), label
    assert by_name["status"]["values"] == [["completed", 100]] * 2
    assert by_name["recipe"]["values"] == [True, True]
    assert by_name["chat"]["same_projection"]
    assert by_name["cancel"]["status_field"][1] in ("cancelled", "cancelling")
    assert by_name["repair_no_credentials"]["python"]["status"] == 502
    assert by_name["repair_no_credentials"]["rust"]["status"] == 402
    assert by_name["approved_image_without_permission"]["rust"]["status"] == 402
    if by_name["paperbanana"]["both_success"]:
        assert by_name["paperbanana"]["png_dimensions"] == [[1200, 1600]] * 2
    for label in (
        "root",
        "health",
        "list",
        "detail",
        "upload",
        "asset",
        "pdf",
        "patch",
        "update_settings",
        "agent",
        "agents",
        "results",
        "figures",
        "tables",
        "synthesis",
        "resynthesize",
        "visualizations",
        "html_check",
        "regenerate",
        "report",
        "explain",
        "explain_sse",
        "discussion",
        "reset",
        "shutdown",
    ):
        assert by_name[label]["same_projection"], label


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--export", type=Path, required=True)
    args = parser.parse_args()
    with (
        tempfile.TemporaryDirectory(prefix="sasoo-parity-") as tmp,
        ExitStack() as stack,
    ):
        py, rs = (Path(tmp).resolve() / name for name in ("python", "rust"))
        py.mkdir()
        cassette = Path("synthetic/uploads") / sha(PDF)
        (rs / cassette).mkdir(parents=True)
        for name in (
            ".synthetic-replay",
            "source.pdf",
            "config.json",
            "document.json",
            "full_text.txt",
            "responses.json",
            "options.json",
            "visual.json",
        ):
            shutil.copyfile(args.export / cassette / name, rs / cassette / name)
        (rs / ".sasoo-rust-development").write_text("isolated-replay-v1\n")
        (rs / ".sasoo-rust-isolated-fixture").write_text("synthetic-only\n")
        auth, stop = secrets.token_hex(32), secrets.token_hex(32)
        # Concurrent Cargo runs may replace the shared binary. Keep this process and its children identical.
        snapshot = Path(tmp).resolve() / "sasoo-backend"
        shutil.copy2(args.binary, snapshot)
        args.binary = snapshot
        listeners = [
            stack.enter_context(listener(root, args.binary.resolve(), auth, stop))
            for root in (py, rs)
        ]
        dbs = [
            stack.enter_context(closing(sqlite3.connect(root / "sasoo.db")))
            for root in (py, rs)
        ]
        rows = run((py, rs), [item[0] for item in listeners], stop, dbs)
        for _, proc in listeners:
            assert proc.wait(timeout=15) == 0
        record(args, rows)


if __name__ == "__main__":
    main()

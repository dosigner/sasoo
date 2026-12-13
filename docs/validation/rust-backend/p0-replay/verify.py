"""Compare actual saved outputs. Keep the raw hash comparison separate from field projection."""

import hashlib
import json
import sys
from decimal import Decimal
from pathlib import Path

here = Path(__file__).resolve().parent
phases = ("screening", "citation", "visual", "recipe", "deep_dive", "synthesis")
steps = ("initial", "failed", "passed", "timeout", "passed_again", "reopened")


def read(p):
    return json.loads(p.read_text())


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def normalized(value):
    return digest(
        json.dumps(
            value, ensure_ascii=False, sort_keys=True, separators=(",", ":")
        ).encode()
    )


def shared(value, path):
    extra = {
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
            k: shared(v, path + "." + k)
            for k, v in value.items()
            if k not in extra.get(path, set())
        }
    if isinstance(value, list):
        return [shared(v, path + "[]") for v in value]
    return value


def summary(z, group, n):
    p = z / group / f"P{n:02}"
    py = Path((p / "python-path").read_text().strip())
    rs = z / group / "final" / p.name
    x, y = read(py / "local.json"), read(rs / "local.json")
    a, b = read(py / "python.json"), read(rs / "rust.json")
    assert a["pdf"] == b["pdf"] == digest((p / "input.pdf").read_bytes())
    assert a["upload"] == 201 and a["download"] == 200
    assert (
        a["tools"] == b["tools"] == ["html", "mermaid", "paperbanana"]
        and a["png"] == b["png"]
    )
    assert len(b["hashes"]) == 8
    assert all(
        len(t["visualization"]["items"]) == 3
        and all(item["status"] == "completed" for item in t["visualization"]["items"])
        for t in (x, y)
    )
    for s, l, r in zip(steps, a["states"], b["states"], strict=True):
        assert all(r[k] == v for k, v in l.items()), (p.name, s)
        assert (
            r["overall"] == r["detail"] == ("error" if s == "failed" else "completed")
        )
        assert (
            r["core"] == "completed"
            and r["filter_count"] == 1
            and r["completed_count"] == int(s != "failed")
        )

    def citation(payload):
        c = payload["citation"]
        return [
            c[k]
            for k in ("total_references", "self_citation_count", "self_citation_ratio")
        ]

    authors = (rs / "extracted.txt").read_text()
    reference = (
        (z / "robot" / p.name / "authors.txt").read_text()
        if group != "previous"
        else ""
    )
    project = shared(y["citation"], "citation")
    keys = sorted(
        k
        for k in x["citation"].keys() | project.keys()
        if x["citation"].get(k) != project.get(k)
    )
    return {
        "pdf": b["pdf"],
        "python": citation(x),
        "rust": citation(y),
        "python_has_author": bool((py / "extracted.txt").read_text()),
        "rust_has_author": bool(authors),
        "matches_record": (authors.casefold() == reference.casefold())
        if reference and authors
        else None,
        "changed_citation_fields": keys,
        "hashes": {
            k: [normalized(x[k]), normalized(y[k]), normalized(shared(y[k], k))]
            for k in phases
        },
        "states": a["states"],
        "requests": b["requests"],
        "png_sha256": b["png"],
        "rust_artifacts": b["hashes"],
        "cassette_sha256": digest((p / "cassette/responses.json").read_bytes()),
    }


def collect(z):
    return {
        "binary": digest((z / "sasoo-backend").read_bytes()),
        "steps": steps,
        **{
            group: [summary(z, group, i) for i in range(1, 11)]
            for group in ("robot", "raw", "previous")
        },
        "browser": {mode: read(z / mode / "render.json") for mode in ("raw", "robot")},
    }


def verify_costs(root, records):
    totals = [Decimal(0)] * 3
    requests = 0
    for name, expected in records.items():
        result = read(root / "cost" / name / "out/result.json")
        assert result["source"] == expected["pdf"] and result["egress"] == "EPERM"
        py, rs = result["python"], result["rust"]
        assert rs["http"] == [202, 200] and rs["core"] == "completed"
        assert set(rs["by_stage"]) == set(phases) and rs["by_stage"] == py["by_stage"]
        assert rs["usage"] == py["usage"] == expected["usage"], name
        assert rs["requests"] == len(result["response_hashes"])
        requests += rs["requests"]
        for i, value in enumerate(rs["usage"]):
            total = sum(Decimal(str(row[i])) for row in rs["by_stage"].values())
            assert Decimal(str(value)) == total
            totals[i] += total
    assert requests == 59 and totals == [59000, 11800, Decimal("0.011269")]
    print("Cost replay", requests, "requests", *totals)
    return {"requests": requests, "totals": [str(v) for v in totals]}


def verify(data, baseline):
    for mode in ("robot", "raw", "previous"):
        rows = data[mode]
        assert len({r["pdf"] for r in rows}) == 10
        for i, row in enumerate(rows, 1):
            expected = baseline[mode][f"P{i:02}"]
            for key in ("pdf", "python", "rust", "rust_has_author", "matches_record"):
                assert row[key] == expected[key], (mode, i, key)
            changed = row["python"] != row["rust"]
            assert row["changed_citation_fields"] == (
                ["self_citation_count", "self_citation_ratio"] if changed else []
            )
            for phase, (left, _, right) in row["hashes"].items():
                assert (left != right) == (phase == "citation" and changed)
        hashes = [h for r in rows for h in r["hashes"].values()]
        print(mode, "citation", sum(r["python"] == r["rust"] for r in rows),
              "strict", sum(x == y for x, y, _ in hashes),
              "common", sum(x == z for x, _, z in hashes),
              "states", sum(len(r["states"]) for r in rows))
    for browser in data["browser"].values():
        assert sum(len(r["refs"]) for r in browser.values()) == 60


if not __debug__:
    raise RuntimeError("Requires assertions")
root = Path(sys.argv[1])
baseline = read(here / "baseline.json")
result = collect(root)
result["cost"] = verify_costs(root, baseline["cost"])
with (root / "results.json").open("x") as stream:
    json.dump(result, stream, indent=2)
verify(result, baseline)
print("P0 regression reproduced")
if any(r["python"] != r["rust"] for r in result["raw"] + result["previous"]):
    print("G2 FAIL: automatic citation differences remain")
    sys.exit(1)

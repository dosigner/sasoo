#!/usr/bin/env python3
"""Export source-linked Python byte contracts without bootstrapping the app."""

from __future__ import annotations

import argparse
import ast
import base64
import __future__
import hashlib
import hmac
import json
import sys
from datetime import date
from decimal import Decimal, ROUND_HALF_EVEN
from pathlib import Path
from types import SimpleNamespace
from typing import Callable


FILES = ("bytes.json", "schemas.json", "completion.json", "cache.json", "pricing.json")
SOURCE_PATHS = (
    "backend/services/analysis_execution.py", "backend/services/summary_contract.py",
    "backend/services/analysis_completion.py", "backend/services/document_context.py",
    "backend/services/section_splitter.py", "backend/services/llm/gemini_client.py",
    "backend/services/pricing.py", "backend/services/test_schema_hash_contract.py",
    "backend/services/test_instruction_contract.py", "backend/services/test_phase_input_hash_contract.py",
    "backend/services/test_viz_plan_snapshot_contract.py", "backend/services/fixtures/viz_plan_snapshot.json",
    "backend/services/test_artifact_refresh_contract.py", "backend/services/test_analysis_completion.py",
    "backend/api/test_report_bytes_contract.py", "backend/api/fixtures/report_snapshot.md",
    "contract-fixtures/hmac-vectors.json",
)


class ExportReceipt:
    def __init__(self, files, source_files):
        self.files = files
        self.source_files = source_files


def _read(root: Path, path: str) -> bytes:
    resolved = (root / path).resolve(strict=True)
    resolved.relative_to(root.resolve(strict=True))
    return resolved.read_bytes()


def _tree(root: Path, path: str):
    return ast.parse(_read(root, path).decode("utf-8"), filename=path)


def _names(node):
    if isinstance(node, ast.Assign):
        return [target.id for target in node.targets if isinstance(target, ast.Name)]
    if isinstance(node, ast.AnnAssign) and isinstance(node.target, ast.Name):
        return [node.target.id]
    return [node.name] if isinstance(node, (ast.FunctionDef, ast.ClassDef)) else []


def _definitions(root: Path, path: str, names, namespace=None):
    """Execute only named pure definitions, excluding application imports."""
    namespace = {} if namespace is None else namespace
    selected = [node for node in _tree(root, path).body if set(_names(node)) & set(names)]
    found = {name for node in selected for name in _names(node)}
    if not set(names) <= found:
        raise ValueError(f"Missing source definitions in {path}: {set(names) - found}")
    exec(compile(ast.Module(selected, type_ignores=[]), path, "exec", flags=__future__.annotations.compiler_flag), namespace)
    return namespace


def _case(case_id: str, raw: bytes, serializer, *, provenance=None, **fields):
    return {
        "id": case_id, "utf8_base64": base64.b64encode(raw).decode("ascii"),
        "sha256": hashlib.sha256(raw).hexdigest(), "byte_length": len(raw),
        "serializer": serializer, "provenance": provenance, **fields,
    }


def _json_case(case_id, value, *, ensure_ascii=False, sort_keys=True, provenance=None, **fields):
    raw = json.dumps(value, ensure_ascii=ensure_ascii, sort_keys=sort_keys, default=str).encode("utf-8")
    return _case(case_id, raw, {"kind": "json.dumps", "ensure_ascii": ensure_ascii,
                 "sort_keys": sort_keys, "separators": [", ", ": "], "default": "str"},
                 provenance=provenance, expected=value, **fields)


def _build_documents(root: Path):
    source_files = [{"path": path, "sha256": hashlib.sha256(_read(root, path)).hexdigest()} for path in SOURCE_PATHS]
    schema_names = [f"_{name}_SCHEMA" for name in ("SCREENING", "CITATION", "VISUAL", "RECIPE", "DEEP_DIVE", "VIZ_PLAN", "SYNTHESIS", "REVIEW_MAP")]
    summary = {}
    exec(compile(_read(root, "backend/services/summary_contract.py"), "summary_contract.py", "exec"), summary)
    schemas = _definitions(root, "backend/services/analysis_execution.py", ["_DIAGRAM_CATEGORIES", *schema_names], dict(summary))
    schema_cases = [_json_case(name.strip("_").removesuffix("_SCHEMA").lower(), schemas[name],
                              ensure_ascii=True, provenance={"path": "backend/services/analysis_execution.py", "symbol": name})
                    for name in schema_names]
    instruction = _definitions(root, "backend/services/llm/gemini_client.py", ["_SYSTEM_INSTRUCTION_KO"])["_SYSTEM_INSTRUCTION_KO"]
    byte_cases = [
        _case("system_instruction", instruction.encode("utf-8"), {"kind": "utf8", "normalization": "none"},
              provenance={"path": "backend/services/llm/gemini_client.py", "symbol": "_SYSTEM_INSTRUCTION_KO"}),
        _case("report_markdown", _read(root, "backend/api/fixtures/report_snapshot.md"), {"kind": "original_bytes"},
              provenance={"path": "backend/api/fixtures/report_snapshot.md"}),
        _case("hmac_vectors", _read(root, "contract-fixtures/hmac-vectors.json"), {"kind": "original_bytes"},
              provenance={"path": "contract-fixtures/hmac-vectors.json"}),
        _case("viz_plan_snapshot", _read(root, "backend/services/fixtures/viz_plan_snapshot.json"), {"kind": "original_bytes"},
              provenance={"path": "backend/services/fixtures/viz_plan_snapshot.json"}),
        _json_case("json:null", {"cost_usd": None}), _json_case("json:omitted", {}),
        _json_case("json:sorted_ascii", {"한글": "e\u0301", "a": "\x1f"}, ensure_ascii=True),
        _json_case("json:sorted_utf8", {"한글": "e\u0301", "a": "\x1f"}),
    ]
    default_str = {"date": date(2026, 11, 13), "decimal": Decimal("0.000000015"), "none": None}
    byte_cases.append(_case("json:sorted_default_str", json.dumps(default_str, ensure_ascii=False, sort_keys=True, default=str).encode(),
                           {"kind": "json.dumps", "ensure_ascii": False, "sort_keys": True, "default": "str",
                            "separators": [", ", ": "]}, input={"date": {"type": "date", "value": "2026-11-13"},
                            "decimal": {"type": "Decimal", "value": "0.000000015"}, "none": None}))
    text = "한e\u0301😀끝"
    byte_cases.append(_case("unicode:codepoint_slice", text[:3].encode("utf-8"),
                           {"kind": "utf8", "length_unit": "Unicode code points", "normalization": "none"},
                           input=text, expected={"length": len(text), "slice_3": text[:3]}))
    hmac_token = json.loads(_read(root, "contract-fixtures/hmac-vectors.json"))["token"]
    for path in ("/static/library/논문 폴더/그림 100%.png", "/static/library/e\u0301/한글.pdf"):
        message = ("sasoo-asset-v1:" + path).encode("utf-8")
        byte_cases.append(_case("hmac_decoded_path:" + path, message,
                               {"kind": "utf8", "normalization": "none", "path_state": "URL decoded"},
                               input={"token": hmac_token, "decoded_path": path},
                               expected={"hmac_sha256": hmac.digest(hmac_token.encode(), message, "sha256").hex()},
                               provenance={"path": "contract-fixtures/hmac-vectors.json"}))

    splitter = {}
    exec(compile(_read(root, "backend/services/section_splitter.py"), "section_splitter.py", "exec"), splitter)
    context = _definitions(root, "backend/services/document_context.py",
                           ["_build_phase_inputs", "_truncate_text", "_compose_section_context"],
                           {"_SECTION_SPLITTER": splitter["SectionSplitter"]()})
    phase_test = next(node for node in _tree(root, "backend/services/test_phase_input_hash_contract.py").body
                      if isinstance(node, ast.FunctionDef) and node.name == "test_phase_input_utf8_hashes")
    assignments = [node for node in phase_test.body if isinstance(node, ast.Assign) and set(_names(node)) & {"sections", "full_text", "expected"}]
    inputs = {}
    exec(compile(ast.Module(assignments, type_ignores=[]), "phase_fixture", "exec"), inputs)
    for name, value in context["_build_phase_inputs"](inputs["sections"], inputs["full_text"]).items():
        case = _case(f"phase_input:{name}", value.encode("utf-8"), {"kind": "utf8", "normalization": "none"},
                     provenance={"path": "backend/services/test_phase_input_hash_contract.py", "symbol": "test_phase_input_utf8_hashes"})
        if case["sha256"] != inputs["expected"][name]:
            raise ValueError(f"Existing phase fixture changed: {name}")
        byte_cases.append(case)
    byte_cases.append(_json_case("phase_input:source", {"sections": inputs["sections"], "full_text": inputs["full_text"]},
                                provenance={"path": "backend/services/test_phase_input_hash_contract.py"}))

    cache_namespace = _definitions(root, "backend/services/analysis_execution.py",
                                   ["_CHAIN_CACHE_VERSION", "_CITATION_PROMPT_VERSION", "_phase_cache_key"])
    cache_cases = []
    for cap in (None, 0, 8192):
        arguments = {"model": "fixture-model", "thinking": "high", "system_instruction": "한국어 e\u0301",
                     "prompt": "자료\n\x1f\n보존", "source_signature": "synthetic-sha256", "max_output_tokens": cap}
        raw = cache_namespace["_phase_cache_key"](**arguments).encode("utf-8")
        cache_cases.append(_case(f"phase_cache:max_output_tokens={cap}", raw,
                                {"kind": "python_str_join", "separator": "\n\x1f\n", "none_string": "None"},
                                input=arguments, expected=raw.decode(),
                                provenance={"path": "backend/services/analysis_execution.py", "symbol": "_phase_cache_key"}))
    cache_cases.append(_json_case("versions", {name: cache_namespace[name] for name in ("_CHAIN_CACHE_VERSION", "_CITATION_PROMPT_VERSION")},
                                 provenance={"path": "backend/services/analysis_execution.py"}))

    class RemoveAppImport(ast.NodeTransformer):
        def visit_ImportFrom(self, node):
            return None if node.module == "services" else node

    completion_namespace = {**summary, "Callable": Callable, "analysis_execution": SimpleNamespace(**{name: schemas[name] for name in schema_names})}
    completion_nodes = [node for node in _tree(root, "backend/services/analysis_completion.py").body
                        if not isinstance(node, (ast.Import, ast.ImportFrom))]
    completion_tree = RemoveAppImport().visit(ast.Module(completion_nodes, type_ignores=[]))
    exec(compile(completion_tree, "analysis_completion.py", "exec", flags=__future__.annotations.compiler_flag), completion_namespace)
    fixture_rows = _definitions(root, "backend/services/test_analysis_completion.py", ["complete_rows"], {"json": json})["complete_rows"]()
    completion_cases = []
    scenarios = [(f"complete_{stage}", stage, row) for stage, row in fixture_rows.items()]
    scenarios.extend([
        ("missing_recipe", "recipe", None),
        ("legacy_citation", "citation", {"id": 90, "cost_usd": None, "model_used": None,
                                           "result": '{"total_references":0,"top_cited":[],"citation_distribution":{}}'}),
        ("legacy_visualization", "visualization", {"id": 91, "result": '{"items":[],"planned_empty":true}'}),
        ("partial_recipe", "recipe", {"id": 92, "result": '{"response_status":"incomplete","_raw":"preserved"}'}),
        ("latest_failed_recipe", "recipe", {"id": 93, "result": '{"_parse_error":"failure","_raw":"preserved"}'}),
        ("unknown_citation", "citation", {"id": 94, "result": '{"total_references":0,"top_cited":[],"citation_distribution":{},"interpretation_status":"unknown"}'}),
    ])
    for case_id, stage, row in scenarios:
        expected = completion_namespace["check_stage_output"](stage, row)
        completion_cases.append(_case(case_id, json.dumps(expected, sort_keys=True, ensure_ascii=False).encode(),
                                     {"kind": "json.dumps", "ensure_ascii": False, "sort_keys": True, "separators": [", ", ": "]},
                                     stage=stage, row=row, expected=expected,
                                     provenance={"path": "backend/services/analysis_completion.py", "symbol": "check_stage_output"}))

    pricing_namespace = {}
    exec(compile(_read(root, "backend/services/pricing.py"), "pricing.py", "exec"), pricing_namespace)
    pricing_cases = []
    for model, token_in, token_out, day in [
        ("gpt-6-luna", 1000, 100, "2026-11-13"), ("gpt-6-luna", 272001, 1, "2026-11-13"),
        ("gemini-4-hydrogen", 1000000, 1000000, "2026-12-31"),
        ("gemini-3.8-flash", 1000000, 0, "2026-12-31"), ("gemini-3.8-flash", 1000000, 0, "2027-01-01"),
        ("gemini-3.1-pro-preview", 200001, 1, "2026-11-13"),
    ]:
        amount = pricing_namespace["calc_cost"](model, token_in, token_out, as_of=date.fromisoformat(day))
        pricing_cases.append(_json_case(f"cost:{model}:{token_in}:{day}", {"cost_usd": amount},
                                       input={"model": model, "tokens_in": token_in, "tokens_out": token_out, "as_of": day},
                                       provenance={"path": "backend/services/pricing.py", "symbol": "calc_cost"}))
    for value in ("0.000000005", "0.000000015", "0.000000025", "1.234567885", "1.234567895"):
        rounded = str(Decimal(value).quantize(Decimal("0.00000001"), rounding=ROUND_HALF_EVEN))
        pricing_cases.append(_case(f"decimal:tie:{value}", rounded.encode(),
                                  {"kind": "Decimal.quantize", "quantum": "0.00000001", "rounding": "ROUND_HALF_EVEN"},
                                  input=value, expected=rounded,
                                  provenance={"path": "backend/services/pricing.py", "symbol": "calc_cost"}))
    pricing_cases.append(_json_case("usage:unknown", {"cost_usd": None, "tokens_in": None, "tokens_out": None,
                                                            "usage_state": "unknown", "provider_provenance": None}))
    for case_id, usage in (
        ("usage:missing_tokens", {"model": "gpt-6-luna", "tokens_in": None, "tokens_out": None}),
        ("usage:incomplete", {"model": "gpt-6-luna", "tokens_in": 100, "tokens_out": 5, "usage_complete": False}),
    ):
        try:
            pricing_namespace["calc_result_cost"](usage)
        except pricing_namespace["PricingUsageError"] as error:
            pricing_cases.append(_json_case(case_id, {"error_type": "PricingUsageError", "reason": str(error)},
                                           input=usage, provenance={"path": "backend/services/pricing.py", "symbol": "calc_result_cost"}))
        else:
            raise ValueError(f"Unknown usage was unexpectedly priced: {case_id}")
    documents = {}
    for name, cases in zip(FILES, (byte_cases, schema_cases, completion_cases, cache_cases, pricing_cases)):
        documents[name] = {"format_version": 1, "evidence_layer": "source_and_synthetic_fixture",
                           "source_files": source_files, "cases": cases,
                           "limitations": ["No provider calls, live database, credential access, or scientific validation.",
                                           "Artifact refresh behavior remains owned by test_artifact_refresh_contract.py."]}
    return documents, source_files


def _encoded(value):
    return (json.dumps(value, ensure_ascii=False, indent=2, sort_keys=True) + "\n").encode("utf-8")


def export_compatibility_vectors(source_root: Path, output_root: Path) -> ExportReceipt:
    source_root, output_root = Path(source_root).resolve(strict=True), Path(output_root).resolve()
    documents, source_files = _build_documents(source_root)
    encoded = {name: _encoded(value) for name, value in documents.items()}
    for name, raw in encoded.items():
        path = output_root / name
        if path.exists() and path.read_bytes() != raw:
            raise FileExistsError(f"Existing fixture differs; export to a new version directory: {path}")
    output_root.mkdir(parents=True, exist_ok=True)
    for name, raw in encoded.items():
        path = output_root / name
        if not path.exists():
            with path.open("xb") as stream:
                stream.write(raw)
    return ExportReceipt(list(documents), source_files)


def verify_compatibility_vectors(source_root: Path, fixture_root: Path) -> ExportReceipt:
    source_root, fixture_root = Path(source_root).resolve(strict=True), Path(fixture_root).resolve(strict=True)
    expected, source_files = _build_documents(source_root)
    source_hashes = {source["path"]: source["sha256"] for source in source_files}
    changed_sources = set()
    for name, current in expected.items():
        document = json.loads((fixture_root / name).read_text(encoding="utf-8"))
        captured_sources = document.pop("source_files")
        if [source["path"] for source in captured_sources] != list(source_hashes):
            raise ValueError(f"Fixture source inventory changed: {name}")
        changed_sources.update(
            source["path"] for source in captured_sources
            if source["sha256"] != source_hashes[source["path"]]
        )
        for case in document["cases"]:
            raw = base64.b64decode(case["utf8_base64"], validate=True)
            if hashlib.sha256(raw).hexdigest() != case["sha256"] or len(raw) != case["byte_length"]:
                raise ValueError(f"Fixture bytes changed: {name}:{case['id']}")
        semantic_contract = {key: value for key, value in current.items() if key != "source_files"}
        if document != semantic_contract:
            raise ValueError(f"Fixture content differs from current source: {name}")
    for path in sorted(changed_sources):
        print(f"::warning::Fixture source hash changed: {path}", file=sys.stderr)
    return ExportReceipt(list(expected), source_files)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--output-root", type=Path, required=True)
    parser.add_argument("--verify", action="store_true")
    args = parser.parse_args()
    operation = verify_compatibility_vectors if args.verify else export_compatibility_vectors
    receipt = operation(args.source_root, args.output_root)
    print(json.dumps({"files": receipt.files, "source_count": len(receipt.source_files), "verified": args.verify}))


if __name__ == "__main__":
    main()

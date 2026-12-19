"""Check source-linked migration vectors without opening application state."""

import base64
import builtins
import hashlib
import importlib.util
import json
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]


def exporter():
    spec = importlib.util.spec_from_file_location("rust_fixture_export", ROOT / "scripts/export-rust-contracts.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_export_matches_existing_schema_instruction_and_phase_contracts(tmp_path):
    module = exporter()
    receipt = module.export_compatibility_vectors(ROOT, tmp_path)
    assert set(receipt.files) == {"bytes.json", "schemas.json", "completion.json", "cache.json", "pricing.json"}
    schemas = json.loads((tmp_path / "schemas.json").read_text(encoding="utf-8"))
    assert schemas["cases"][0]["sha256"] == "03fc1f653b514d383cc3b3ddfa1bfe75b7856b74e562a4a0557bc86ccab56a51"
    vectors = {case["id"]: case for case in json.loads((tmp_path / "bytes.json").read_text(encoding="utf-8"))["cases"]}
    assert vectors["system_instruction"]["sha256"] == "ebadc3fd3fd2c3e638c575f603e5d7460c6fcc8cfe8d8b483243eaa1ada3060c"
    assert vectors["phase_input:screening"]["sha256"] == "1eb789f22b515db1b0a06979d4ea1d54e7bde9e2844ba4f26b1053698a6bf9e8"
    assert base64.b64decode(vectors["report_markdown"]["utf8_base64"]) == (ROOT / "backend/api/fixtures/report_snapshot.md").read_bytes()
    for path in receipt.files:
        for case in json.loads((tmp_path / path).read_text(encoding="utf-8"))["cases"]:
            assert hashlib.sha256(base64.b64decode(case["utf8_base64"])).hexdigest() == case["sha256"]


def test_export_preserves_null_omission_and_unicode_codepoints(tmp_path):
    exporter().export_compatibility_vectors(ROOT, tmp_path)
    cases = {case["id"]: case for case in json.loads((tmp_path / "bytes.json").read_text(encoding="utf-8"))["cases"]}
    assert cases["json:null"]["sha256"] != cases["json:omitted"]["sha256"]
    assert cases["unicode:codepoint_slice"]["expected"] == {"length": 5, "slice_3": "한é"}
    assert cases["json:sorted_default_str"]["serializer"]["default"] == "str"


def test_completion_unknown_and_partial_are_not_promoted(tmp_path):
    exporter().export_compatibility_vectors(ROOT, tmp_path)
    cases = {case["id"]: case for case in json.loads((tmp_path / "completion.json").read_text(encoding="utf-8"))["cases"]}
    assert cases["legacy_citation"]["expected"]["status"] == "completed"
    assert cases["legacy_citation"]["row"]["cost_usd"] is None
    assert cases["partial_recipe"]["expected"]["status"] == "partial"
    assert cases["latest_failed_recipe"]["expected"]["status"] == "error"
    assert cases["legacy_visualization"]["expected"]["status"] == "partial"


def test_source_hash_only_is_a_warning(tmp_path, capsys):
    module = exporter()
    module.export_compatibility_vectors(ROOT, tmp_path)
    module.verify_compatibility_vectors(ROOT, tmp_path)
    path = tmp_path / "bytes.json"
    fixture = json.loads(path.read_text(encoding="utf-8"))
    fixture["source_files"][0]["sha256"] = "0" * 64
    path.write_text(json.dumps(fixture), encoding="utf-8")
    module.verify_compatibility_vectors(ROOT, tmp_path)
    assert f"::warning::Fixture source hash changed: {fixture['source_files'][0]['path']}" in capsys.readouterr().err


def test_semantic_drift_fails_even_with_intact_case_bytes(tmp_path):
    module = exporter()
    module.export_compatibility_vectors(ROOT, tmp_path)
    path = tmp_path / "completion.json"
    fixture = json.loads(path.read_text(encoding="utf-8"))
    fixture["cases"][0]["expected"]["status"] = "unexpected"
    path.write_text(json.dumps(fixture), encoding="utf-8")
    with pytest.raises(ValueError, match="Fixture content differs.*completion.json"):
        module.verify_compatibility_vectors(ROOT, tmp_path)


def test_export_never_replaces_a_different_existing_fixture(tmp_path):
    module = exporter()
    module.export_compatibility_vectors(ROOT, tmp_path)
    original = tmp_path / "pricing.json"
    original.write_bytes(b"preserved evidence\n")
    with pytest.raises(FileExistsError):
        module.export_compatibility_vectors(ROOT, tmp_path)
    assert original.read_bytes() == b"preserved evidence\n"


def test_corrupt_vector_is_detected(tmp_path):
    module = exporter()
    module.export_compatibility_vectors(ROOT, tmp_path)
    path = tmp_path / "cache.json"
    document = json.loads(path.read_text(encoding="utf-8"))
    document["cases"][0]["utf8_base64"] = base64.b64encode(b"corrupt").decode()
    path.write_text(json.dumps(document), encoding="utf-8")
    with pytest.raises(ValueError, match="bytes changed"):
        module.verify_compatibility_vectors(ROOT, tmp_path)


def test_export_does_not_import_application_or_database(tmp_path, monkeypatch):
    original_import = builtins.__import__

    def guarded_import(name, *args, **kwargs):
        if name == "main" or name.startswith(("models", "services")):
            raise AssertionError(f"Application import is forbidden: {name}")
        return original_import(name, *args, **kwargs)

    monkeypatch.setattr(builtins, "__import__", guarded_import)
    exporter().export_compatibility_vectors(ROOT, tmp_path)

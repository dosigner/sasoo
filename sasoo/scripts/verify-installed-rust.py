"""Run the installed PDF child against one repository-owned synthetic file."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import uuid

PDF = Path(__file__).resolve().parents[1] / "backend-rust/tests/fixtures/stage/synthetic-calculator.pdf"
# Pin the protocol independently of the installed binary.
OPTIONS = {
    "engine": {
        "name": "xberg-native-pdf",
        "version": "1.3.10",
        "revision": "2b2d4186e7b0db959c15150008564ee41aa73d62",
        "resource_manifest_sha256": None,
    },
    "profile": "text-layer-v3",
    "options_hash": list(bytes.fromhex("07bca66c4dea604f0d18414d992bbb32bb529da2f3704b65fd6ebd2b5db03b5b")),
}


def sha(data):
    return hashlib.sha256(data).hexdigest()


def check(binary, work):
    source = PDF.read_bytes()
    (work / "input.pdf").write_bytes(source)
    request = {
        "operation": str(uuid.uuid4()),
        "nonce": str(uuid.uuid4()),
        "source_sha256": list(hashlib.sha256(source).digest()),
        "options": OPTIONS,
    }
    env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR") if k in os.environ}
    with subprocess.Popen(
        [binary, "--pdf-operation"], cwd=work, env=env, stdin=subprocess.PIPE
    ) as child:
        try:
            # EOF signals parent death. Keep stdin open through the complete receipt.
            child.stdin.write(json.dumps(request).encode() + b"\n")
            child.stdin.flush()
            if child.wait(timeout=45):
                raise RuntimeError(f"Installed PDF child exited with {child.returncode}")
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()
    raw = (work / "document.json").read_bytes()
    receipt = json.loads((work / "complete.json").read_bytes())
    if receipt != {
        "pid": child.pid, "operation": request["operation"],
        "nonce": request["nonce"], "document_sha256": sha(raw),
    }:
        raise RuntimeError("PDF child receipt does not match the process and document")
    document = json.loads(raw)
    text = "\n".join(block["content"].get("text", "") for block in document["blocks"])
    if (
        document["source_sha256"] != request["source_sha256"]
        or document["engine"] != OPTIONS["engine"]
        or document["extraction_options_sha256"] != OPTIONS["options_hash"]
        or len(document["pages"]) != 1
        or "Synthetic Study" not in text
        or "y = 2 * x + 1" not in text
    ):
        raise RuntimeError("Unexpected PDF identity, page count or extracted text")
    return {
        "scope": "installed_pdf_child_only",
        "binary_sha256": sha(binary.read_bytes()),
        "pdf_sha256": sha(source),
        "document_sha256": sha(raw),
        "engine": document["engine"],
        "pages": len(document["pages"]),
        "text_sha256": sha(text.encode()),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="sasoo-installed-") as tmp:
        report = check(args.binary.resolve(strict=True), Path(tmp))
    args.out.mkdir(parents=True, exist_ok=False)
    data = json.dumps(report, indent=2) + "\n"
    (args.out / "native-pdf.json").write_text(data, encoding="utf-8")
    print(data)

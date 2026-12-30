"""Run the installed PDF child against one repository-owned synthetic file."""

import argparse
from contextlib import closing
import hashlib
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import secrets
import socket
import sqlite3
import subprocess
import tempfile
import time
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
    "profile": "text-layer-v4",
    "options_hash": list(bytes.fromhex("7630a3322d428d2eff29564d96fb6658f1c678c042aa64e434c602b692a457eb")),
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
    # The importer moves the image bytes into PNG files and keeps the rest of the document.
    for image in document.get("images", []) + document.get("tables", []):
        del image["encoded"]
    return document, {
        "scope": "installed_pdf_child_only",
        "binary_sha256": sha(binary.read_bytes()),
        "pdf_sha256": sha(source),
        "document_sha256": sha(raw),
        "engine": document["engine"],
        "pages": len(document["pages"]),
        "text_sha256": sha(text.encode()),
    }


def check_stored(db, root, paper_id, document):
    rows = db.execute(
        "SELECT v.version,v.source_sha256,v.document_sha256,p.folder_name FROM pdf_candidate_versions v"
        " JOIN papers p ON p.id=v.paper_id WHERE v.paper_id=?",
        (paper_id,),
    ).fetchall()
    if len(rows) != 1 or rows[0][1] != sha(PDF.read_bytes()):
        raise RuntimeError("The import did not store exactly one version of the uploaded PDF")
    version, _, stored_sha, folder = rows[0]
    stored = (root / "library" / folder / ".sasoo-runtime/pdf" / version / "document.json").read_bytes()
    if sha(stored) != stored_sha or json.loads(stored) != document:
        raise RuntimeError("Stored extraction differs from the installed PDF child output")
    return stored_sha


def check_http(binary, root, report, document):
    root.mkdir()
    (root / ".sasoo-rust-isolated-fixture").write_bytes(b"synthetic-only\n")
    (root / ".sasoo-rust-development").write_bytes(b"isolated-replay-v1\n")
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    auth, stop = secrets.token_hex(32), secrets.token_hex(32)
    env = {key: os.environ[key] for key in ("SystemRoot", "WINDIR") if key in os.environ}
    env.update(HOME=str(root), TEMP=str(root), TMP=str(root), SASOO_API_TOKEN=auth,
               SASOO_SHUTDOWN_TOKEN=stop, SASOO_RUST_ISOLATED_ROOT=str(root),
               SASOO_RUST_DEV_RUNTIME="1")

    def send(method, path, expected=200, body=None, **headers):
        with closing(HTTPConnection("127.0.0.1", port, timeout=60)) as conn:
            if path != "/health":
                headers["Authorization"] = "Bearer " + auth
            conn.request(method, path, body, headers)
            response = conn.getresponse()
            raw = response.read()
            if response.status != expected:
                raise RuntimeError(f"{path} returned {response.status} instead of {expected}")
            return raw

    with subprocess.Popen(
        [binary, "--host", "127.0.0.1", "--port", str(port)], cwd=root, env=env
    ) as server:
        try:
            deadline = time.monotonic() + 25
            while time.monotonic() < deadline:
                if server.poll() is not None:
                    raise RuntimeError("Installed backend exited before readiness")
                try:
                    send("GET", "/health")
                    break
                except ConnectionRefusedError:
                    time.sleep(0.05)
            else:
                raise TimeoutError("Installed backend failed to start")
            body = (b'--fixture\r\nContent-Disposition: form-data; name="file"; filename="Synthetic.pdf"\r\n'
                    b'Content-Type: application/pdf\r\n\r\n' + PDF.read_bytes() + b'\r\n--fixture--\r\n')
            paper = json.loads(send("POST", "/api/papers/upload", 201, body, **{
                "Content-Type": "multipart/form-data; boundary=fixture",
                "X-Sasoo-Pdf-Operation-Id": str(uuid.uuid4()),
            }))
            if sha(send("GET", f"/api/papers/{paper['id']}/pdf")) != report["pdf_sha256"]:
                raise RuntimeError("HTTP download differs from the uploaded PDF")
            send("POST", "/shutdown", **{"X-Shutdown-Token": stop})
            if server.wait(timeout=30) != 0:
                raise RuntimeError("Installed backend failed to shut down cleanly")
        finally:
            if server.poll() is None:
                server.kill()
                server.wait()
    with closing(sqlite3.connect((root / "sasoo.db").as_uri() + "?mode=ro", uri=True)) as db:
        check_stored(db, root, paper["id"], document)
    report.update(scope="installed_pdf_child_and_http", upload=201, download=200, graceful_exit=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--http", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="sasoo-installed-") as tmp:
        binary = args.binary.resolve(strict=True)
        root = Path(tmp).resolve()
        document, report = check(binary, root)
        if args.http:
            check_http(binary, root / "http", report, document)
    args.out.mkdir(parents=True, exist_ok=False)
    data = json.dumps(report, indent=2) + "\n"
    (args.out / "native-pdf.json").write_text(data, encoding="utf-8")
    print(data)

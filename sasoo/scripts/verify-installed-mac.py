"""Archive and install a local internal app, then exercise it with an offline replay."""

import argparse
from contextlib import closing
import hashlib
import json
from pathlib import Path
import runpy
import shutil
import sqlite3
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
run = runpy.run_path(str(HERE / "verify-internal-electron-mac.py"))["run"]
native = runpy.run_path(str(HERE / "verify-installed-rust.py"))
PDF = native["PDF"].read_bytes()
PDF_HASH = native["sha"](PDF)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def verify(app, export, out):
    archive = out / "Internal.zip"
    installed = out / "Applications"
    installed.mkdir()
    subprocess.run(["ditto", "-c", "-k", "--sequesterRsrc", "--keepParent", app, archive], check=True)
    subprocess.run(["ditto", "-x", "-k", archive, installed], check=True)
    contents = installed / app.name / "Contents"
    binary = contents / "Resources/backend-rust/sasoo-backend"
    for relative in ("Resources/backend-rust/sasoo-backend", "Resources/app.asar", "MacOS/Sasoo Internal"):
        if digest(contents / relative) != digest(app / "Contents" / relative):
            raise RuntimeError("Installed files differ from the source app")
    report = {"archive_sha256": digest(archive), "asar_sha256": digest(contents / "Resources/app.asar")}
    with tempfile.TemporaryDirectory(prefix="sasoo-zip-") as tmp:
        root = Path(tmp).resolve()
        child = root / "child"
        child.mkdir()
        report["native"] = native["check"](binary, child)
        (root / ".sasoo-rust-isolated-fixture").write_text("synthetic-only\n")
        (root / ".sasoo-rust-development").write_text("isolated-replay-v1\n")
        cassette = Path("synthetic/uploads") / PDF_HASH
        (root / cassette).mkdir(parents=True)
        for name in (".synthetic-replay", "source.pdf", "config.json", "document.json",
                     "full_text.txt", "responses.json", "options.json", "visual.json"):
            shutil.copyfile(export / cassette / name, root / cassette / name)
        report["responses_sha256"] = digest(root / cassette / "responses.json")

        def check_page(page):
            # Use the installed renderer's authenticated loopback connection.
            report["replay"] = page.evaluate("""async bytes => {
                const api = window.electronAPI;
                const base = 'http://127.0.0.1:' + api.getBackendPort() + '/api/';
                const headers = {Authorization: 'Bearer ' + await api.getBackendAuthToken()};
                const request = async (path, expected, init={}) => {
                    const res = await fetch(base + path, {
                        ...init, headers:{...headers, ...init.headers}, signal: AbortSignal.timeout(45000)
                    });
                    if (res.status !== expected) throw Error(path + ' returned ' + res.status);
                    return res.json();
                };
                const form = new FormData();
                form.append('file', new Blob([new Uint8Array(bytes)], {type:'application/pdf'}), 'Synthetic.pdf');
                const paper = await request('papers/upload', 201, {
                    method:'POST', body:form, headers:{'x-sasoo-pdf-operation-id':crypto.randomUUID()}
                });
                const prefix = 'analysis/' + paper.id + '/';
                await request(prefix + 'run', 202, {method:'POST'});
                for (let i=0; i<300; i++) {
                    const {status, current_results} = await request(prefix + 'results', 200);
                    if (status.overall_status === 'completed') {
                        const phases = ['screening', 'citation', 'visual', 'recipe', 'deep_dive'];
                        if (status.progress_pct !== 100 || !phases.every(name => current_results[name])) throw Error('Incomplete core');
                        return {paper_id:paper.id, overall_status:status.overall_status,
                                progress_pct:status.progress_pct, phases};
                    }
                    if (['failed','cancelled'].includes(status.overall_status)) throw Error(status.overall_status);
                    await new Promise(resolve => setTimeout(resolve, 200));
                }
                throw Error('Analysis timed out');
            }""", list(PDF))

        report["electron"] = run(contents / "MacOS/Sasoo Internal", root, "rust", check_page)
        with closing(sqlite3.connect((root / "sasoo.db").as_uri() + "?mode=ro", uri=True)) as db:
            rows = db.execute(
                "SELECT source_sha256,document_sha256 FROM pdf_candidate_versions WHERE paper_id=?",
                (report["replay"]["paper_id"],),
            ).fetchall()
            if rows != [(PDF_HASH, report["native"]["document_sha256"])]:
                raise RuntimeError("Stored extraction differs from the installed PDF child output")
            report["saved_document_sha256"] = rows[0][1]
            if db.execute("PRAGMA quick_check").fetchall() != [("ok",)]:
                raise RuntimeError("Library integrity check failed")
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("--app", "--export", "--out"):
        parser.add_argument(flag, required=True, type=Path)
    args = parser.parse_args()
    args.out.mkdir(parents=True, exist_ok=False)
    result = verify(args.app.resolve(), args.export.resolve(), args.out.resolve())
    data = json.dumps(result, indent=2) + "\n"
    (args.out / "installed.json").write_text(data)
    print(data)

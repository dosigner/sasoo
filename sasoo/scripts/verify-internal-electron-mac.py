"""Exercise the unpacked internal macOS app without opening an existing profile."""

import hashlib
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import tempfile
import time

from playwright.sync_api import sync_playwright


def run(executable: Path, root: Path, selection: str | None) -> dict:
    mode = selection or "python"
    env = {**os.environ, "SASOO_RUST_ISOLATED_ROOT": str(root)}
    env.pop("SASOO_DEV_BACKEND", None)
    env.pop("SASOO_RUST_DEV_PORT", None)
    env.pop("SASOO_BACKEND", None)
    if selection:
        env["SASOO_BACKEND"] = selection
    log = root / f"{mode}-{time.time_ns()}.log"
    with log.open("wb") as stream:
        process = subprocess.Popen(
            [executable, "--remote-debugging-port=0", "--disable-gpu"],
            stdout=stream, stderr=stream, env=env,
        )
    try:
        for _ in range(120):
            text = log.read_text(errors="replace")
            endpoint = re.search(r"DevTools listening on (ws://127\.0\.0\.1:\d+/\S+)", text)
            if endpoint and f"[Main] {mode} backend started successfully" in text:
                break
            if process.poll() is not None or "Failed to start" in text or "Invalid Rust" in text:
                raise RuntimeError(f"{mode} startup failed")
            time.sleep(0.5)
        else:
            raise TimeoutError(f"{mode} startup timed out")

        with sync_playwright() as playwright:
            browser = playwright.chromium.connect_over_cdp(endpoint[1])
            page = browser.contexts[0].pages[0]
            page.wait_for_function("document.body.innerText.includes('연구 보관함')", timeout=20000)
            status = page.evaluate("""async () => {
                const api = window.electronAPI;
                const url = 'http://127.0.0.1:' + api.getBackendPort() + '/api/settings';
                const headers = { Authorization: 'Bearer ' + await api.getBackendAuthToken() };
                return (await fetch(url, { headers })).status;
            }""")
            if status != 200:
                raise RuntimeError(f"{mode} settings returned {status}")
    finally:
        if process.poll() is None:
            # Ask only this test process to quit through the normal application path.
            subprocess.run([
                "osascript", "-l", "JavaScript", "-e",
                'ObjC.import("AppKit"); '
                f'$.NSRunningApplication.runningApplicationWithProcessIdentifier({process.pid}).terminate',
            ], check=True, stdout=subprocess.DEVNULL)
            process.wait(timeout=30)
    text = log.read_text(errors="replace")
    if (process.returncode != 0 or "Process exited with code 0" not in text
            or "Shutdown request sent via HTTP" not in text):
        raise RuntimeError(f"{mode} failed to shut down cleanly")
    return {"selection": selection, "backend": mode, "library_dom": True,
            "settings_http": status, "graceful_exit": True}


def main():
    resources = (Path(__file__).resolve().parents[1] / "dist/internal/mac-arm64"
                 / "Sasoo Internal.app/Contents/Resources")
    executable = resources.parent / "MacOS/Sasoo Internal"
    binaries = [resources / name for name in (
        "app.asar", "backend-rust/sasoo-backend", "backend/sasoo-backend/sasoo-backend",
    )]
    hashes = {str(p.relative_to(resources)): hashlib.sha256(p.read_bytes()).hexdigest() for p in binaries}
    with tempfile.TemporaryDirectory(prefix="sasoo-internal-") as tmp:
        root = Path(tmp)
        (root / ".sasoo-rust-isolated-fixture").write_text("synthetic-only\n")
        (root / ".sasoo-rust-development").write_text("isolated-replay-v1\n")
        results = [run(executable, root, choice) for choice in ("python", "rust", None)]
        for mode in ("python", "rust"):
            backup, = root.glob(f"before-{mode}-*/sasoo.db")
            if not (backup.parent / "receipt.json").is_file():
                raise RuntimeError("Missing backup receipt")
            with sqlite3.connect(f"{backup.as_uri()}?mode=ro", uri=True) as db:
                if db.execute("PRAGMA quick_check").fetchone() != ("ok",):
                    raise RuntimeError("Invalid backup")
        print(json.dumps({"sha256": hashes, "steps": results, "backup_checks": 2}, indent=2))


if __name__ == "__main__":
    main()

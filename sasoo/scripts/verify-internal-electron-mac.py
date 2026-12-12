"""Exercise the unpacked internal macOS app without opening an existing profile."""

import argparse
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


def run(executable: Path, root: Path, selection: str | None, check_page=None, *,
        expected_backend: str | None = None) -> dict:
    mode = expected_backend or selection or "python"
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
            if check_page is not None:
                check_page(page)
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


def check_candidate(executable: Path, root: Path, current: str, target: str | None) -> dict:
    def check_page(page):
        errors = []
        page.on("pageerror", lambda _: errors.append("page"))
        page.on("console", lambda msg: errors.append("console") if msg.type == "error" else None)
        page.evaluate('location.hash = "/settings"')
        group = page.get_by_role("radiogroup", name="다음 실행에서 사용할 분석 서버")
        group.wait_for(timeout=10000)
        if group.get_by_role("radio", name=current.title()).get_attribute("aria-checked") != "true":
            raise RuntimeError("Wrong initial backend selection")
        if target:
            group.get_by_role("radio", name=target.title()).click()
            page.wait_for_function("""async next => {
                const state = await window.electronAPI.backendPreference();
                return state.next === next && !state.overridden;
            }""", arg=target, timeout=5000)
            group.locator('[aria-checked=true]').filter(has_text=target.title()).wait_for(timeout=5000)
        if page.evaluate("async () => (await window.electronAPI.backendPreference()).active") != current:
            raise RuntimeError("Backend changed without restarting")
        for width in (1200, 800):
            page.set_viewport_size({"width": width, "height": 840})
            if not group.evaluate("(el) => el.scrollWidth <= el.clientWidth"):
                raise RuntimeError(f"Backend selection overflows at {width} px")
        if errors:
            raise RuntimeError(f"Settings reported {len(errors)} browser errors")

    result = run(executable, root, None, check_page, expected_backend=current)
    return {**result, "next": target or current, "settings_errors": 0, "widths_px": [1200, 800]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", type=Path, default=Path(__file__).resolve().parents[1]
                        / "dist/internal/mac-arm64/Sasoo Internal.app")
    parser.add_argument("--rust-default", action="store_true",
                        help="Switch through Settings on a Rust-default internal build.")
    args = parser.parse_args()
    resources = args.app.resolve() / "Contents/Resources"
    executable = resources.parent / "MacOS/Sasoo Internal"
    binaries = [resources / name for name in (
        "app.asar", "backend-rust/sasoo-backend", "backend/sasoo-backend/sasoo-backend",
    )]
    hashes = {str(p.relative_to(resources)): hashlib.sha256(p.read_bytes()).hexdigest() for p in binaries}
    with tempfile.TemporaryDirectory(prefix="sasoo-internal-") as tmp:
        root = Path(tmp)
        (root / ".sasoo-rust-isolated-fixture").write_text("synthetic-only\n")
        (root / ".sasoo-rust-development").write_text("isolated-replay-v1\n")
        if args.rust_default:
            results = [check_candidate(executable, root, current, target) for current, target in (
                ("rust", "python"), ("python", "rust"), ("rust", None),
            )]
        else:
            results = [run(executable, root, choice) for choice in ("python", "rust", None)]
        backup_checks = 0
        for mode in ("python", "rust"):
            backups = list(root.glob(f"before-{mode}-*/sasoo.db"))
            # Rust snapshots each new ownership period, including first launch.
            expected = 2 if args.rust_default and mode == "rust" else 1
            if len(backups) != expected:
                raise RuntimeError(f"Expected {expected} backups for {mode}, got {len(backups)}")
            for backup in backups:
                if not (backup.parent / "receipt.json").is_file():
                    raise RuntimeError("Missing backup receipt")
                with sqlite3.connect(f"{backup.as_uri()}?mode=ro", uri=True) as db:
                    if db.execute("PRAGMA quick_check").fetchone() != ("ok",):
                        raise RuntimeError("Invalid backup")
                backup_checks += 1
        print(json.dumps({"sha256": hashes, "steps": results, "backup_checks": backup_checks}, indent=2))


if __name__ == "__main__":
    main()

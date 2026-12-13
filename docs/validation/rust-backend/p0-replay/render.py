"""Render the saved offline comparison fixtures in a disconnected Chromium context."""

import base64
import hashlib
import json
import sys
from pathlib import Path

from playwright.sync_api import sync_playwright

root, main = map(Path, sys.argv[1:3])


def sha(b):
    return hashlib.sha256(b).hexdigest()


def read(p):
    return json.loads(p.read_text())


artifacts = {}
for i in range(1, 11):
    name = f"P{i:02}"
    for engine, folder in (
        ("rust", root / "final" / name),
        ("python", Path((root / name / "python-path").read_text().strip())),
    ):
        items = read(folder / "local.json")["visualization"]["items"]
        assert len(items) == 3 and all(x["status"] == "completed" for x in items)
        for item in items:
            tool = item["tool"]
            if tool == "paperbanana":
                value = (
                    base64.b64decode(item["image_url"].split(",")[1])
                    if engine == "rust"
                    else (
                        folder / "python/library/Synthetic/paperbanana/method.png"
                    ).read_bytes()
                )
            else:
                value = item[tool + "_code"].encode()
            key = sha(value)
            rec = artifacts.setdefault(
                key, {"engine": engine, "tool": tool, "refs": [], "data": value}
            )
            rec["refs"].append(engine + "/" + name)
with sync_playwright() as pw:
    browser = pw.chromium.launch()
    ctx = browser.new_context(offline=True, viewport={"width": 850, "height": 650})
    errors = []
    labels = ["광학 경로 정렬", "기준 파장 설정", "출력 확인"]
    for rec in artifacts.values():
        page = ctx.new_page()
        page.on("pageerror", lambda e: errors.append(str(e)))
        page.on(
            "console",
            lambda msg: errors.append(msg.text) if msg.type == "error" else None,
        )
        raw = rec.pop("data")
        if rec["tool"] == "mermaid":
            page.add_script_tag(
                path=str(
                    main / "sasoo/frontend/node_modules/mermaid/dist/mermaid.min.js"
                )
            )
            page.evaluate(
                """async src=>{mermaid.initialize({startOnLoad:false,securityLevel:'strict'});const o=await mermaid.render('diagram',src);document.body.innerHTML=o.svg}""",
                raw.decode(),
            )
            nodes = page.locator("svg g.node").all_text_contents()
            assert [s.strip() for s in nodes] == labels and page.locator(
                "svg path.flowchart-link"
            ).count() == 2, nodes
            rec["nodes"] = len(nodes)
        elif rec["tool"] == "paperbanana":
            size = page.evaluate(
                """async data=>{const i=new Image();i.src='data:image/png;base64,'+data;document.body.append(i);await i.decode();return [i.naturalWidth,i.naturalHeight]}""",
                base64.b64encode(raw).decode(),
            )
            assert min(size) > 0
            rec["size"] = size
        else:
            page.set_content(raw.decode())
            if rec["engine"] == "rust":
                slider = page.locator("#method-step")
                slider.focus()
                seen = [page.locator("[aria-current=step]").inner_text()]
                for _ in range(2):
                    slider.press("ArrowRight")
                    seen.append(page.locator("[aria-current=step]").inner_text())
            else:
                button = page.locator("button")
                seen = [button.inner_text()]
                for _ in range(2):
                    button.click()
                    seen.append(button.inner_text())
            assert seen == labels, seen
            rec["steps"] = len(seen)
        page.close()
    browser.close()
assert not errors, errors
(root / "render.json").write_text(json.dumps(artifacts, indent=2))
print(
    len(artifacts),
    "distinct objects",
    sum(len(i["refs"]) for i in artifacts.values()),
    "references",
)

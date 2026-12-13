"""Copy only the pinned input files into a new run, never an old result or DB."""

import hashlib
import json
import shutil
import sys
from pathlib import Path

if not __debug__:
    raise RuntimeError("Requires assertions")
here = Path(__file__).resolve().parent
samples, costs, out = (Path(p).resolve() for p in sys.argv[1:])
baseline = json.loads((here / "baseline.json").read_text())


def sha(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()


for group, records in baseline.items():
    source = costs if group == "cost" else samples / group
    assert len(records) == 10
    for name, record in records.items():
        folder = out / group / name
        folder.mkdir(parents=True)
        cassette = folder / "cassette"
        cassette.mkdir()
        for key in (".synthetic-replay", "source.pdf", "config.json", "document.json",
                    "full_text.txt", "options.json", "responses.json", "visual.json"):
            shutil.copyfile(source / name / "cassette" / key, cassette / key)
        hashes = {p.name: sha(p) for p in cassette.iterdir()}
        digest = hashlib.sha256(json.dumps(hashes, sort_keys=True).encode()).hexdigest()
        assert digest == record["bundle"], (group, name, "cassette")
        assert hashes["source.pdf"] == record["pdf"] == sha(source / name / "input.pdf")
        (folder / "input.pdf").hardlink_to(cassette / "source.pdf")
        if group == "robot":
            shutil.copyfile(source / name / "authors.txt", folder / "authors.txt")
            assert sha(folder / "authors.txt") == record["authors_sha256"]
print("Verified four sets of ten pinned inputs")

"""Reuse the full visualization protocol, recording a separate metadata-corrected run."""

import os
import subprocess
import sys
from pathlib import Path

here = Path(__file__).resolve().parent
q, kind, engine = sys.argv[1:]
q = Path(q)
group = q / kind
m = here.parents[3]
path = here / (engine + "_replay.py")

for p in sorted(group.glob("P??")):
    if engine == "python":
        target = p / "py-run"
        if (target / "python.json").exists():
            continue
        target.mkdir()
        cmd = [
            "sandbox-exec",
            "-p",
            "(version 1)(allow default)(deny network-outbound)",
            sys.executable,
            "-B",
            path,
            p,
            m,
        ]
    else:
        target = group / "final" / p.name
        if (target / "rust.json").exists():
            continue
        cmd = [
            sys.executable,
            "-B",
            path,
            q / "sasoo-backend",
            group,
            group / "final",
            p.name,
        ]
    with (p / (engine + ".log")).open("w") as log:
        result = subprocess.run(
            cmd,
            env={"HOME": str(target), "PATH": os.defpath, "TMPDIR": str(q)},
            cwd=target if engine == "python" else q,
            stdout=log,
            stderr=log,
            check=False,
            timeout=350,
        )
    print(kind, engine, p.name, result.returncode, flush=True)
    result.check_returncode()
    if engine == "python":
        (p / "python-path").write_text(str(target))

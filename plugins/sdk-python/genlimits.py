#!/usr/bin/env python3
"""Makes coxswain_plugin/limits.py from the host's limits.rs and copies the host's contract into
coxswain_plugin/wit/, so they cannot drift apart. packaging/kits.sh fails when they have."""
import re
from pathlib import Path

here = Path(__file__).resolve().parent
core = here / "../../crates/coxswain-core"
for f in ("preview.wit", "parallel.wit"):
    (here / "coxswain_plugin/wit" / f).write_bytes((core / "wit" / f).read_bytes())
src = (core / "src/plugins/limits.rs").read_text()
out = ['"""The contract\'s limits, as Coxswain checks them: made by genlimits.py from coxswain-core\'s',
       '`src/plugins/limits.rs`; do not edit."""', ""]
doc = []
for line in src.splitlines():
    s = line.strip()
    if s.startswith("///"):
        doc.append("# " + s[3:].strip())
        continue
    m = re.match(r"pub const ([A-Z_0-9]+): \w+ = (.+);$", s)
    if m:
        out += doc + [f"{m.group(1)} = {m.group(2)}"]
    if not s.startswith("//"):
        doc = []
(here / "coxswain_plugin" / "limits.py").write_text("\n".join(out) + "\n")

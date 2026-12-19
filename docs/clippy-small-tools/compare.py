#!/usr/bin/env python3
"""Compare syntax-lint with what clippy reports on the same tree, per lint.

    compare.py <tree> <target-dir> <clippy.json> <syntax-lint.out> [-v]

<tree>              the checkout both ran on
<target-dir>        the cargo target directory of clippy's run (its dep-info says which files it compiled)
<clippy.json>       `cargo clippy --message-format=json -- --force-warn clippy::<lint>..` (--force-warn reports a site
                    an `#[allow]` covers too)
<syntax-lint.out>   `syntax-lint --ignore-suppressions .` run from <tree>

A site is (lint, file, line). Only files clippy compiled count, so code behind a `cfg` or feature this build left out
is not held against either side; the extra sites it holds are listed as "extra" and counted apart.
"""
import collections
import glob
import json
import re
import sys

tree, target, clippy_json, tool_out = (sys.argv[i] for i in range(1, 5))
tree = tree.rstrip("/") + "/"

gt = set()
for line in open(clippy_json):
    try:
        message = json.loads(line)
    except ValueError:
        continue
    if message.get("reason") != "compiler-message":
        continue
    msg = message["message"]
    code = (msg.get("code") or {}).get("code") or ""
    primary = [s for s in msg["spans"] if s["is_primary"]]
    if code.startswith("clippy::") and primary:
        gt.add((code[len("clippy::"):], primary[0]["file_name"], primary[0]["line_start"]))

compiled = set()
for dep_info in glob.glob(f"{target}/*/deps/*.d") + glob.glob(f"{target}/*/examples/*.d"):
    for line in open(dep_info):
        for path in re.findall(r"(?:^|\s)(\S+\.rs)\b", line):
            path = path[len(tree):] if path.startswith(tree) else path
            if not path.startswith(("/", "..")):
                compiled.add(path)

tool = set()
for line in open(tool_out):
    m = re.match(r"\./(.+?):(\d+):(\d+): error: clippy::(\w+)", line)
    if m:
        tool.add((m[4], m[1], int(m[2])))
in_compiled = {x for x in tool if x[1] in compiled}
print(f"files clippy compiled {len(compiled)}; tool sites {len(tool)}, in those files {len(in_compiled)}; clippy sites {len(gt)}")
for lint in sorted({x[0] for x in gt | tool}):
    g = {x for x in gt if x[0] == lint}
    p = {x for x in in_compiled if x[0] == lint}
    print(f"{lint}: clippy {len(g)}, tool {len(p)}, both {len(g & p)}, missed {len(g - p)}, extra {len(p - g)}")
    if "-v" in sys.argv:
        for x in sorted(g - p)[:10]:
            print("  missed", x)
        for x, n in collections.Counter(x[1] for x in p - g).most_common(10):
            print("  extra in", x, n)

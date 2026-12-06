#!/usr/bin/env python3
"""The fake model's scripts for the three workloads, as `capture.py` reads them (a list of steps: a text answer, or
a tool call with its arguments), written to OUTDIR/w1.json, w2.json and w3.json:

  W1  "hi": one text answer.
  W2  read src/big.py (2,000 lines), run `seq -f 'output line %g' 1 5000`, grep "return" in src, then answer.
  W3  one 60-step turn: 59 steps, each a 240-byte paragraph and one call in rotation (read a 76-line module,
      `ls -la src`, `seq -f 'output line %g' 1 150`, grep `module_fn_N\\b` in src), the 60th step the answer.

The tool names are Code Arena's own (read_file{path,offset,limit}, run_shell{command}, grep{pattern,path}).
"""
import json
import os
import sys

out = sys.argv[1] if len(sys.argv) > 1 else "."
os.makedirs(out, exist_ok=True)
MODULES = ["main", "models", "store", "api", "util", "config", "report", "cli", "errors"]
PARA = ("I am going on with the survey of the project, one step at a time: I look at a module, a listing, some output "
        "and a search in turn, and I keep what I find in mind so that I can say at the end what the project holds, "
        "how it is laid out and what stands out in it.")

w1 = [{"text": "Hello."}]
w2 = [
    {"tool": "read_file", "args": {"path": "src/big.py"}},
    {"tool": "run_shell", "args": {"command": "seq -f 'output line %g' 1 5000"}},
    {"tool": "grep", "args": {"pattern": "return", "path": "src"}},
    {"text": "I read the file, ran the command and searched for the word: the code is regular and returns dicts."},
]
w3 = []
for i in range(59):
    kind = i % 4
    if kind == 0:
        call = {"tool": "read_file", "args": {"path": f"src/{MODULES[(i // 4) % len(MODULES)]}.py"}}
    elif kind == 1:
        call = {"tool": "run_shell", "args": {"command": "ls -la src"}}
    elif kind == 2:
        call = {"tool": "run_shell", "args": {"command": "seq -f 'output line %g' 1 150"}}
    else:
        call = {"tool": "grep", "args": {"pattern": f"{MODULES[(i // 4) % len(MODULES)]}_fn_{i % 12}\\b", "path": "src"}}
    w3.append({**call, "text_before": PARA[:240]})
w3.append({"text": "The survey is done: nine small modules and one big generated one."})
for name, script in (("w1", w1), ("w2", w2), ("w3", w3)):
    with open(os.path.join(out, f"{name}.json"), "w") as f:
        json.dump(script, f, indent=1)
print(f"wrote {out}/w1.json w2.json w3.json ({len(w1)}, {len(w2)}, {len(w3)} steps)")

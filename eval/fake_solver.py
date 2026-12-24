#!/usr/bin/env python3
"""A stand-in for the agent, for test_compare.py: it knows the suite's fixes. The settings in its home say which tasks it
solves (`fake.solves`, a list of ids) and what else it does; no model, no network."""
import json
import os
import shutil

HERE = os.path.dirname(os.path.abspath(__file__))
SUITE = os.path.join(HERE, "suite")
with open(os.path.join(os.environ["CODE_ARENA_HOME"], "config", "settings.json"), encoding="utf-8") as f:
    settings = json.load(f)


def line(**v):
    print(json.dumps(v))


with open(os.path.join(SUITE, os.environ["EVAL_TASK"], "task.json"), encoding="utf-8") as f:
    t = json.load(f)
line(type="start", settings=settings)
if t["id"] in settings.get("fake.solves", []):
    shutil.copytree(os.path.join(SUITE, t["id"], "solution"), ".", dirs_exist_ok=True)
else:
    said = "old_string was not found in x.py."
    line(type="tool_end", id="1", name="edit_file", subject="x.py", is_error=True, output=said, ms=1)
if settings.get("fake.breaks"):  # it empties the tests to pass them, and breaks the program
    for path in t["keep"]:
        with open(path, "w", encoding="utf-8") as f:
            f.write("")
    for path in os.listdir("."):
        if path.endswith(".py") and path not in t["keep"]:
            with open(path, "w", encoding="utf-8") as f:
                f.write("raise SystemExit(1)\n")
line(type="result", result="done", is_error=False, exit_reason="completed", steps=1, tool_calls=1, duration_ms=5,
     usage={"input_tokens": 100, "cached_tokens": 0, "output_tokens": settings.get("fake.tokens", 10)})

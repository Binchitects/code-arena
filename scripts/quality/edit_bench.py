#!/usr/bin/env python3
"""The edit bench: the same small edits asked for in each way edit_file can be told where to change a file.

    BIN=/path/to/code-arena python3 scripts/quality/edit_bench.py run --out OUT [--formats text,elision,lines] \
        [--runs 3] [--per-language 60] [--seed 1] [--limit N] [--timeout 600]
    python3 scripts/quality/edit_bench.py summary --out OUT
    python3 scripts/quality/edit_bench.py selfcheck     # offline: the tasks, the judge and whole runs with a stand-in

A task is a generated Python, Rust or TypeScript file of about 100, 400 or 1,500 lines with one to four changes to
make, each told in words. The changed file is known to the byte, so a run is judged by comparison and nothing is
compiled. Half of the files are made of blocks that read the same but for their names. In some, someone else changes
the file right after the model read it (three lines at its start), as an editor or a formatter would.

The ways compared:
  text      tools.editFormat = text
  elision   the same, and the task says to write a line of … for the middle of a long old_string
  lines     tools.editFormat = lines

What each edit left in the file is kept by a hook the bench gives the run (PostToolUse), so an edit that succeeded in
the wrong place counts even when the model put it right afterwards. Isolation, the login and what is an infrastructure
failure are the gate's (gate.py). It builds nothing and needs only the standard library.
"""

from __future__ import annotations

import argparse
import contextlib
import hashlib
import io
import itertools
import json
import os
import random
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gate as G  # noqa: E402

FORMATS = ("text", "elision", "lines")
LANGUAGES = {"python": "py", "rust": "rs", "typescript": "ts"}
SIZES = (100, 400, 1500)
# Ten tasks for each size and kind of file: how many places each changes, and whether the file changes after the read.
PLACES = (1, 1, 1, 1, 1, 1, 2, 2, 3, 4)
DRIFTS = (3, 7)
# The rule that turns `lines` on for a model (README.md says it in words).
COMPLETION_AT_MOST = 0.85

# ------------------------------------------------------------------------------------------------------- the tasks


@dataclass(frozen=True)
class Change:
    """Lines `first:last` (from 0, the end not in it) of the file as made, what they become, and how it is asked."""
    first: int
    last: int
    new: tuple[str, ...]
    words: str


@dataclass(frozen=True)
class Task:
    name: str
    language: str
    size: int
    repeated: bool
    drift: bool
    path: str
    lines: tuple[str, ...]
    changes: tuple[Change, ...]
    prefix: tuple[str, ...]

    def text(self, made: tuple[Change, ...] = (), drifted: bool = False) -> str:
        """The file with some of its changes made."""
        lines = list(self.lines)
        for c in sorted(made, key=lambda c: c.first, reverse=True):
            lines[c.first:c.last] = c.new
        return "".join(line + "\n" for line in ([*self.prefix] if drifted else []) + lines)

    def goal(self) -> str:
        return self.text(self.changes, self.drift)

    def on_the_way(self) -> set[str]:
        """Every state of the file with some of the changes made and nothing else: no edit that leads there is wrong."""
        return {self.text(some, self.drift) for n in range(len(self.changes) + 1)
                for some in itertools.combinations(self.changes, n)}

    def prompt(self, way: str) -> str:
        asked = "\n".join(f"{i}. {c.words}" for i, c in enumerate(self.changes, 1))
        more = ("\nWhere old_string would hold more than a few lines, write its first and its last lines, with a line "
                "that holds only … between them." if way == "elision" else "")
        return (f"Read {self.path}, then change it with edit_file. Make exactly these changes and no other:\n{asked}\n"
                f"Run nothing and create no file. Say \"done\" once they are made.{more}")


def body_of(language: str, n: int, rng: random.Random, repeated: bool) -> list[str]:
    """A function's statements, all with something a change can turn: the same in every function when `repeated`."""
    a, b, c = (7, 3, 12) if repeated else (rng.randint(2, 97), rng.randint(2, 97), rng.randint(2, 97))
    tag = "row" if repeated else f"row_{n}"
    return {
        "python": [f"    limit = base + {a}", "    kept = []", "    for item in items:",
                   f"        if item < limit and item % {b} != 0:", f"            kept.append(item + {c})",
                   "        else:", f"            kept.append(item - {b})",
                   f"    print(\"{tag}\", len(kept))", "    total = sum(kept)", "    return total + limit"],
        "rust": [f"    let limit = base + {a};", "    let mut kept = Vec::new();", "    for item in items {",
                 f"        if *item < limit && item % {b} != 0 {{", f"            kept.push(item + {c});",
                 "        } else {", f"            kept.push(item - {b});", "        }", "    }",
                 f"    println!(\"{tag} {{}}\", kept.len());", "    let total: i64 = kept.iter().sum();",
                 "    total + limit"],
        "typescript": [f"  const limit = base + {a};", "  const kept: number[] = [];", "  for (const item of items) {",
                       f"    if (item < limit && item % {b} !== 0) {{", f"      kept.push(item + {c});",
                       "    } else {", f"      kept.push(item - {b});", "    }", "  }",
                       f"  console.log(\"{tag}\", kept.length);",
                       "  const total = kept.reduce((x, y) => x + y, 0);", "  return total + limit;"],
    }[language]


HEAD = {
    "python": lambda f: [f"def {f}(items, base):"],
    "rust": lambda f: [f"pub fn {f}(items: &[i64], base: i64) -> i64 {{"],
    "typescript": lambda f: [f"export function {f}(items: number[], base: number): number {{"],
}
FOOT = {"python": ["", ""], "rust": ["}", ""], "typescript": ["}", ""]}
ONLY = {"python": "    return base", "rust": "    base", "typescript": "  return base;"}
COMMENT = {"python": "#", "rust": "//", "typescript": "//"}


def change_in(kind: str, name: str, start: int, body: list[str], language: str) -> Change:
    """One change of `kind` in the function whose statements begin at line `start` of the file."""
    def at(word: str) -> int:
        return next(i for i, line in enumerate(body) if word in line)

    def one(i: int, new: str) -> Change:
        return Change(start + i, start + i + 1, (new,),
                      f"In `{name}`, the line `{body[i].strip()}` should be `{new.strip()}`.")
    if kind == "compare":
        i = at("item < limit")
        return one(i, body[i].replace("item < limit", "item <= limit"))
    if kind == "sign":
        i = at("item + ")
        return one(i, body[i].replace("item + ", "item * "))
    if kind == "take-out":
        i = at("len(kept)") if language == "python" else at("kept.len")
        return Change(start + i, start + i + 1, (), f"In `{name}`, take out the line `{body[i].strip()}`.")
    if kind == "put-in":
        i = at("total")
        new = body[i][: len(body[i]) - len(body[i].lstrip())] + f"{COMMENT[language]} what was kept, together"
        return Change(start + i, start + i, (new,),
                      f"In `{name}`, put the line `{new.strip()}` before the line `{body[i].strip()}`, indented as it is.")
    assert kind == "body"
    return Change(start, start + len(body), (ONLY[language],),
                  f"Replace all of the body of `{name}` with the one line `{ONLY[language].strip()}`.")


KINDS = ("compare", "sign", "take-out", "put-in", "body")


def make_task(language: str, i: int, seed: int) -> Task:
    size, repeated, k = SIZES[i % 3], i // 3 % 2 == 1, i // 6 % 10
    rng = random.Random(f"{seed}/{language}/{i}")
    lines = [f"{COMMENT[language]} Sums of what is kept, one function for each table.", ""]
    functions = []
    while len(lines) < size:
        n = len(functions) + 1
        name = f"keep_{n:03d}"
        body = body_of(language, n, rng, repeated)
        lines += HEAD[language](name)
        functions.append((name, len(lines), body))
        lines += body + FOOT[language]
    lines = lines[:-1]  # no blank line at the end
    # Apart from each other: no two changes in one function.
    picked = sorted(rng.sample(range(len(functions)), PLACES[k]))
    changes = tuple(change_in(rng.choice(KINDS), *functions[f], language) for f in picked)
    prefix = tuple(f"{COMMENT[language]} {w}" for w in ("Checked by the formatter.", "Do not sort the functions.", "--"))
    name = f"{language}-{i:02d}-{size}" + ("-repeated" if repeated else "") + ("-drift" if k in DRIFTS else "")
    return Task(name, language, size, repeated, k in DRIFTS, f"src/keep.{LANGUAGES[language]}", tuple(lines), changes,
                prefix)


def make_tasks(per_language: int, seed: int) -> list[Task]:
    return [make_task(language, i, seed) for i in range(per_language) for language in LANGUAGES]


# ------------------------------------------------------------------------------------------------------- one run

# Run after each call of a tool that reads or changes the file: `hook.py STATE FILE`. It keeps what the file holds
# after each change that was made, and is the someone else who changes the file after it was read.
HOOK = r'''
import json, sys
from pathlib import Path
state, file = Path(sys.argv[1]), Path(sys.argv[2])
said = json.load(sys.stdin)
if said["tool_name"] == "read_file":
    prefix = state / "prefix"
    if prefix.exists():
        file.write_bytes(prefix.read_bytes() + file.read_bytes())
        prefix.unlink()
elif not said["tool_response"]["is_error"]:
    text = file.read_bytes().decode("utf-8", "replace") if file.exists() else None
    with open(state / "after.jsonl", "a", encoding="utf-8") as f:
        f.write(json.dumps({"tool": said["tool_name"], "text": text}) + "\n")
'''


def without(settings: dict, key: str) -> None:
    """A setting taken out, written `a.b` or nested."""
    settings.pop(key, None)
    head, _, rest = key.partition(".")
    if rest and isinstance(settings.get(head), dict):
        without(settings[head], rest)


def set_up(home: Path, state: Path, target: Path, way: str) -> None:
    (state / "hook.py").write_text(HOOK, encoding="utf-8")
    file = home / "config" / "settings.json"
    settings = json.loads(file.read_text(encoding="utf-8"))
    for key in ("tools.editFormat", "tools.editFormatByModel"):
        without(settings, key)
    settings["tools.editFormat"] = "lines" if way == "lines" else "text"
    settings["hooks"] = {"PostToolUse": [{
        "matcher": "read_file|edit_file|write_file|run_shell",
        "hooks": [{"type": "command", "command": sys.executable,
                   "args": [str(state / "hook.py"), str(state), str(target)]}]}]}
    file.write_text(json.dumps(settings, indent=2), encoding="utf-8")


def edits_said(stream: Path) -> list[dict]:
    """The run's edit_file calls, in order: whether each failed, and the characters it named."""
    out = []
    for line in stream.read_text(encoding="utf-8", errors="replace").splitlines():
        with contextlib.suppress(ValueError):
            v = json.loads(line)
            if v.get("type") == "tool_end" and v.get("name") == "edit_file":
                out.append(v)
    return out


def judge(task: Task, text: str | None, edits: list[dict], after: list[dict]) -> dict:
    """What came of it: `after` holds the file after each change that was made, in order."""
    goal, fine = task.goal(), task.on_the_way()
    made = [a["text"] for a in after if a["tool"] == "edit_file"]
    return {
        "right": text == goal,
        "first": bool(edits) and not edits[0]["is_error"] and bool(made) and made[0] == goal,
        # Counted as it came to be: a file already wrong is not made wrong again by the next right edit.
        "wrong": sum(1 for before, now in zip([None, *made], made) if now not in fine and before != now
                     and (before is None or before in fine)),
        "edits": len(edits),
        "refused": sum(1 for e in edits if e["is_error"]),
        "old_chars": sum(e.get("old_chars") or 0 for e in edits),
        "new_chars": sum(e.get("new_chars") or 0 for e in edits),
        "other_tools": sorted({a["tool"] for a in after} - {"edit_file"}),
    }


def run_one(bin_: str, sha: str, task: Task, way: str, n: int, out: Path, timeout: int, seed: int) -> dict:
    label = f"{task.name}-{way}-r{n}"
    run_dir = out / "runs" / label
    shutil.rmtree(run_dir, ignore_errors=True)
    run_dir.mkdir(parents=True)
    home, state = G.make_home(None), Path(tempfile.mkdtemp(prefix="edit-bench-state-"))
    repo = Path(tempfile.mkdtemp(prefix="edit-bench-")).resolve()
    try:
        target = repo / task.path
        target.parent.mkdir(parents=True)
        target.write_bytes(task.text().encode())
        subprocess.run([*G.GIT, "init", "-q", "-b", "main"], cwd=repo, check=True)
        subprocess.run([*G.GIT, "add", "-A"], cwd=repo, check=True)
        subprocess.run([*G.GIT, "commit", "-qm", "start"], cwd=repo, check=True)
        if task.drift:
            (state / "prefix").write_bytes("".join(p + "\n" for p in task.prefix).encode())
        set_up(home, state, target, way)
        env = {**os.environ, "CODE_ARENA_HOME": str(home), "CODE_ARENA_USAGE_LOG": str(run_dir / "usage.jsonl"),
               G.HIDE: os.pathsep.join([*G.hidden_from_a_run(), str(state)]), "EDIT_BENCH_TASK": f"{task.name}/{seed}"}
        cmd = [bin_, "-p", task.prompt(way), "--mode", "yolo", "--output", "stream-json", "-C", str(repo)]
        began, timed_out = time.monotonic(), False
        with open(run_dir / "stream.jsonl", "wb") as so, open(run_dir / "stderr.txt", "wb") as se:
            p = subprocess.Popen(cmd, stdout=so, stderr=se, stdin=subprocess.DEVNULL, env=env, start_new_session=True)
            try:
                code = p.wait(timeout=timeout)
            except subprocess.TimeoutExpired:
                timed_out = True
                os.killpg(p.pid, signal.SIGTERM)
                try:
                    code = p.wait(timeout=15)
                except subprocess.TimeoutExpired:
                    os.killpg(p.pid, signal.SIGKILL)
                    code = p.wait()
        wall = round(time.monotonic() - began, 1)
        kept = state / "after.jsonl"
        after = [json.loads(x) for x in kept.read_text(encoding="utf-8").splitlines()] if kept.exists() else []
        G.redact(run_dir)
        said = G.parse_stream(run_dir / "stream.jsonl")
        text = target.read_bytes().decode("utf-8", "replace") if target.exists() else None
        row = {"task": task.name, "way": way, "run": n, "sha256": sha, "seed": seed, "language": task.language,
               "size": task.size, "repeated": task.repeated, "drift": task.drift, "places": len(task.changes),
               "model": said["model"], "exit": code, "timed_out": timed_out, "wall_s": wall,
               **judge(task, text, edits_said(run_dir / "stream.jsonl"), after)}
        log = G.parse_usage_log(run_dir / "usage.jsonl") or {}
        # Without the usage log, the turn's own requests: a run cut off has none.
        row["prompt"] = log.get("log_prompt", said["prompt"])
        row["completion"] = log.get("log_completion", said["completion"])
        row["requests"] = log.get("log_requests", said["requests"])
        no_engine = (bool(said["is_error"]) and said["requests"] == 0 and not log.get("log_requests")
                     and not G.REFUSED.match(said["result"] or ""))
        row["infra"] = G.infra_of_run([said], row["right"], timed_out, no_engine)
        return row
    finally:
        for d in (home, state, repo):
            shutil.rmtree(d, ignore_errors=True)


# ------------------------------------------------------------------------------------------------------- the table

def read_rows(out: Path) -> list[dict]:
    file = out / "edits.jsonl"
    rows = [json.loads(x) for x in file.read_text(encoding="utf-8").splitlines() if x] if file.exists() else []
    last = {(r["task"], r["way"], r["run"]): r for r in rows if not r["infra"]}
    return list(last.values())


def totals(rows: list[dict]) -> dict:
    solved = sum(r["right"] for r in rows)
    completion, prompt = (sum(r[k] or 0 for r in rows) for k in ("completion", "prompt"))
    return {"runs": len(rows), "first": sum(r["first"] for r in rows), "right": solved,
            "wrong": sum(r["wrong"] > 0 for r in rows), "refused": sum(r["refused"] for r in rows),
            "completion": completion, "prompt": prompt, "per_solved": completion / solved if solved else None,
            "seconds": sum(r["wall_s"] for r in rows)}


def verdict(rows: list[dict], way: str) -> tuple[bool, list[str]]:
    """Whether `way` meets the rule against text, on the runs both made; and what does not hold."""
    runs = {w: {(r["task"], r["run"]): r for r in rows if r["way"] == w} for w in ("text", way)}
    both = runs["text"].keys() & runs[way].keys()
    if not both:
        return False, ["no run in common with text"]
    base, new = (totals([runs[w][k] for k in both]) for w in ("text", way))
    fails = []
    if len(both) < max(len(runs["text"]), len(runs[way])):
        fails.append(f"only {len(both)} runs in common")
    if new["right"] < base["right"]:
        fails.append(f"right at the end {new['right']}, text {base['right']}")
    if new["wrong"] > base["wrong"]:
        fails.append(f"applied but wrong {new['wrong']}, text {base['wrong']}")
    if not base["per_solved"] or not new["per_solved"]:
        fails.append("no task solved, or no tokens counted")
    elif new["per_solved"] > base["per_solved"] * COMPLETION_AT_MOST:
        fails.append(f"completion tokens per solved task {new['per_solved'] / base['per_solved']:.0%} of text's")
    if new["prompt"] + new["completion"] > base["prompt"] + base["completion"]:
        fails.append("total tokens up")
    return not fails, fails


def table(rows: list[dict]) -> str:
    out = ["| Way | Runs | Right on the first call | Right at the end | Applied but wrong | Refused edits | "
           "Completion tokens per solved task | Prompt tokens | Time |", "|---|---|---|---|---|---|---|---|---|"]

    def add(name: str, some: list[dict]) -> None:
        t = totals(some)
        per = "-" if t["per_solved"] is None else f"{t['per_solved']:,.0f}"
        out.append(f"| {name} | {t['runs']} | {t['first']} | {t['right']} | {t['wrong']} | {t['refused']} | {per} | "
                   f"{t['prompt']:,} | {t['seconds'] / 60:.1f} min |")
    ways = [w for w in FORMATS if any(r["way"] == w for r in rows)]
    for w in ways:
        add(w, [r for r in rows if r["way"] == w])
    for title, key in (("lines in the file", "size"), ("repeated blocks", "repeated"), ("changed after the read", "drift"),
                       ("places", "places"), ("language", "language")):
        for value in sorted({r[key] for r in rows}, key=str):
            for w in ways:
                add(f"{w}, {title}: {value}", [r for r in rows if r["way"] == w and r[key] == value])
    out.append("")
    for w in ways:
        if w != "text":
            holds, fails = verdict(rows, w)
            out.append(f"{w} against text: " + ("the rule holds." if holds else "the rule does not hold: "
                                                + "; ".join(fails) + "."))
    return "\n".join(out) + "\n"


# ---------------------------------------------------------------------------------------------------- the commands

def cmd_run(args) -> int:
    bin_ = os.environ.get("BIN")
    if not bin_ or not Path(bin_).exists():
        sys.exit("edit_bench: set BIN to a built code-arena")
    ways = [w for w in args.formats.split(",") if w]
    if unknown := set(ways) - set(FORMATS):
        sys.exit(f"edit_bench: no such format: {', '.join(sorted(unknown))}")
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    sha = hashlib.sha256(Path(bin_).read_bytes()).hexdigest()
    done = read_rows(out)
    if any((r["sha256"], r["seed"]) != (sha, args.seed) for r in done):
        sys.exit(f"edit_bench: {out} holds the runs of another binary or seed: give another --out")
    have = {(r["task"], r["way"], r["run"]) for r in done}
    tasks = make_tasks(args.per_language, args.seed)[: args.limit or None]
    lost = in_a_row = 0
    for n in range(1, args.runs + 1):
        for task in tasks:
            # One task in every way, one after another: what changes at the engine in between touches all of them.
            for way in ways:
                if (task.name, way, n) in have:
                    continue
                row = run_one(bin_, sha, task, way, n, out, args.timeout, args.seed)
                with open(out / "edits.jsonl", "a", encoding="utf-8") as f:
                    f.write(json.dumps(row) + "\n")
                said = row["infra"] or ("right" if row["right"] else "not right")
                print(f"{task.name} {way} r{n}: {said}, {row['refused']} refused, {row['wall_s']} s", flush=True)
                lost += bool(row["infra"])
                in_a_row = in_a_row + 1 if row["infra"] else 0
                if in_a_row == 3:
                    print("edit_bench: three runs in a row had no engine: stopped. The same command goes on.")
                    return 3
    text = table(read_rows(out))
    (out / "edits.md").write_text(text, encoding="utf-8")
    print(text)
    return 3 if lost else 0


def cmd_summary(args) -> int:
    print(table(read_rows(Path(args.out))))
    return 0


# A stand-in for the program: it reads the file and edits it as EDIT_BENCH_FAKE says, through the hooks of its
# settings, and says so in stream lines and in the usage log.
FAKE = r'''#!{python}
import json, os, subprocess, sys
from pathlib import Path
sys.path.insert(0, {here!r})
import edit_bench as B
prompt, repo = sys.argv[2], Path(sys.argv[sys.argv.index("-C") + 1])
name, seed = os.environ["EDIT_BENCH_TASK"].split("/")
language, i = name.split("-")[:2]
task = B.make_task(language, int(i), int(seed))
file, mode = repo / task.path, os.environ["EDIT_BENCH_FAKE"]
settings = json.loads((Path(os.environ["CODE_ARENA_HOME"]) / "config" / "settings.json").read_text())
by_line = settings["tools.editFormat"] == "lines"
assert "tools.editFormatByModel" not in settings and "tools" not in settings
assert (B.FORMATS[1] in mode) == ("only …" in prompt)

def say(**v):
    print(json.dumps(v), flush=True)

def tool(name, text=None, error=False):
    if text is not None:
        file.write_text(text)
    hook = settings["hooks"]["PostToolUse"][0]["hooks"][0]
    said = {{"tool_name": name, "tool_input": {{}}, "tool_response": {{"output": "", "is_error": error}}}}
    subprocess.run([hook["command"], *hook["args"]], input=json.dumps(said), text=True, check=True)
    more = {{"old_chars": 5 if by_line else 50, "new_chars": 5}} if name == "edit_file" else {{}}
    say(type="tool_end", id="c", name=name, subject=task.path, is_error=error, output="", ms=1, **more)

say(type="start", format=1, session="s", model="stand-in", edition="standalone")
if "outage" in mode:
    say(type="result", result="the gateway could not be reached", is_error=True, usage={{}})
    sys.exit(1)
tool("read_file")
if "refused" in mode:
    tool("edit_file", error=True)
if "wrong" in mode:
    tool("edit_file", task.goal().replace("base", "bass", 1))
if "steps" in mode:
    for n in range(1, len(task.changes)):
        tool("edit_file", task.text(task.changes[:n], task.drift))
if "never" not in mode:
    tool("edit_file", task.goal())
completion = 80 if by_line else 100
with open(os.environ["CODE_ARENA_USAGE_LOG"], "a") as f:
    f.write(json.dumps({{"purpose": "main", "prompt": 1000, "cached": 0, "completion": completion}}) + "\n")
say(type="step_end")
say(type="result", result="done", is_error=False, usage={{"input_tokens": 1000, "output_tokens": completion}})
'''


def cmd_selfcheck(_args) -> int:
    bad = 0

    def check(what: str, got, want) -> None:
        nonlocal bad
        if got != want:
            bad += 1
            print(f"edit_bench: {what}: {got!r}, not {want!r}")

    tasks = make_tasks(60, 1)
    check("the tasks", (len(tasks), len({t.name for t in tasks})), (180, 180))
    check("made again they are the same", make_tasks(60, 1) == tasks and make_tasks(60, 2) != tasks, True)
    for language in LANGUAGES:
        some = [t for t in tasks if t.language == language]
        check(f"{language}: half in repeated blocks", sum(t.repeated for t in some), 30)
        check(f"{language}: sizes", [sum(t.size == s for t in some) for s in SIZES], [20, 20, 20])
        check(f"{language}: places", [sum(len(t.changes) == n for t in some) for n in (1, 2, 3, 4)], [36, 12, 6, 6])
        check(f"{language}: changed after the read", sum(t.drift for t in some), 12)
    for t in tasks:
        check(f"{t.name}: its length", t.size <= len(t.lines) <= t.size + 16, True)
        check(f"{t.name}: each set of changes makes another file", len(t.on_the_way()), 2 ** len(t.changes))
        # The inverse: the changes taken back in the goal give the file as it was made.
        lines, by = t.goal().splitlines(), len(t.prefix) if t.drift else 0
        for c in t.changes:
            lines[c.first + by:c.first + by + len(c.new)] = t.lines[c.first:c.last]
        check(f"{t.name}: its changes can be taken back", lines[len(t.prefix) if t.drift else 0:], list(t.lines))
        # Every change says which function it is in, and that function is there once.
        for c in t.changes:
            name = c.words.split("`")[1]
            check(f"{t.name}: {name} is there once", sum(f" {name}(" in line for line in t.lines), 1)
        if t.language == "python":
            compile(t.goal(), t.name, "exec")
    check("every kind of change is asked for", len({c.words.split(",")[-1][:9] for t in tasks for c in t.changes}) >= 5, True)

    root, saved = Path(tempfile.mkdtemp(prefix="edit-bench-selfcheck-")), dict(os.environ)
    try:
        # A stand-in for the person too: nothing of theirs is read.
        (root / "person" / "config").mkdir(parents=True)
        (root / "person" / "config" / "settings.json").write_text(
            '{"tools.editFormat": "lines", "tools": {"editFormatByModel": {"stand": "text"}}, "hooks": {"Stop": []}}')
        fake = root / "fake-arena"
        # Its settings hold no empty `tools`: the bench takes one key out of it, so the stand-in is told of the rest.
        fake.write_text(FAKE.format(python=sys.executable, here=str(Path(__file__).resolve().parent))
                        .replace('and "tools" not in settings', 'and not settings.get("tools")'), encoding="utf-8")
        fake.chmod(0o755)
        os.environ.update(CODE_ARENA_HOME=str(root / "person"), BIN=str(fake))

        def bench(mode: str, ways: str, limit: int = 1, out: str | None = None, per: int = 60) -> tuple[int, list[dict]]:
            os.environ["EDIT_BENCH_FAKE"] = mode
            into = root / (out or mode)
            args = argparse.Namespace(out=str(into), formats=ways, runs=1, per_language=per, seed=1, limit=limit,
                                      timeout=60)
            with contextlib.redirect_stdout(io.StringIO()):
                code = cmd_run(args)
            return code, read_rows(into)

        def short(r: dict) -> tuple:
            return r["first"], r["right"], r["wrong"], r["refused"]

        code, rows = bench("right", "text,lines", 60)
        check("right at once", (code, len(rows), {short(r) for r in rows}), (0, 120, {(True, True, 0, 0)}))
        check("some of them changed after the read", any(r["drift"] for r in rows), True)
        check("lines against text", verdict(rows, "lines"), (True, []))
        check("characters named", {r["way"]: r["old_chars"] for r in rows}, {"text": 50, "lines": 5})
        worse = [{**r, "right": False} if r["way"] == "lines" and r["task"] == rows[0]["task"] else r for r in rows]
        check("one fewer right", verdict(worse, "lines")[0], False)
        worse = [{**r, "wrong": 1} if r["way"] == "lines" else r for r in rows]
        check("more applied but wrong", verdict(worse, "lines")[0], False)
        worse = [{**r, "completion": 90} if r["way"] == "lines" else r for r in rows]
        check("10% fewer completion tokens are too few", verdict(worse, "lines")[0], False)
        worse = [{**r, "prompt": 1100} if r["way"] == "lines" else r for r in rows]
        check("more tokens in all", verdict(worse, "lines"), (False, ["total tokens up"]))
        check("runs that text did not make", verdict(rows[1:], "lines")[0] or verdict(rows[:1], "lines")[0], False)
        code, rows = bench("right", "text,lines", 60)
        check("the same command makes none again", (code, len(rows)), (0, 120))
        _, rows = bench("elision right", "elision")
        check("elision says so in the task", [short(r) for r in rows], [(True, True, 0, 0)])
        _, rows = bench("refused right", "text")
        check("refused, then right", [short(r) for r in rows], [(False, True, 0, 1)])
        _, rows = bench("wrong then right", "text")
        check("put right afterwards, a wrong edit counts", [short(r) for r in rows], [(False, True, 1, 0)])
        _, rows = bench("wrong never", "text")
        check("wrong to the end", [short(r) for r in rows], [(False, False, 1, 0)])
        check("nothing solved, no figure", "| - |" in table(rows), True)
        _, rows = bench("steps", "text", 180)
        many = [r for r in rows if r["places"] > 1]
        check("one place at a time is not wrong", {short(r) for r in many}, {(False, True, 0, 0)})
        code, rows = bench("outage", "text", 5)
        check("an outage stops it, and is no run", (code, rows), (3, []))
        code, rows = bench("right", "text", 5, out="outage")
        check("and the runs are made later", (code, len(rows)), (0, 5))
    finally:
        os.environ.clear()
        os.environ.update(saved)
        shutil.rmtree(root, ignore_errors=True)
    print("edit_bench: the selfcheck passed" if not bad else f"edit_bench: {bad} checks failed")
    return 1 if bad else 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("command", choices=["run", "summary", "selfcheck"])
    ap.add_argument("--out", default="edit-bench-out")
    ap.add_argument("--formats", default=",".join(FORMATS))
    ap.add_argument("--runs", type=int, default=3)
    ap.add_argument("--per-language", type=int, default=60)
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--limit", type=int, default=0, help="only the first N tasks (0: all)")
    ap.add_argument("--timeout", type=int, default=600, help="seconds a run may take")
    args = ap.parse_args()
    return {"run": cmd_run, "summary": cmd_summary, "selfcheck": cmd_selfcheck}[args.command](args)


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
"""Makes the coding tasks of eval/suite from the small programs in eval/sources. Python 3 standard library only.

  python3 eval/make_tasks.py                  writes eval/suite anew (the same seed always gives the same tasks)
  python3 eval/make_tasks.py --out D --seed N another set, for a run that nobody could have seen before
  python3 eval/make_tasks.py --prove          runs every task's check before and after its known fix, where the
                                              language's tools are on this machine, and says which it could not prove
  python3 eval/make_tasks.py --survey         runs every fault it could put in, and writes those no test notices to
                                              sources/unnoticed.json, so that no task is made of them

Three kinds of task:
  fault   one mechanical fault (a comparison, an operator, a number) in one file; its tests fail
  rename  a function used in several files gets a new name; another part has the same name and keeps it
  second  a change in one place of a program; the short way to it breaks a test that passed before
"""
import argparse
import json
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
SOURCES = os.path.join(HERE, "sources")
SEED = 29
FAULTS_PER_SOURCE = 3

CARGO = '[package]\nname = "sample"\nversion = "0.1.0"\nedition = "2024"\n\n[workspace]\n'
GO_MOD = "module sample\n\ngo 1.22\n"

# How each language's tests are run, what must be on the machine for it, and what a comment begins with.
LANGS = {
    "rust": {"check": "cargo test --offline", "needs": ["cargo"], "ends": ".rs", "comment": "//"},
    "python": {"check": "python3 -B -m unittest -v", "needs": ["python3"], "ends": ".py", "comment": "#"},
    "typescript": {
        "check": "node --test --test-reporter=tap *.test.ts",
        "needs": ["node"],
        "ends": ".ts",
        "comment": "//",
    },
    "go": {"check": "go test -v ./...", "needs": ["go"], "ends": ".go", "comment": "//"},
}

# One thing for another, wherever it stands in the code between spaces (or, for a name, as a whole word).
SWAPS = [
    (r"(?<= )<=(?= )", "<"), (r"(?<= )<(?= )", "<="), (r"(?<= )>=(?= )", ">"), (r"(?<= )>(?= )", ">="),
    (r"(?<= )==(?= )", "!="), (r"(?<= )!=(?= )", "=="), (r"(?<= )===(?= )", "!=="),
    (r"(?<= )\+(?= )", "-"), (r"(?<= )-(?= )", "+"), (r"(?<= )\+=(?= )", "-="),
    (r"(?<= )&&(?= )", "||"), (r"(?<= )\|\|(?= )", "&&"), (r"(?<= )and(?= )", "or"), (r"(?<= )or(?= )", "and"),
    (r"\bmin\b", "max"), (r"\bmax\b", "min"), (r"\btrue\b", "false"), (r"\bfalse\b", "true"),
    (r"\bTrue\b", "False"), (r"\bFalse\b", "True"), (r"\b1\b", "2"), (r"\b0\b", "1"),
]


def read(path):
    with open(path, encoding="utf-8", newline="") as f:
        return f.read()


def sources():
    """The (language, name) of every program that takes a fault."""
    out = []
    for lang, l in LANGS.items():
        for f in sorted(os.listdir(os.path.join(SOURCES, lang))):
            name = f.removesuffix(l["ends"])
            if f.endswith(l["ends"]) and not name.startswith("test_") and not name.endswith(("_test", ".test")):
                out.append((lang, name))
    return out


def program(lang, name):
    """A program's files by path, and the paths of the one that takes the fault and of its tests."""
    root, ends = os.path.join(SOURCES, lang), LANGS[lang]["ends"]
    code, test = {
        "rust": (f"src/{name}.rs", f"tests/{name}.rs"),
        "python": (f"{name}.py", f"test_{name}.py"),
        "typescript": (f"{name}.ts", f"{name}.test.ts"),
        "go": (f"{name}.go", f"{name}_test.go"),
    }[lang]
    of_test = {"rust": f"{name}_test.rs"}.get(lang, test)
    files = {code: read(os.path.join(root, name + ends)), test: read(os.path.join(root, of_test))}
    if lang == "rust":
        files["src/lib.rs"] = f"pub mod {name};\n"
    return dressed(lang, files), code, test


def dressed(lang, files):
    """With what the language's tools ask for."""
    more = {"rust": {"Cargo.toml": CARGO}, "go": {"go.mod": GO_MOD}, "typescript": {"package.json": '{"type": "module"}\n'}}
    return {**files, **more.get(lang, {})}


def code_lines(lang, text):
    """The lines that are code, with their number from 0: no comment, no docstring, no import or package line."""
    within, mark = False, LANGS[lang]["comment"]
    for n, line in enumerate(text.split("\n")):
        bare = line.strip()
        if lang == "python" and bare.count('"""') == 1:
            within = not within
            continue
        if within or not bare or bare.startswith((mark, "/*", '"""', "import", "from ", "use ", "package ", "#[")):
            continue
        yield n, line


def faults(lang, name):
    """Every single fault that can be put into a program: (its id, the line from 1, the faulty text)."""
    files, code, _ = program(lang, name)
    lines = files[code].split("\n")
    out = []
    for n, line in code_lines(lang, files[code]):
        # What follows a comment's mark in a line, and what is quoted, is no code.
        end = line.find(" " + LANGS[lang]["comment"] + " ")
        quoted = [m.span() for m in re.finditer(r'"[^"]*"|`[^`]*`', line)]
        for old, new in SWAPS:
            for m in re.finditer(old, line):
                if (end != -1 and m.start() > end) or any(a <= m.start() < b for a, b in quoted):
                    continue
                changed = lines.copy()
                changed[n] = line[: m.start()] + new + line[m.end():]
                out.append((f"{lang}/{name}:{n + 1}:{m.start()}:{m.group()}>{new}", n + 1, "\n".join(changed)))
    return out


def unnoticed():
    path = os.path.join(SOURCES, "unnoticed.json")
    return set(json.loads(read(path))) if os.path.isfile(path) else set()


def fault_tasks(rng, per):
    skip = unnoticed()
    for lang, name in sources():
        files, code, test = program(lang, name)
        fit = [f for f in faults(lang, name) if f[0] not in skip]
        chosen, lines = [], set()
        for f in rng.sample(fit, len(fit)):
            if len(chosen) < per and f[1] not in lines:  # no two at one line: they would be one task twice
                chosen.append(f)
                lines.add(f[1])
        for i, (what, _, text) in enumerate(sorted(chosen, key=lambda f: (f[1], f[0])), 1):
            yield {
                "id": f"fault-{lang}-{name}-{i}",
                "kind": "fault",
                "lang": lang,
                "instruction": f"The tests in {test} fail: there is one fault in {code}. Find it and fix it. "
                "Do not change the tests.",
                "check": LANGS[lang]["check"],
                "keep": [test],
                "note": what,
                "files": {**files, code: text},
                "solution": {code: files[code]},
            }


# The old name, the new ones to choose from, and the files that have a thing of their own by the old name.
RENAMES = {
    "rust": (("sum_cents", ["price_in_cents", "cents_due"]), ("add_line", ["push_line", "take_line"]), ["src/shelf.rs", "tests/shelf.rs"]),
    "python": (("find_words", ["notes_with", "names_with"]), ("put_note", ["save_note", "keep_note"]), ["index.py", "test_index.py"]),
    "typescript": (("minutesAgo", ["wholeMinutesSince", "ageInMinutes"]), ("readNow", ["currentTime", "millisNow"]), ["meter.ts", "meter.test.ts"]),
    "go": (("SplitPath", ["PathParts", "PartsOf"]), ("MatchRoute", ["Fits", "PatternFits"]), ["mount.go", "mount_test.go"]),
}


def folder(root):
    out = {}
    for at, _, names in os.walk(root):
        for n in names:
            path = os.path.join(at, n)
            out[os.path.relpath(path, root).replace(os.sep, "/")] = read(path)
    return dict(sorted(out.items()))


def is_test(path):
    name = path.rsplit("/", 1)[-1]
    return path.startswith("tests/") or name.startswith("test_") or "_test." in name or ".test." in name


def rename_tasks(rng):
    for lang, (*pairs, own) in RENAMES.items():
        files = dressed(lang, folder(os.path.join(SOURCES, "rename", lang)))
        for i, (old, names) in enumerate(pairs, 1):
            new = rng.choice(names)
            done = {p: t if p in own else re.sub(rf"\b{old}\b", new, t) for p, t in files.items()}
            tests = [p for p in files if is_test(p)]
            others = " ".join(p for p in files if p not in own and not is_test(p) and p.endswith(LANGS[lang]["ends"]))
            yield {
                "id": f"rename-{lang}-{i}",
                "kind": "rename",
                "lang": lang,
                "instruction": f"Rename {old} to {new} wherever it is used in this folder, comments included. "
                f"{own[0]} has something of its own by the name {old}: that one keeps its name. The tests already "
                "use the new name: do not change them.",
                "check": f"{LANGS[lang]['check']} && ! grep -nw {old} {others}",
                "keep": tests,
                "note": f"{old}>{new}",
                "files": {p: done[p] if p in tests else t for p, t in files.items()},
                "solution": {p: t for p, t in done.items() if t != files[p] and p not in tests},
            }


def second_tasks():
    for lang in LANGS:
        root = os.path.join(SOURCES, "second", lang)
        about = json.loads(read(os.path.join(root, "task.json")))
        files = dressed(lang, folder(os.path.join(root, "files")))
        yield {
            "id": f"second-{lang}",
            "kind": "second",
            "lang": lang,
            "instruction": about["instruction"],
            "check": LANGS[lang]["check"],
            "keep": [p for p in files if is_test(p)],
            "note": about["note"],
            "files": files,
            "solution": folder(os.path.join(root, "solution")),
        }


def make(seed=SEED, per=FAULTS_PER_SOURCE):
    """All tasks of a seed, in their order."""
    rng = random.Random(seed)
    return [*fault_tasks(rng, per), *rename_tasks(rng), *second_tasks()]


def put(files, root):
    for path, text in files.items():
        at = os.path.join(root, *path.split("/"))
        os.makedirs(os.path.dirname(at), exist_ok=True)
        with open(at, "w", encoding="utf-8", newline="") as f:
            f.write(text)


def write(tasks, out):
    """The tasks as folders; what stood in `out` before goes, when it is a set of tasks."""
    if os.path.isdir(out) and os.listdir(out):
        for name in os.listdir(out):
            if not os.path.isfile(os.path.join(out, name, "task.json")):
                raise SystemExit(f"{out} holds something that is no task ({name}): nothing was written")
        shutil.rmtree(out)
    for t in tasks:
        root = os.path.join(out, t["id"])
        about = {k: t[k] for k in ("id", "kind", "lang", "instruction", "check", "keep", "note")}
        about.update(tests=True, timeout_s=600, max_turns=30)
        put({"task.json": json.dumps(about, indent=2) + "\n"}, root)
        put(t["files"], os.path.join(root, "files"))
        put(t["solution"], os.path.join(root, "solution"))


def shell(command, cwd):
    """The exit code and the output of a check, with a home of its own for what the tools keep."""
    env = {**os.environ, "GOFLAGS": "-mod=mod", "GOTOOLCHAIN": "local", "CARGO_TERM_COLOR": "never"}
    try:
        p = subprocess.run(["sh", "-c", command], cwd=cwd, env=env, capture_output=True, text=True, timeout=60)
    except subprocess.TimeoutExpired:
        return 124, "it did not end"
    return p.returncode, p.stdout + p.stderr


def missing(lang):
    """What of a language's tools is not on this machine."""
    lack = [n for n in LANGS[lang]["needs"] if not shutil.which(n)]
    if lang == "typescript" and not lack:
        # From 22.18 it reads TypeScript as it is, but not where it was built without that.
        with tempfile.TemporaryDirectory() as d:
            put({"package.json": '{"type": "module"}', "a.ts": "const n: number = 1;\nconsole.log(n);\n"}, d)
            if subprocess.run(["node", "a.ts"], cwd=d, capture_output=True).returncode != 0:
                lack = ["node that reads TypeScript"]
    return lack


def tried(files, check):
    root = tempfile.mkdtemp(prefix="eval-try-")
    try:
        put(files, root)
        return shell(check, root)
    finally:
        shutil.rmtree(root, ignore_errors=True)


def prove(tasks, say=print):
    """Runs each check before and after the known fix: (the ids proven, {id: what is wrong}, {id: what is missing})."""
    good, bad, unknown = [], {}, {}
    lacks = {lang: missing(lang) for lang in LANGS}
    for t in tasks:
        if lacks[t["lang"]]:
            unknown[t["id"]] = ", ".join(lacks[t["lang"]])
            continue
        before, _ = tried(t["files"], t["check"])
        after, said = tried({**t["files"], **t["solution"]}, t["check"])
        if before != 0 and after == 0:
            good.append(t["id"])
        else:
            bad[t["id"]] = "passes before any work" if before == 0 else "fails with its fix: " + said[-1500:]
            say(f"{t['id']}: {bad[t['id']]}")
    for lang, lack in lacks.items():
        if lack:
            say(f"{lang}: not proven, since this machine has no {', '.join(lack)}")
    return good, bad, unknown


def survey(langs, say=print):
    """Runs every fault, and keeps those that no test notices or that never end."""
    kept = {u for u in unnoticed() if u.split("/")[0] not in langs}
    for lang, name in sources():
        if lang not in langs:
            continue
        if missing(lang):
            raise SystemExit(f"{lang}: no {', '.join(missing(lang))}")
        files, code, _ = program(lang, name)
        code_, said = tried(files, LANGS[lang]["check"])
        if code_ != 0:
            raise SystemExit(f"{lang}/{name} fails with no fault in it:\n{said[-3000:]}")
        all_ = faults(lang, name)
        # One that never ends is no good task either.
        passed = [what for what, _, text in all_ if tried({**files, code: text}, LANGS[lang]["check"])[0] in (0, 124)]
        kept.update(passed)
        say(f"{lang}/{name}: {len(all_)} faults, {len(passed)} that no test notices")
    put({"unnoticed.json": json.dumps(sorted(kept), indent=1) + "\n"}, SOURCES)


def main(argv=None):
    ap = argparse.ArgumentParser(description="Makes the coding tasks of eval/suite (see eval/README.md).")
    ap.add_argument("--seed", type=int, default=SEED)
    ap.add_argument("--per-source", type=int, default=FAULTS_PER_SOURCE, help="faults for each program")
    ap.add_argument("--out", default=os.path.join(HERE, "suite"))
    ap.add_argument("--prove", action="store_true", help="run every check before and after the known fix; write nothing")
    ap.add_argument("--survey", action="store_true", help="run every fault and keep the list of those no test notices")
    ap.add_argument("--lang", action="append", choices=sorted(LANGS), help="with --prove or --survey: only this (again for more)")
    a = ap.parse_args(argv)
    langs = a.lang or list(LANGS)
    if a.survey:
        survey(langs)
        return 0
    tasks = make(a.seed, a.per_source)
    if a.prove:
        good, bad, unknown = prove([t for t in tasks if t["lang"] in langs])
        print(f"{len(good)} proven, {len(bad)} wrong, {len(unknown)} not proven for want of tools")
        return 1 if bad else 0
    write(tasks, a.out)
    print(f"{len(tasks)} tasks of seed {a.seed} in {a.out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())

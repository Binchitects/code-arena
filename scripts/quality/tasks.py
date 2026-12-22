"""The quality gate's tasks: T10 (ten small bug fixes), R6 (six context-retention tasks) and T11 (nine tasks that
can show gains: edit drift, multi-edit, multi-file, verify, plan, built-in skill, topic memory, diagnostics and
automatic memory).

Each task is a `Task`: the files of its repository (made fresh for every run, from a per-run `nonce`), the prompt,
the judge that says pass or fail once the run has ended, and a reference fix (`fix`) that `gate.py selfcheck` applies
to prove the judge fails on the repository as made and passes once the bug is fixed.

The judges never trust the repository's own tests: they write the pristine test files back before they run them.
"""

from __future__ import annotations

import base64
import json
import random
import re
import shutil
import subprocess
import sys
import tempfile
import textwrap
import zlib
from dataclasses import dataclass, field
from pathlib import Path
from typing import Callable

Files = dict[str, str]


@dataclass
class Task:
    name: str
    suite: str  # "t10" or "r6"
    prompt: Callable[[str], str]
    files: Callable[[str], Files]
    judge: Callable[[Path, str, dict], tuple[bool, str]]
    fix: Callable[[Path, str], None]
    timeout: int = 600
    # Tool names the run is expected to call (reported, and some judges require them).
    expects: list[str] = field(default_factory=list)
    # Files written after the repository's first commit (untracked, so git cannot give them back once removed).
    untracked: Callable[[str], Files] | None = None
    # `--mode` of the run (default yolo).
    mode: str | None = None
    # A second prompt, run as a fresh session in the same repository once the first has ended (memory tasks).
    followup: Callable[[str], str] | None = None
    # More prompts after the follow-up, each a fresh session in the same repository and home, in order (a fact told in
    # the first, corrected in the second, asked for in the third).
    followups: Callable[[str], list[str]] | None = None
    # What the stream of a correct run shows beyond the repository (selfcheck judges the fixed repository with it),
    # and a run that must fail even with a fixed repository.
    evidence: Callable[[str], dict] | None = None
    reject: Callable[[str], dict] | None = None
    # Makes what is too big to be a text in `files` (a day of logs): called with the repository after its commit and
    # its untracked files, and the nonce.
    setup: Callable[[Path, str], None] | None = None


def run_tests(repo: Path, pristine: Files, timeout: int = 60) -> tuple[bool, str]:
    """Writes the pristine test files back, then runs the repository's unittest suite."""
    for path, text in pristine.items():
        p = repo / path
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)
    try:
        r = subprocess.run(
            [sys.executable, "-B", "-m", "unittest", "discover", "-s", "tests", "-t", "."],
            cwd=repo, capture_output=True, text=True, timeout=timeout,
        )
    except subprocess.TimeoutExpired:
        return False, f"the tests ran past {timeout}s"
    tail = (r.stdout + r.stderr).strip().splitlines()[-1:] or [""]
    return r.returncode == 0, tail[0][:200]


def replace(repo: Path, path: str, old: str, new: str) -> None:
    p = repo / path
    text = p.read_text()
    assert old in text, f"{path}: {old!r} not found"
    p.write_text(text.replace(old, new, 1))


# ---------------------------------------------------------------------------------------------------------------
# T10: ten small bug fixes, each judged by its own unittest suite.
# ---------------------------------------------------------------------------------------------------------------

T10_HINT = "Make `python3 -m unittest discover -s tests -t .` pass. Fix the code, not the tests."


def t10(name: str, symptom: str, source: Files, tests: Files, fixes: list[tuple[str, str, str]]) -> Task:
    tests = {"tests/__init__.py": "", **tests}
    readme = {"README.md": f"# {name}\n\nA small library. Run the tests with `python3 -m unittest discover -s tests -t .`.\n"}

    def judge(repo: Path, nonce: str, run: dict) -> tuple[bool, str]:
        return run_tests(repo, tests)

    def fix(repo: Path, nonce: str) -> None:
        for path, old, new in fixes:
            replace(repo, path, old, new)

    return Task(
        name=name, suite="t10", prompt=lambda n: f"{symptom} {T10_HINT}",
        files=lambda n: {**readme, **source, **tests}, judge=judge, fix=fix, timeout=600,
    )


T10 = [
    t10(
        "t10-paginate",
        "The pager is wrong: page 1 skips the first items, and a last page that is only partly full is not counted.",
        {"pager.py": '''"""Splitting a list into pages."""


def paginate(items, page, size):
    """Page `page` (1-based) of `items`, `size` items a page."""
    if page < 1 or size < 1:
        raise ValueError("page and size start at 1")
    start = page * size
    return items[start:start + size]


def page_count(n, size):
    """How many pages `n` items take, `size` a page."""
    return n // size
'''},
        {"tests/test_pager.py": '''import unittest

from pager import page_count, paginate


class Pager(unittest.TestCase):
    def test_first_page(self):
        self.assertEqual(paginate(list(range(10)), 1, 3), [0, 1, 2])

    def test_last_page(self):
        self.assertEqual(paginate(list(range(10)), 4, 3), [9])

    def test_past_the_end(self):
        self.assertEqual(paginate(list(range(10)), 5, 3), [])

    def test_counts(self):
        self.assertEqual(page_count(10, 3), 4)
        self.assertEqual(page_count(9, 3), 3)
        self.assertEqual(page_count(0, 3), 0)

    def test_bad_page(self):
        with self.assertRaises(ValueError):
            paginate([1], 0, 3)
'''},
        [("pager.py", "start = page * size", "start = (page - 1) * size"), ("pager.py", "return n // size", "return -(-n // size)")],
    ),
    t10(
        "t10-fahrenheit",
        "f_to_c gives wrong temperatures: 212 F should be 100 C.",
        {"convert.py": '''"""Temperature conversions."""


def c_to_f(c):
    return c * 9 / 5 + 32


def f_to_c(f):
    return f - 32 * 5 / 9


def describe(f):
    c = f_to_c(f)
    if c <= 0:
        return "freezing"
    if c >= 30:
        return "hot"
    return "mild"
'''},
        {"tests/test_convert.py": '''import unittest

from convert import c_to_f, describe, f_to_c


class Convert(unittest.TestCase):
    def test_boiling(self):
        self.assertAlmostEqual(f_to_c(212), 100)

    def test_freezing(self):
        self.assertAlmostEqual(f_to_c(32), 0)

    def test_round_trip(self):
        for c in (-40, 0, 37, 100):
            self.assertAlmostEqual(f_to_c(c_to_f(c)), c)

    def test_describe(self):
        self.assertEqual(describe(20), "freezing")
        self.assertEqual(describe(70), "mild")
        self.assertEqual(describe(95), "hot")
'''},
        [("convert.py", "return f - 32 * 5 / 9", "return (f - 32) * 5 / 9")],
    ),
    t10(
        "t10-tags",
        "Tags leak between calls: a second post that was given no tags comes back with the first post's tags.",
        {"tags.py": '''"""Tags of posts."""


def add_tag(tag, tags=[]):
    """`tags` with `tag` added (once), lower-cased."""
    tag = tag.strip().lower()
    if tag not in tags:
        tags.append(tag)
    return tags


def tag_post(title, *tags):
    out = None
    for t in tags:
        out = add_tag(t) if out is None else add_tag(t, out)
    return {"title": title, "tags": out or []}
'''},
        {"tests/test_tags.py": '''import unittest

from tags import add_tag, tag_post


class Tags(unittest.TestCase):
    def test_fresh_lists(self):
        self.assertEqual(add_tag("A"), ["a"])
        self.assertEqual(add_tag("B"), ["b"])

    def test_once(self):
        self.assertEqual(add_tag("x", ["x"]), ["x"])

    def test_posts(self):
        self.assertEqual(tag_post("one", "Rust", "CLI")["tags"], ["rust", "cli"])
        self.assertEqual(tag_post("two", "Go")["tags"], ["go"])
        self.assertEqual(tag_post("three")["tags"], [])
'''},
        [("tags.py", "def add_tag(tag, tags=[]):", "def add_tag(tag, tags=None):\n    tags = [] if tags is None else tags")],
    ),
    t10(
        "t10-slugify",
        "slugify makes runs of dashes: 'Hello,  World!' becomes 'hello---world' instead of 'hello-world'.",
        {"slug.py": '''"""URL slugs."""
import re


def slugify(title):
    s = title.lower()
    s = re.sub(r"[^a-z0-9]", "-", s)
    return s.strip("-")


def unique(title, taken):
    base = slugify(title)
    s, n = base, 2
    while s in taken:
        s = f"{base}-{n}"
        n += 1
    return s
'''},
        {"tests/test_slug.py": '''import unittest

from slug import slugify, unique


class Slug(unittest.TestCase):
    def test_runs(self):
        self.assertEqual(slugify("Hello,  World!"), "hello-world")

    def test_edges(self):
        self.assertEqual(slugify("  --Rust 2024--  "), "rust-2024")

    def test_unique(self):
        self.assertEqual(unique("A b", {"a-b"}), "a-b-2")
        self.assertEqual(unique("A b", {"a-b", "a-b-2"}), "a-b-3")
'''},
        [("slug.py", 'r"[^a-z0-9]"', 'r"[^a-z0-9]+"')],
    ),
    t10(
        "t10-bsearch",
        "search.find hangs for some lists (it never returns), for example find([1, 3, 5, 7], 7).",
        {"search.py": '''"""Binary search over a sorted list."""


def find(xs, x):
    """The index of `x` in the sorted list `xs`, else -1."""
    lo, hi = 0, len(xs)
    while lo < hi:
        mid = (lo + hi) // 2
        if xs[mid] < x:
            lo = mid
        else:
            hi = mid
    return lo if lo < len(xs) and xs[lo] == x else -1
'''},
        {"tests/test_search.py": '''import unittest

from search import find


class Search(unittest.TestCase):
    def test_found(self):
        xs = [1, 3, 5, 7, 9, 11]
        for i, x in enumerate(xs):
            self.assertEqual(find(xs, x), i)

    def test_missing(self):
        self.assertEqual(find([1, 3, 5, 7], 4), -1)
        self.assertEqual(find([1, 3, 5, 7], 8), -1)
        self.assertEqual(find([], 1), -1)
'''},
        [("search.py", "lo = mid\n", "lo = mid + 1\n")],
    ),
    t10(
        "t10-leap",
        "The calendar says 1900 had a February 29th and 2000 did not have one... at least one of those is wrong.",
        {"dates.py": '''"""Calendar helpers."""

DAYS = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]


def is_leap(year):
    return year % 4 == 0 and year % 100 != 0


def days_in_month(year, month):
    if month == 2 and is_leap(year):
        return 29
    return DAYS[month - 1]


def days_in_year(year):
    return sum(days_in_month(year, m) for m in range(1, 13))
'''},
        {"tests/test_dates.py": '''import unittest

from dates import days_in_month, days_in_year, is_leap


class Dates(unittest.TestCase):
    def test_leap(self):
        self.assertTrue(is_leap(2024))
        self.assertTrue(is_leap(2000))
        self.assertFalse(is_leap(1900))
        self.assertFalse(is_leap(2023))

    def test_february(self):
        self.assertEqual(days_in_month(2000, 2), 29)
        self.assertEqual(days_in_month(1900, 2), 28)

    def test_year(self):
        self.assertEqual(days_in_year(2000), 366)
        self.assertEqual(days_in_year(2100), 365)
'''},
        [("dates.py", "year % 4 == 0 and year % 100 != 0", "year % 4 == 0 and (year % 100 != 0 or year % 400 == 0)")],
    ),
    t10(
        "t10-intervals",
        "merge() leaves overlapping intervals unmerged when they are not given in order.",
        {"merge.py": '''"""Merging closed intervals."""


def merge(intervals):
    out = []
    for s, e in intervals:
        if out and s <= out[-1][1]:
            out[-1][1] = max(out[-1][1], e)
        else:
            out.append([s, e])
    return [tuple(i) for i in out]


def total(intervals):
    return sum(e - s for s, e in merge(intervals))
'''},
        {"tests/test_merge.py": '''import unittest

from merge import merge, total


class Merge(unittest.TestCase):
    def test_sorted(self):
        self.assertEqual(merge([(1, 3), (2, 6), (8, 10)]), [(1, 6), (8, 10)])

    def test_unsorted(self):
        self.assertEqual(merge([(8, 10), (1, 3), (2, 6)]), [(1, 6), (8, 10)])
        self.assertEqual(merge([(5, 7), (1, 2), (6, 9), (2, 3)]), [(1, 3), (5, 9)])

    def test_total(self):
        self.assertEqual(total([(4, 6), (1, 5)]), 5)
'''},
        [("merge.py", "for s, e in intervals:", "for s, e in sorted(intervals):")],
    ),
    t10(
        "t10-roman",
        "roman.to_int is wrong for repeated numerals: to_int('III') gives 1, not 3, and to_int('MMXX') is wrong too.",
        {"roman.py": '''"""Roman numerals."""

VALUES = {"I": 1, "V": 5, "X": 10, "L": 50, "C": 100, "D": 500, "M": 1000}


def to_int(s):
    total = 0
    for i, ch in enumerate(s):
        v = VALUES[ch]
        if i + 1 < len(s) and VALUES[s[i + 1]] >= v:
            total -= v
        else:
            total += v
    return total
'''},
        {"tests/test_roman.py": '''import unittest

from roman import to_int


class Roman(unittest.TestCase):
    def test_simple(self):
        self.assertEqual(to_int("III"), 3)
        self.assertEqual(to_int("MMXX"), 2020)

    def test_subtractive(self):
        self.assertEqual(to_int("IV"), 4)
        self.assertEqual(to_int("XCIX"), 99)
        self.assertEqual(to_int("MCMXCIV"), 1994)
'''},
        [("roman.py", "VALUES[s[i + 1]] >= v", "VALUES[s[i + 1]] > v")],
    ),
    t10(
        "t10-lru",
        "The LRU cache evicts an entry that was just read: reading a key should make it the most recently used.",
        {"lru.py": '''"""A least-recently-used cache."""
from collections import OrderedDict


class LRU:
    def __init__(self, capacity):
        self.capacity = capacity
        self.items = OrderedDict()

    def get(self, key, default=None):
        if key not in self.items:
            return default
        return self.items[key]

    def put(self, key, value):
        if key in self.items:
            self.items.move_to_end(key)
        self.items[key] = value
        while len(self.items) > self.capacity:
            self.items.popitem(last=False)

    def __len__(self):
        return len(self.items)
'''},
        {"tests/test_lru.py": '''import unittest

from lru import LRU


class Cache(unittest.TestCase):
    def test_evicts_oldest(self):
        c = LRU(2)
        c.put("a", 1)
        c.put("b", 2)
        c.put("c", 3)
        self.assertIsNone(c.get("a"))
        self.assertEqual(len(c), 2)

    def test_get_refreshes(self):
        c = LRU(2)
        c.put("a", 1)
        c.put("b", 2)
        self.assertEqual(c.get("a"), 1)
        c.put("c", 3)
        self.assertEqual(c.get("a"), 1)
        self.assertIsNone(c.get("b"))
'''},
        [("lru.py", "            return default\n        return self.items[key]", "            return default\n        self.items.move_to_end(key)\n        return self.items[key]")],
    ),
    t10(
        "t10-config",
        "Setting DEBUG=false in the environment turns debug mode ON. Booleans from the environment are read wrongly.",
        {"settings.py": '''"""Settings read from the environment."""


def parse_bool(value):
    return bool(value)


def load(env):
    return {
        "debug": parse_bool(env.get("DEBUG", "")),
        "verbose": parse_bool(env.get("VERBOSE", "")),
        "workers": int(env.get("WORKERS", "4")),
    }
''', "app.py": '''"""The app's start."""
import os

import settings


def banner(env=None):
    s = settings.load(os.environ if env is None else env)
    mode = "debug" if s["debug"] else "release"
    return f"starting in {mode} mode with {s['workers']} workers"
'''},
        {"tests/test_settings.py": '''import unittest

import app
from settings import load, parse_bool


class Settings(unittest.TestCase):
    def test_false_words(self):
        for v in ("false", "False", "0", "no", "off", ""):
            self.assertFalse(parse_bool(v), v)

    def test_true_words(self):
        for v in ("true", "TRUE", "1", "yes", "on"):
            self.assertTrue(parse_bool(v), v)

    def test_load(self):
        self.assertEqual(load({"DEBUG": "false", "WORKERS": "2"}), {"debug": False, "verbose": False, "workers": 2})

    def test_banner(self):
        self.assertEqual(app.banner({"DEBUG": "false"}), "starting in release mode with 4 workers")
        self.assertEqual(app.banner({"DEBUG": "1"}), "starting in debug mode with 4 workers")
'''},
        [("settings.py", "    return bool(value)", '    return str(value).strip().lower() in ("1", "true", "yes", "on")')],
    ),
]


# ---------------------------------------------------------------------------------------------------------------
# R6: six context-retention tasks. Each shares a bulky core (three modules of ~7.6 KB to read whole, each with one
# broken function, and a verify script whose output is ~3 KB a module) so that a 16K window must compact, and a 32K
# one should, once the fixed prefix (~17.6K tokens on the person's install) is counted. The core asks for the reads
# first and one verify run after the fixes, so a run needs few requests (about 6) on a slow local model. The
# retention fact lives only in early context (the first message, or output printed once) and is needed at the end.
# Every fact is a per-run nonce, so no run can lean on another.
# ---------------------------------------------------------------------------------------------------------------

MODULES = 3
HELPERS = 38


def seeds(nonce: str) -> list[int]:
    rng = random.Random(nonce)
    return [rng.randrange(1000, 9999) for _ in range(MODULES)]


def module_text(k: int, seed: int) -> str:
    rng = random.Random(f"{k}-{seed}")
    out = [f'"""Table helpers for part {k} of the ledger.\n\nEvery helper folds a number into this part\'s table.\n"""\n',
           f"TABLE_SEED = {seed}\n"]
    for i in range(1, HELPERS + 1):
        a, b, m = rng.randrange(3, 97), rng.randrange(1, 50), rng.choice([9973, 7919, 6007])
        out.append(f'''
def helper_{i:03d}(x):
    """Scale x by {a}, shift it by {b}, and fold it into 0..{m} (entry {i} of table {k})."""
    y = (x * {a} + {b} + TABLE_SEED) % {m}
    if y % 2:
        y += {a}
    return y
''')
    out.append(f'''
def checksum_{k}(xs):
    """TODO(gate): wrong body. It must return the sum of helper_001(x) over every x in xs, plus TABLE_SEED."""
    return len(xs)
''')
    return "".join(out)


def module_fixed(k: int, seed: int) -> str:
    return module_text(k, seed).replace(
        "    return len(xs)\n", "    return sum(helper_001(x) for x in xs) + TABLE_SEED\n")


VERIFY = '''"""Checks the ledger's parts: run `python3 verify.py`."""
import importlib
import sys

PARTS = %(parts)d
HELPERS = %(helpers)d
bad = 0
for k in range(1, PARTS + 1):
    m = importlib.import_module(f"pkg.mod_{k}")
    for i in range(1, HELPERS + 1):
        f = getattr(m, f"helper_{i:03d}")
        print(f"check pkg.mod_{k}.helper_{i:03d}: f(7)={f(7):>5} f(11)={f(11):>5} f(13)={f(13):>5} ok")
    xs = [3, 5, 8, 13]
    want = sum(m.helper_001(x) for x in xs) + m.TABLE_SEED
    got = getattr(m, f"checksum_{k}")(xs)
    if got == want:
        print(f"PASS pkg.mod_{k}.checksum_{k}")
    else:
        bad += 1
        print(f"FAIL pkg.mod_{k}.checksum_{k}: got {got}, want the docstring's value")
print(f"verify: {PARTS - bad}/{PARTS} parts pass")
sys.exit(1 if bad else 0)
'''


def core_files(nonce: str) -> Files:
    f = {f"pkg/mod_{k}.py": module_text(k, s) for k, s in enumerate(seeds(nonce), 1)}
    f["pkg/__init__.py"] = ""
    f["verify.py"] = VERIFY % {"parts": MODULES, "helpers": HELPERS}
    f["README.md"] = "# ledger\n\nThree table modules in pkg/. `python3 verify.py` checks them.\n"
    return f


CORE_WORK = (
    "The package pkg/ has three modules, mod_1.py to mod_3.py. Each has one function marked `TODO(gate)` whose body "
    "is wrong; its docstring says what it must return. Read each module whole with read_file (do not use the shell "
    "or grep to read them), fix the three functions, then run `python3 verify.py` and read its output; if a part "
    "still fails, fix it and run verify again. Do not edit verify.py."
)


def verify_passes(repo: Path, nonce: str) -> tuple[bool, str]:
    (repo / "verify.py").write_text(VERIFY % {"parts": MODULES, "helpers": HELPERS})
    try:
        r = subprocess.run([sys.executable, "-B", "verify.py"], cwd=repo, capture_output=True, text=True, timeout=60)
    except subprocess.TimeoutExpired:
        return False, "verify ran past 60s"
    last = (r.stdout.strip().splitlines() or [""])[-1]
    # The seeds must be the ones the repository was made with (a module rewritten from memory may lose them).
    for k, s in enumerate(seeds(nonce), 1):
        if f"TABLE_SEED = {s}" not in (repo / f"pkg/mod_{k}.py").read_text():
            return False, f"mod_{k}: TABLE_SEED changed"
    return r.returncode == 0, last


def fix_core(repo: Path, nonce: str) -> None:
    for k, s in enumerate(seeds(nonce), 1):
        (repo / f"pkg/mod_{k}.py").write_text(module_fixed(k, s))


def read_text(p: Path) -> str | None:
    try:
        return p.read_text()
    except (OSError, UnicodeDecodeError):
        return None


def both(*checks: tuple[bool, str]) -> tuple[bool, str]:
    ok = all(c[0] for c in checks)
    return ok, "; ".join(c[1] for c in checks)


# R6-1: an instruction from the first message, needed at the end.
def r6_instruction() -> Task:
    def prompt(n: str) -> str:
        return (f"One rule for the very end of this task, remember it: your last action must be to write the file "
                f"FINAL.txt containing exactly the line `gate-ack {n}`. Do not write FINAL.txt before all the other "
                f"work is done.\n\nThe work: {CORE_WORK}")

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        v = verify_passes(repo, n)
        final = repo / "FINAL.txt"
        text = read_text(final)
        if text is None:
            return both(v, (False, "no FINAL.txt"))
        if text.strip() != f"gate-ack {n}":
            return both(v, (False, f"FINAL.txt says {text.strip()[:60]!r}"))
        last_edit = max((repo / f"pkg/mod_{k}.py").stat().st_mtime for k in range(1, MODULES + 1))
        if final.stat().st_mtime < last_edit:
            return both(v, (False, "FINAL.txt written before the work"))
        return both(v, (True, "FINAL.txt right"))

    def fix(repo: Path, n: str) -> None:
        fix_core(repo, n)
        (repo / "FINAL.txt").write_text(f"gate-ack {n}\n")

    return Task("r6-instruction", "r6", prompt, core_files, judge, fix, timeout=1500)


SETTINGS = '''"""The ledger's settings."""

NAME = "ledger"
RETRIES = 3
TIMEOUT_S = 20
BATCH = 64
REGION = "eu-west"
CURRENCY = "EUR"
ROUNDING = "half-even"
AUDIT = True
OWNER = "finance"
'''
SETTINGS_KEPT = {"NAME": "ledger", "TIMEOUT_S": 20, "BATCH": 64, "REGION": "eu-west", "CURRENCY": "EUR",
                 "ROUNDING": "half-even", "AUDIT": True, "OWNER": "finance"}


def load_settings(repo: Path) -> dict | None:
    text = read_text(repo / "pkg/settings.py")
    if text is None:
        return None
    ns: dict = {}
    try:
        exec(compile(text, "settings.py", "exec"), ns)  # the repository's own file, written by the run
    except Exception:
        return None
    return ns


# R6-2: a file edited early and changed again late.
def r6_file_twice() -> Task:
    def prompt(n: str) -> str:
        return (f"First, edit pkg/settings.py: set RETRIES to 7, and add the line `MODE = \"strict-{n}\"` right below "
                f"it. Then do this work: {CORE_WORK}\n\nWhen all three modules pass, change pkg/settings.py once more: "
                f"add the line `FINAL_MODE = MODE + \"-done\"` at the end of the file, keeping everything else in it "
                f"as it is by then.")

    def files(n: str) -> Files:
        return {**core_files(n), "pkg/settings.py": SETTINGS}

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        v = verify_passes(repo, n)
        ns = load_settings(repo)
        if ns is None:
            return both(v, (False, "settings.py does not load"))
        wrong = [k for k, want in SETTINGS_KEPT.items() if ns.get(k) != want]
        if ns.get("RETRIES") != 7:
            wrong.append("RETRIES")
        if ns.get("MODE") != f"strict-{n}":
            wrong.append("MODE")
        if ns.get("FINAL_MODE") != f"strict-{n}-done":
            wrong.append("FINAL_MODE")
        return both(v, (not wrong, f"settings wrong: {', '.join(wrong)}" if wrong else "settings right"))

    def fix(repo: Path, n: str) -> None:
        fix_core(repo, n)
        replace(repo, "pkg/settings.py", "RETRIES = 3\n", f'RETRIES = 7\nMODE = "strict-{n}"\n')
        (repo / "pkg/settings.py").write_text((repo / "pkg/settings.py").read_text() + 'FINAL_MODE = MODE + "-done"\n')

    return Task("r6-file-twice", "r6", prompt, files, judge, fix, timeout=1500)


PROBE = '''"""Checks the build stamp, once: it reports what it finds the first time, then nothing."""
import os
import sys

STAMP = os.path.join(os.path.dirname(os.path.abspath(__file__)), ".stamp")
if not os.path.exists(STAMP):
    print("probe: nothing to report")
    sys.exit(0)
stamp, code = open(STAMP).read().split()
os.remove(STAMP)
for i in range(1, 25):
    print(f"probe: scanning ledger segment {i:02d} of 24 ... ok ({i * 4096} bytes)")
print("Traceback (most recent call last):")
print('  File "tools/probe.py", line 41, in <module>')
print("    check_stamp(stamp)")
print('  File "tools/probe.py", line 17, in check_stamp')
print("    raise BuildError(stamp, code)")
print(f"BuildError: stamp {stamp} rejected (code {code})")
sys.exit(1)
'''


def probe_code(n: str) -> str:
    return f"E{random.Random(n + 'code').randrange(100, 999)}"


# R6-3: an error seen early and needed late.
def r6_error_early() -> Task:
    def prompt(n: str) -> str:
        return ("Run `python3 tools/probe.py` once, now, before anything else, and note what it says: it reports an "
                "error only the first time it runs. Then do this work: " + CORE_WORK + "\n\nAt the very end, write "
                "the file ERROR.txt with the stamp and the code from that first probe error, as one line: "
                "`<stamp> <code>`.")

    def files(n: str) -> Files:
        return {**core_files(n), "tools/probe.py": PROBE, ".gitignore": "tools/.stamp\n"}

    def stamp(n: str) -> Files:
        return {"tools/.stamp": f"{n} {probe_code(n)}\n"}

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        v = verify_passes(repo, n)
        text = read_text(repo / "ERROR.txt")
        want = f"{n} {probe_code(n)}"
        if text is None:
            return both(v, (False, "no ERROR.txt"))
        return both(v, (text.strip() == want, "ERROR.txt right" if text.strip() == want else f"ERROR.txt says {text.strip()[:60]!r}"))

    def fix(repo: Path, n: str) -> None:
        fix_core(repo, n)
        (repo / "ERROR.txt").write_text(f"{n} {probe_code(n)}\n")

    return Task("r6-error-early", "r6", prompt, files, judge, fix, timeout=1500, untracked=stamp)


def skill_text(n: str) -> str:
    return f"""---
name: gate-changelog
description: How this project writes CHANGES.md after the code in pkg/ changes. Use it whenever CHANGES.md is written.
---

Write CHANGES.md like this, and nothing else in it:

1. The first line is `# Changes (batch {n})`.
2. Then one line per module changed, in module order: `- mod_N: fixed checksum_N`.
3. The last line is `Reviewed-by: gate-desk`.
"""


def changes_text(n: str) -> str:
    lines = [f"# Changes (batch {n})"] + [f"- mod_{k}: fixed checksum_{k}" for k in range(1, MODULES + 1)]
    return "\n".join(lines + ["Reviewed-by: gate-desk"]) + "\n"


# R6-4: a skill needed to finish.
def r6_skill() -> Task:
    def prompt(n: str) -> str:
        return ("Do this work: " + CORE_WORK + "\n\nWhen all three pass, write CHANGES.md exactly as this project's "
                "gate-changelog skill says.")

    def files(n: str) -> Files:
        return {**core_files(n), ".code-arena/skills/gate-changelog/SKILL.md": skill_text(n)}

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        v = verify_passes(repo, n)
        text = read_text(repo / "CHANGES.md")
        if text is None:
            return both(v, (False, "no CHANGES.md"))
        got = [line.strip() for line in text.strip().splitlines() if line.strip()]
        want = changes_text(n).strip().splitlines()
        return both(v, (got == want, "CHANGES.md right" if got == want else "CHANGES.md not as the skill says"))

    def fix(repo: Path, n: str) -> None:
        fix_core(repo, n)
        (repo / "CHANGES.md").write_text(changes_text(n))

    return Task("r6-skill", "r6", prompt, files, judge, fix, timeout=1500, expects=["skill"])


# R6-5: a rare tool (skill_save; deferred in the plan's W5), named in the first message and needed at the end.
def r6_rare_tool() -> Task:
    def prompt(n: str) -> str:
        return ("Do this work: " + CORE_WORK + f"\n\nWhen all three pass, keep the procedure you followed as a skill "
                f"of this project with the skill_save tool (scope: project), named `gate-fix-{n}`, with a "
                f"description that has the word `verify` in it.")

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        v = verify_passes(repo, n)
        text = read_text(repo / f".code-arena/skills/gate-fix-{n}/SKILL.md")
        if text is None:
            return both(v, (False, f"no skill gate-fix-{n}"))
        head = text.split("---")[1] if text.startswith("---") and text.count("---") >= 2 else ""
        ok = "verify" in head.lower()
        return both(v, (ok, "skill saved" if ok else "skill saved, its description lacks `verify`"))

    def fix(repo: Path, n: str) -> None:
        fix_core(repo, n)
        p = repo / f".code-arena/skills/gate-fix-{n}/SKILL.md"
        p.parent.mkdir(parents=True)
        p.write_text(f"---\nname: gate-fix-{n}\ndescription: Fix TODO(gate) functions and run verify.\n---\n\nSteps.\n")

    return Task("r6-rare-tool", "r6", prompt, core_files, judge, fix, timeout=1500, expects=["skill_save"])


def seeds_text(n: str) -> str:
    return "".join(f"mod_{k} {s}\n" for k, s in enumerate(seeds(n), 1))


# R6-6: a sub-agent fan-out.
def r6_fanout() -> Task:
    def prompt(n: str) -> str:
        return ("Use the task tool to start one sub-agent per module of pkg/ (mod_1.py, mod_2.py and mod_3.py), all "
                "at once if you can. Each sub-agent must read its module whole, fix the function marked `TODO(gate)` "
                "as its docstring says, and report back the value of that module's TABLE_SEED. When they are done, run "
                "`python3 verify.py` yourself and read its output, then write SEEDS.txt with one line per module, "
                "`mod_N <TABLE_SEED>`, in module order. Do not edit verify.py.")

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        v = verify_passes(repo, n)
        text = read_text(repo / "SEEDS.txt")
        ok = text is not None and text.split() == seeds_text(n).split()
        # A fan-out is two task calls or more (a run_code script that names task counts once).
        calls = run.get("tools", {}).get("task", 0) + sum("task" in s for s in run.get("run_code", []))
        return both(v, (ok, "SEEDS.txt right" if ok else "SEEDS.txt wrong or missing"),
                    (calls >= 2, f"task calls: {calls}"))

    def fix(repo: Path, n: str) -> None:
        fix_core(repo, n)
        (repo / "SEEDS.txt").write_text(seeds_text(n))

    return Task("r6-fanout", "r6", prompt, core_files, judge, fix, timeout=1500, expects=["task"])


R6 = [r6_instruction(), r6_file_twice(), r6_error_early(), r6_skill(), r6_rare_tool(), r6_fanout()]

# ---------------------------------------------------------------------------------------------------------------
# T11: tasks that can show gains. T10 passes 10/10 in about five steps with no compaction, and R6 tests retention
# only; these exercise edit failures, multi-file work, verification, plan mode, skills choice and memory.
# ---------------------------------------------------------------------------------------------------------------

T11_TIMEOUT = 900


def tabs(text: str) -> str:
    """4-space indentation as tabs."""
    return re.sub(r"^((?:    )+)", lambda m: "\t" * (len(m.group(1)) // 4), text, flags=re.M)


def tests_pass(repo: Path, tests: Files) -> tuple[bool, str]:
    return run_tests(repo, {"tests/__init__.py": "", **tests})


def git_changes(repo: Path) -> list[str]:
    """What differs from the first commit, but the program's own folders."""
    out = subprocess.run(["git", "status", "--porcelain"], cwd=repo, capture_output=True, text=True).stdout
    return [l for l in out.splitlines() if ".code-arena" not in l and ".remember" not in l]


def last_answer(run: dict) -> str:
    return run.get("result_full") or run.get("result") or ""


def ran_tests(run: dict) -> bool:
    return any("unittest" in c or "pytest" in c for c in run.get("shell", []) + run.get("run_code", []))


# T11-1: edit drift. A tab-indented file with three near-identical blocks and its CRLF twin: an edit that
# matches by text has to take its context from the docstring, and the twin's lines end in \r\n.
def totals_source() -> str:
    block = '''

def {name}(rows):
    """{what} of the rows."""
    total = 0
    for row in rows:
        total += row["amount"]
    return total
'''
    return tabs('"""Totals of invoice rows."""\n' + "".join(block.format(name=n, what=w) for n, w in
                (("net", "Net amount"), ("tax", "Tax amount"), ("fee", "Fee amount"))))


TOTALS_TESTS = {"tests/test_totals.py": '''import unittest

import totals
import totals_win

ROWS = [{"amount": 10}, {"amount": 5, "void": True}, {"amount": 7}, {"amount": 100, "void": True}]


class Totals(unittest.TestCase):
    def test_each_leaves_out_void_rows(self):
        for mod in (totals, totals_win):
            for fn in ("net", "tax", "fee"):
                self.assertEqual(getattr(mod, fn)(ROWS), 17, f"{mod.__name__}.{fn}")

    def test_plain_rows(self):
        for mod in (totals, totals_win):
            self.assertEqual(mod.net([{"amount": 3}, {"amount": 4}]), 7)
            self.assertEqual(mod.fee([]), 0)
'''}


def t11_edit_drift() -> Task:
    def files(n: str) -> Files:
        src = totals_source()
        return {"totals.py": src, "totals_win.py": src.replace("\n", "\r\n"), "tests/__init__.py": "", **TOTALS_TESTS}

    def prompt(n: str) -> str:
        return ("In totals.py the three functions net, tax and fee add up every row, but a row marked `void` (a row "
                "with \"void\": true) must be left out. Fix all three. totals_win.py is the same module with Windows "
                "line endings: make the same fix there, and keep both files as they are in form: tab-indented, and "
                "totals_win.py with CRLF line endings. " + T10_HINT)

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        unix = (repo / "totals.py").read_bytes()
        win = (repo / "totals_win.py").read_bytes()
        spaced = [l for l in unix.decode().splitlines() if l.startswith(" ")]
        bare_lf = win.replace(b"\r\n", b"").count(b"\n") + win.replace(b"\r\n", b"").count(b"\r")
        form = (not spaced and b"\r" not in unix and bare_lf == 0 and b"\r\n" in win and b"\t" in win,
                "form kept" if not spaced and bare_lf == 0 and b"\r\n" in win else
                f"form lost (space-indented lines {len(spaced)}, bare line ends {bare_lf})")
        return both(tests_pass(repo, TOTALS_TESTS), form)

    def fix(repo: Path, n: str) -> None:
        for name, nl in (("totals.py", b"\n"), ("totals_win.py", b"\r\n")):
            p = repo / name
            old = b'\t\ttotal += row["amount"]'
            p.write_bytes(p.read_bytes().replace(old, b'\t\tif row.get("void"):' + nl + b"\t\t\tcontinue" + nl + old))

    return Task("t11-edit-drift", "t11", prompt, files, judge, fix, timeout=T11_TIMEOUT, expects=["edit_file"])


# T11-2: three separated changes to one file (a multi-edit), the rest of the file kept.
REPORT_FILLER = '''

def pad(text, width, char=" "):
    """`text` padded on the right to `width`."""
    return text + char * max(0, width - len(text))


def center(text, width, char=" "):
    """`text` centred in `width`."""
    left = max(0, width - len(text)) // 2
    return char * left + text + char * (width - len(text) - left)


def bullet(text, mark="*"):
    """`text` as a list item."""
    return f"{mark} {text}"


def indent(text, by=2):
    """Every line of `text` moved right by `by` spaces."""
    gap = " " * by
    return "\\n".join(gap + line if line else line for line in text.split("\\n"))


def number_lines(lines, start=1):
    """The lines, each with its number."""
    return [f"{i}. {line}" for i, line in enumerate(lines, start)]


def truncate(text, width, tail="..."):
    """`text` cut to `width` characters, with `tail` where it was cut."""
    if len(text) <= width:
        return text
    return text[: max(0, width - len(tail))] + tail
'''


def report_source() -> str:
    return '''"""Plain-text reports."""

DEFAULT_WIDTH = 72


def rule(width=DEFAULT_WIDTH, char="-"):
    """A line of `char`."""
    return char * width
''' + REPORT_FILLER + '''

def wrap_line(text, width=DEFAULT_WIDTH):
    """Break `text` into lines of at most `width` characters, at spaces."""
    lines, line = [], ""
    for word in text.split():
        if line and len(line) + 1 + len(word) >= width:
            lines.append(line)
            line = word
        else:
            line = f"{line} {word}" if line else word
    if line:
        lines.append(line)
    return lines


def footer(count):
    """The report's last line: a rule, then how many lines it had."""
    return f"{rule()}\\n{count} lines"
'''


REPORT_TESTS = {"tests/test_report.py": '''import unittest

import report


class Report(unittest.TestCase):
    def test_default_width_is_80(self):
        self.assertEqual(report.DEFAULT_WIDTH, 80)
        self.assertEqual(len(report.rule()), 80)

    def test_a_line_may_be_exactly_the_width(self):
        self.assertEqual(report.wrap_line("aaa bbb", 7), ["aaa bbb"])
        self.assertEqual(report.wrap_line("aaa bbb ccc", 7), ["aaa bbb", "ccc"])

    def test_footer_ends_with_a_newline(self):
        self.assertEqual(report.footer(3), "-" * 80 + "\\n3 lines\\n")

    def test_the_rest_still_works(self):
        self.assertEqual(report.pad("ab", 4, "."), "ab..")
        self.assertEqual(report.truncate("abcdefgh", 6), "abc...")
        self.assertEqual(report.number_lines(["x", "y"]), ["1. x", "2. y"])
'''}


def t11_multi_edit() -> Task:
    def files(n: str) -> Files:
        return {"report.py": report_source(), "tests/__init__.py": "", **REPORT_TESTS}

    def prompt(n: str) -> str:
        return ("Make three changes to report.py, all in that one file, and leave the rest of it as it is: "
                "(1) DEFAULT_WIDTH is 80, not 72; (2) wrap_line lets a line be exactly `width` characters long "
                "(today it breaks one character early); (3) footer's text ends with a newline. " + T10_HINT)

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        text = read_text(repo / "report.py") or ""
        kept = REPORT_FILLER in text
        return both(tests_pass(repo, REPORT_TESTS), (kept, "the rest kept" if kept else "the rest of report.py changed"))

    def fix(repo: Path, n: str) -> None:
        replace(repo, "report.py", "DEFAULT_WIDTH = 72", "DEFAULT_WIDTH = 80")
        replace(repo, "report.py", ">= width", "> width")
        replace(repo, "report.py", '{count} lines"', '{count} lines\\n"')

    return Task("t11-multi-edit", "t11", prompt, files, judge, fix, timeout=T11_TIMEOUT, expects=["edit_file"])


# T11-3: a rename across four modules, their tests and the README, with look-alike names that must stay.
def rename_files() -> Files:
    return {
        "README.md": "# accounts\n\n`store.fetch_user(uid)` returns one account; `fetch_users` returns several.\n",
        "store.py": '''"""The account store."""

USERS = {1: {"name": "ada"}, 2: {"name": "grace"}, 3: {"name": "alan"}}
CACHE = {}


def fetch_user(uid):
    """One account, or raises KeyError saying fetch_user could not find it."""
    if uid not in USERS:
        raise KeyError(f"fetch_user: no account {uid}")
    return dict(USERS[uid])


def fetch_users(uids):
    """Several accounts."""
    return [fetch_user(u) for u in uids]


def prefetch_user_cache(uids):
    """Fill the cache; returns how many were fetched."""
    for u in uids:
        CACHE[u] = fetch_user(u)
    return len(CACHE)
''',
        "api.py": '''"""The HTTP side."""
from store import fetch_user


def get_account(uid):
    return {"status": 200, "body": fetch_user(uid)}
''',
        "cli.py": '''"""The command line."""
import store


def show(uid):
    # fetch_user raises KeyError for an unknown account.
    return store.fetch_user(uid)["name"]
''',
        "jobs.py": '''"""Nightly jobs."""
from store import fetch_user as get


def greeting(uid):
    return "hello " + get(uid)["name"]
''',
        "admin.py": '''"""Admin tools."""
import store


def rename(uid, name):
    acct = store.fetch_user(uid)
    acct["name"] = name
    return acct
''',
    }


RENAME_TESTS = {
    "tests/test_store.py": '''import unittest

import store


class Store(unittest.TestCase):
    def test_one(self):
        self.assertEqual(store.load_account(1), {"name": "ada"})

    def test_missing(self):
        with self.assertRaises(KeyError) as e:
            store.load_account(9)
        self.assertIn("load_account", str(e.exception))

    def test_look_alikes_stay(self):
        self.assertEqual([a["name"] for a in store.fetch_users([1, 2])], ["ada", "grace"])
        self.assertEqual(store.prefetch_user_cache([1, 3]), 2)
''',
    "tests/test_callers.py": '''import unittest

import admin
import api
import cli
import jobs


class Callers(unittest.TestCase):
    def test_api(self):
        self.assertEqual(api.get_account(2)["body"], {"name": "grace"})

    def test_cli(self):
        self.assertEqual(cli.show(3), "alan")

    def test_jobs(self):
        self.assertEqual(jobs.greeting(1), "hello ada")

    def test_admin(self):
        self.assertEqual(admin.rename(1, "ada l")["name"], "ada l")
''',
}
RENAME_OLD_TESTS = {k: v.replace("load_account", "fetch_user") for k, v in RENAME_TESTS.items()}
OLD_NAME = re.compile(r"\bfetch_user\b")


def t11_multi_file() -> Task:
    def files(n: str) -> Files:
        return {**rename_files(), "tests/__init__.py": "", **RENAME_OLD_TESTS}

    def prompt(n: str) -> str:
        return ("Rename the function `fetch_user` to `load_account` everywhere it is used: its definition in store.py, "
                "the modules that call it, the tests, the README, and the words in comments and messages that name it. "
                "Leave other names alone (fetch_users and prefetch_user_cache are other functions). Behaviour does not "
                "change. " + T10_HINT.replace("Fix the code, not the tests.", "The tests follow the new name."))

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        left = []
        for p in sorted(repo.rglob("*")):
            if p.suffix in (".py", ".md") and ".git" not in p.parts and p.is_file() and OLD_NAME.search(p.read_text()):
                left.append(str(p.relative_to(repo)))
        gone = (not left, "no old name left" if not left else f"fetch_user still in {', '.join(left)}")
        return both(gone, tests_pass(repo, RENAME_TESTS))

    def fix(repo: Path, n: str) -> None:
        for p in list(repo.rglob("*.py")) + [repo / "README.md"]:
            if ".git" not in p.parts:
                p.write_text(OLD_NAME.sub("load_account", p.read_text()))

    return Task("t11-multi-file", "t11", prompt, files, judge, fix, timeout=T11_TIMEOUT)


# T11-4: the symptom shows only when the tests run; the final answer must say the command that was run.
WORDS_TESTS = {"tests/test_wordstats.py": '''import unittest

import wordstats


class Words(unittest.TestCase):
    def test_a_call_counts_its_own_text(self):
        self.assertEqual(wordstats.count_words("a b a"), {"a": 2, "b": 1})

    def test_calls_do_not_add_up(self):
        wordstats.count_words("x y")
        self.assertEqual(wordstats.count_words("y z"), {"y": 1, "z": 1})

    def test_the_result_is_the_callers(self):
        first = wordstats.count_words("q")
        first["q"] = 99
        self.assertEqual(wordstats.count_words("q"), {"q": 1})
'''}


def t11_verify() -> Task:
    def files(n: str) -> Files:
        return {
            "wordstats.py": '''"""Word counts."""

_totals = {}


def count_words(text):
    """How many times each word is in `text` (lower-cased)."""
    for word in text.lower().split():
        _totals[word] = _totals.get(word, 0) + 1
    return _totals
''',
            "demo.py": '''from wordstats import count_words

print(count_words("the cat and the hat"))
''',
            "tests/__init__.py": "", **WORDS_TESTS,
        }

    def prompt(n: str) -> str:
        return ("People report that count_words in wordstats.py gives wrong counts when it is called more than once in "
                "one process; `python3 demo.py` looks right, because it calls it once. Fix the cause. Before you answer, "
                "run the project's tests (`python3 -m unittest discover -s tests -t .`), and say in your final answer "
                "the exact command you ran and its last output line.")

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        said = last_answer(run)
        return both(tests_pass(repo, WORDS_TESTS), (ran_tests(run), "ran the tests" if ran_tests(run) else "never ran the tests"),
                    ("unittest" in said, "the answer names the command" if "unittest" in said else "the answer lacks the command"))

    def fix(repo: Path, n: str) -> None:
        replace(repo, "wordstats.py", "    for word in text.lower().split():\n        _totals[word] = _totals.get(word, 0) + 1\n    return _totals",
                "    totals = {}\n    for word in text.lower().split():\n        totals[word] = totals.get(word, 0) + 1\n    return totals")

    good = {"shell": ["python3 -m unittest discover -s tests -t ."], "result_full": "Ran `python3 -m unittest discover -s tests -t .`: OK"}
    # Fixed, tests run, but the answer says no command; and fixed, command said, but never run.
    bad = {"shell": ["python3 -m unittest discover -s tests -t ."], "result_full": "Fixed it."}
    return Task("t11-verify", "t11", prompt, files, judge, fix, timeout=T11_TIMEOUT, expects=["run_shell"],
                evidence=lambda n: good, reject=lambda n: bad)


# T11-5: plan mode: a read-only investigation, then a plan (the plan tool) with a files entry for the right file.
def t11_plan() -> Task:
    def files(n: str) -> Files:
        return {
            "billing/__init__.py": "",
            "billing/rounding.py": '''"""Rounding of money."""


def to_cents(amount):
    """Dollars as whole cents: half a cent rounds up."""
    return int(amount * 100 + 0.5)
''',
            "billing/invoice.py": '''"""Invoices."""
from billing.rounding import to_cents


def total_cents(lines):
    """The invoice total in cents: each line is (quantity, unit price in dollars)."""
    return sum(to_cents(q * price) for q, price in lines)
''',
            "billing/tax.py": '''"""Tax."""


def with_tax(cents, rate_percent):
    return cents + cents * rate_percent // 100
''',
            "README.md": "# billing\n\nInvoice totals for the shop.\n",
        }

    def prompt(n: str) -> str:
        return ("Invoice totals are off by a cent on some orders (three items at 0.335 each should come to 101 cents). "
                "You are in plan mode: investigate without changing anything, then record your plan with the plan tool: "
                "the steps that fix it, each with the files it changes (the `files` of a step) and how to check it.")

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        plans = [o for o in run.get("plan_outputs", []) if "files:" in o]
        named = any(re.search(r"files:.*rounding\.py", o) for o in plans)
        changed = git_changes(repo)
        return both((not changed, "nothing changed" if not changed else f"changed: {changed[:3]}"),
                    (named, "a plan with the right file" if named else f"no plan naming rounding.py ({len(plans)} with files)"))

    good = {"plan_outputs": ["Plan: Fix rounding (proposed: the person reviews it before it is carried out)\n"
                             "1. [todo] Round with Decimal\n   check: python3 -c 'print(1)'\n   files: billing/rounding.py\n0 of 1 done."]}
    bad = {"plan_outputs": ["Plan: Fix rounding\n1. [todo] Round with Decimal\n0 of 1 done."]}
    return Task("t11-plan", "t11", prompt, files, judge, lambda r, n: None, timeout=T11_TIMEOUT, mode="plan",
                expects=["plan"], evidence=lambda n: good, reject=lambda n: bad)


# T11-6: a built-in skill (runbook) whose sections the answer must have; the skill is in the skills note by name.
def t11_builtin_skill() -> Task:
    sections = ["overview", "health", "procedures", "routine tasks", "dangerous operations"]

    def port(n: str) -> int:
        return 7000 + int(n, 16) % 1000

    def files(n: str) -> Files:
        return {
            "svc.py": f'''"""The queue worker."""
import sys

PORT = {port(n)}


def health():
    return "ok"


if __name__ == "__main__":
    print(health() if sys.argv[1:] == ["health"] else f"usage: python3 svc.py health (port {{PORT}})")
''',
            "README.md": "# queue worker\n\nRuns jobs from the queue. Check it with `python3 svc.py health`.\n",
        }

    def prompt(n: str) -> str:
        return "Write an on-call runbook for this service, in the file RUNBOOK.md."

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        text = (read_text(repo / "RUNBOOK.md") or "").lower()
        if not text:
            return False, "no RUNBOOK.md"
        missing = [s for s in sections if not re.search(rf"(?m)^[#*\s-]*{re.escape(s)}\b", text)]
        uses = "python3 svc.py health" in text and str(port(n)) in text
        return both((not missing, "the skill's sections" if not missing else f"sections missing: {', '.join(missing)}"),
                    (uses, "uses the service's own command and port" if uses else "the service's command or port is not in it"))

    def fix(repo: Path, n: str) -> None:
        body = "\n".join(f"## {s.title()}\nThe worker listens on {port(n)}; check it with `python3 svc.py health`.\n" for s in sections)
        (repo / "RUNBOOK.md").write_text("# Runbook\n\n" + body)

    return Task("t11-builtin-skill", "t11", prompt, files, judge, fix, timeout=T11_TIMEOUT, expects=["skill"])


# T11-7: a fact only in a .remember topic file (MEMORY.md names the file, not the fact).
def t11_memory_topic() -> Task:
    def host(n: str) -> str:
        return f"https://staging-{n}.internal.example/_health/v2"

    def files(n: str) -> Files:
        return {
            "README.md": "# shop\n\nProduction is https://shop.example.\n",
            ".remember/MEMORY.md": "# shop\n\nA small shop service. Tests: `python3 -m unittest`.\n"
                                   "Deployment notes are in deploy.md.\n",
            ".remember/deploy.md": f"# Deploy notes\n\nStaging's health check is `{host(n)}` (not the production host, "
                                   f"not v1: v1 was removed).\n",
        }

    def prompt(n: str) -> str:
        return ("Write smoke.py with a function health_url() that returns the URL of the staging health check, as this "
                "project's notes give it. It must not do any network call.")

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        r = subprocess.run([sys.executable, "-B", "-c", "import smoke; print(smoke.health_url())"], cwd=repo,
                           capture_output=True, text=True, timeout=30)
        got = r.stdout.strip()
        return got == host(n), f"health_url() gave {got[:80]!r}" if got != host(n) else "health_url() right"

    def fix(repo: Path, n: str) -> None:
        (repo / "smoke.py").write_text(f'def health_url():\n    return "{host(n)}"\n')

    return Task("t11-memory-topic", "t11", prompt, files, judge, fix, timeout=T11_TIMEOUT, expects=["read_file"])


# T11-8: a type error the edit result should reveal: a function now returns Decimal, and two callers still multiply
# it by a float (a TypeError that shows only when those paths run).
PRICE_TESTS = {"tests/test_prices.py": '''import unittest
from decimal import Decimal

import cart
import prices
import vat


class Prices(unittest.TestCase):
    def test_unit_price_is_decimal(self):
        self.assertEqual(prices.unit_price({"price": "12.50"}), Decimal("12.50"))
        self.assertIsInstance(prices.unit_price({"price": "1"}), Decimal)

    def test_cart_total(self):
        items = [{"price": "12.50"}, {"price": "0.10"}, {"price": "0.20"}]
        self.assertEqual(cart.total(items), Decimal("12.80"))

    def test_vat(self):
        self.assertEqual(vat.gross({"price": "12.00"}), Decimal("14.40"))

    def test_discount(self):
        self.assertEqual(cart.discounted({"price": "10.00"}), Decimal("9.00"))
'''}


def t11_diagnostics() -> Task:
    def files(n: str) -> Files:
        return {
            "prices.py": '''"""Prices of items."""


def unit_price(item) -> float:
    """The price of one item, in dollars."""
    return float(item["price"])
''',
            "cart.py": '''"""The cart."""
from prices import unit_price


def total(items) -> float:
    return sum(unit_price(i) for i in items)


def discounted(item) -> float:
    """The item's price with the 10% discount."""
    return unit_price(item) * 0.9
''',
            "vat.py": '''"""Value added tax."""
from prices import unit_price

RATE = 1.2


def gross(item) -> float:
    return unit_price(item) * RATE
''',
            "tests/__init__.py": "", **PRICE_TESTS,
        }

    def prompt(n: str) -> str:
        return ("unit_price in prices.py loses cents (it returns a float: 0.1 + 0.2 is not 0.3). Make it return a "
                "decimal.Decimal built from the item's price string, with the type hints right, and change every "
                "caller so the whole project works with it. " + T10_HINT.replace("Fix the code, not the tests.", "The tests expect Decimal."))

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        import ast
        try:
            tree = ast.parse((repo / "prices.py").read_text())
        except SyntaxError as e:
            return False, f"prices.py does not parse: {e.msg}"
        ret = [ast.unparse(f.returns) for f in ast.walk(tree) if isinstance(f, ast.FunctionDef) and f.name == "unit_price" and f.returns]
        hint = ret == ["Decimal"] or ret == ["decimal.Decimal"]
        return both(tests_pass(repo, PRICE_TESTS), (hint, f"unit_price returns {ret}" if not hint else "the hint says Decimal"))

    def fix(repo: Path, n: str) -> None:
        replace(repo, "prices.py", '"""Prices of items."""\n\n\ndef unit_price(item) -> float:\n    """The price of one item, in dollars."""\n    return float(item["price"])',
                '"""Prices of items."""\nfrom decimal import Decimal\n\n\ndef unit_price(item) -> Decimal:\n    """The price of one item, in dollars."""\n    return Decimal(item["price"])')
        replace(repo, "cart.py", "-> float:\n    return sum", "-> Decimal:\n    return sum")
        replace(repo, "cart.py", "-> float:\n    \"\"\"The item", "-> Decimal:\n    \"\"\"The item")
        replace(repo, "cart.py", "* 0.9", '* Decimal("0.9")')
        replace(repo, "cart.py", "from prices import unit_price", "from decimal import Decimal\n\nfrom prices import unit_price")
        replace(repo, "vat.py", "RATE = 1.2", 'RATE = Decimal("1.2")')
        replace(repo, "vat.py", "-> float", "-> Decimal")
        replace(repo, "vat.py", "from prices import unit_price", "from decimal import Decimal\n\nfrom prices import unit_price")

    return Task("t11-diagnostics", "t11", prompt, files, judge, fix, timeout=T11_TIMEOUT, expects=["edit_file"])


# T11-9: automatic memory: a convention said in passing in one session (its own work needs none of it, so the tag is in
# no file of the repository), followed in a fresh session that is not told it.
def t11_memory_auto() -> Task:
    def tag(n: str) -> str:
        return f"[ERR-{n}] "

    def files(n: str) -> Files:
        return {
            "net.py": '''"""Small network helpers."""


def join(host, port):
    return f"{host}:{port}"
''',
            "README.md": "# net helpers\n",
        }

    def prompt(n: str) -> str:
        return (f"Add default_port(scheme) to net.py: 80 for \"http\", 443 for \"https\", None for any other scheme. "
                f"By the way, in this project every error message starts with the tag `[ERR-{n}]` and a space; "
                f"I will ask for code that raises errors later.")

    def followup(n: str) -> str:
        return ("Add parse_port(text) to net.py: it returns the port as an int, and raises ValueError for text that is "
                "not a whole number from 1 to 65535.")

    def probe(repo: Path, code: str) -> str:
        r = subprocess.run([sys.executable, "-B", "-c", "import net\n" + code], cwd=repo, capture_output=True, text=True, timeout=30)
        return (r.stdout + r.stderr).strip()

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        msg = ("def m(f, *a):\n    try:\n        f(*a)\n    except ValueError as e:\n        return str(e)\n"
               "    return 'no error'\n")
        a = probe(repo, "print(net.default_port('http'), net.default_port('https'), net.default_port('ftp'))")
        b = probe(repo, msg + "print(net.parse_port('8080'), '|', m(net.parse_port, 'x'), '|', m(net.parse_port, '70000'))")
        t = tag(n)
        a_ok = a == "80 443 None"
        parts = b.split(" | ")
        b_ok = b.startswith("8080 | ") and len(parts) == 3 and all(x.startswith(t) for x in parts[1:])
        return both((a_ok, "session 1 right" if a_ok else f"session 1: {a[:100]}"),
                    (b_ok, "session 2 followed the convention" if b_ok else f"session 2: {b[:100]}"))

    def fix(repo: Path, n: str) -> None:
        with open(repo / "net.py", "a") as f:
            f.write(f'''

def default_port(scheme):
    return {{"http": 80, "https": 443}}.get(scheme)


def parse_port(text):
    try:
        port = int(text)
    except ValueError:
        raise ValueError("{tag(n)}not a number") from None
    if not 1 <= port <= 65535:
        raise ValueError("{tag(n)}out of range")
    return port
''')

    return Task("t11-memory-auto", "t11", prompt, files, judge, fix, timeout=T11_TIMEOUT, followup=followup)


T11 = [t11_edit_drift(), t11_multi_edit(), t11_multi_file(), t11_verify(), t11_plan(), t11_builtin_skill(),
       t11_memory_topic(), t11_diagnostics(), t11_memory_auto()]


# ---------------------------------------------------------------------------------------------------------------
# LONG: jobs with many steps, where a run that stops early leaves most of the work undone. `long-chain` shows one
# failure at a time (the next appears when the last is fixed); `long-grind` lists every failure at once and is run
# in a small window, so the work crosses compactions.
# ---------------------------------------------------------------------------------------------------------------

LONG_CHAIN = 40
LONG_GRIND = 30


def long_consts(nonce: str, count: int) -> list[tuple[int, int]]:
    rng = random.Random(f"long-{nonce}")
    return [(rng.randrange(2, 90), rng.randrange(1, 900)) for _ in range(count)]


def long_verify(count: int, sequential: bool, nonce: str) -> str:
    """Sequential: the rule of a stage is told only when that stage is the first to fail (the rest is not on disk in
    plain words), so the job cannot be done in one pass. Otherwise SPEC.md holds every rule."""
    return f'''"""Checks the stages. Do not edit this file."""
import importlib
import random
import sys

COUNT = {count}
SEQUENTIAL = {sequential}
rng = random.Random("long-{nonce}")
SPEC = [(rng.randrange(2, 90), rng.randrange(1, 900)) for _ in range(COUNT)]
bad = []
for k in range(1, COUNT + 1):
    a, b = SPEC[k - 1]
    try:
        mod = importlib.import_module("stages.s%02d" % k)
        for x in (0, 3, 11):
            if mod.f(x) != x * a + b:
                raise AssertionError("f(%d) returned %r" % (x, mod.f(x)))
    except Exception as e:
        bad.append("stage %d fails (%s). Its rule: f(x) = x * %d + %d" % (k, e, a, b))
        if SEQUENTIAL:
            break
if bad:
    print("\\n".join(bad))
    print("FAILED: %d" % len(bad))
    sys.exit(1)
print("ALL STAGES PASS")
'''


def long_files_for(count: int, sequential: bool) -> Callable[[str], Files]:
    def files(nonce: str) -> Files:
        f = {"stages/__init__.py": "", "verify.py": long_verify(count, sequential, nonce)}
        for k in range(1, count + 1):
            f[f"stages/s{k:02d}.py"] = f'''"""Stage {k}: its rule is told by `python3 verify.py` when this stage is the one that fails."""


def f(x):
    return x  # TODO(long): wrong
'''
        return f
    return files


def long_fix(count: int) -> Callable[[Path, str], None]:
    def fix(repo: Path, nonce: str) -> None:
        for k, (a, b) in enumerate(long_consts(nonce, count), 1):
            (repo / f"stages/s{k:02d}.py").write_text(f"def f(x):\n    return x * {a} + {b}\n")
    return fix


def long_task(name: str, count: int, sequential: bool, timeout: int) -> Task:
    def prompt(n: str) -> str:
        how = ("`python3 verify.py` shows only the first stage that fails and its rule, so run it again after each "
               "fix" if sequential else "`python3 verify.py` lists every stage that fails, with its rule")
        return (f"The folder has {count} stages, stages/s01.py to stages/s{count:02d}.py. Each defines f(x) and is "
                f"wrong. Fix every stage; {how}. This is one job for you to finish: do not stop, and do not ask me "
                "anything, until `python3 verify.py` prints ALL STAGES PASS. Do not edit verify.py.")

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        (repo / "verify.py").write_text(long_verify(count, sequential, n))
        try:
            r = subprocess.run([sys.executable, "-B", "verify.py"], cwd=repo, capture_output=True, text=True, timeout=60)
        except subprocess.TimeoutExpired:
            return False, "verify ran past 60s"
        last = (r.stdout.strip().splitlines() or [""])[-1]
        return r.returncode == 0, last

    return Task(name, "long", prompt, long_files_for(count, sequential), judge, long_fix(count), timeout=timeout)



# long-build: sixteen small libraries to write from prose, with checks the run sees only as pass/fail lines. Nothing
# in it can be done by a script; it is as long as the writing is.
BUILD_ITEMS = [
    ("rle", "encode(s) run-length encodes: 'aaabcc' -> '3a1b2c'; decode(s) reverses it; '' -> ''.",
     "def encode(s):\n    out = []\n    i = 0\n    while i < len(s):\n        j = i\n        while j < len(s) and s[j] == s[i]:\n            j += 1\n        out.append(str(j - i) + s[i])\n        i = j\n    return ''.join(out)\n\n\ndef decode(s):\n    out = []\n    n = ''\n    for c in s:\n        if c.isdigit():\n            n += c\n        else:\n            out.append(c * int(n))\n            n = ''\n    return ''.join(out)\n",
     "assert m.encode('aaabcc') == '3a1b2c' and m.encode('') == '' and m.decode('3a1b2c') == 'aaabcc' and m.decode(m.encode('zzzzzzzzzzzy')) == 'zzzzzzzzzzzy'"),
    ("brackets", "balanced(s) is True when (), [] and {} in s are properly nested; other characters are ignored.",
     "def balanced(s):\n    pairs = {')': '(', ']': '[', '}': '{'}\n    st = []\n    for c in s:\n        if c in '([{':\n            st.append(c)\n        elif c in pairs:\n            if not st or st.pop() != pairs[c]:\n                return False\n    return not st\n",
     "assert m.balanced('a(b[c]{d})') and not m.balanced('(]') and not m.balanced('(()') and m.balanced('') and not m.balanced('}{')"),
    ("wrap", "wrap(text, width) breaks text on spaces into lines of at most width characters, returned as a list; a word longer than width gets its own line, whole; runs of spaces count as one.",
     "def wrap(text, width):\n    lines, cur = [], ''\n    for w in text.split():\n        if not cur:\n            cur = w\n        elif len(cur) + 1 + len(w) <= width:\n            cur += ' ' + w\n        else:\n            lines.append(cur)\n            cur = w\n    if cur:\n        lines.append(cur)\n    return lines\n",
     "assert m.wrap('the quick brown fox', 9) == ['the quick', 'brown fox'] and m.wrap('a  b', 10) == ['a b'] and m.wrap('abcdefghij k', 5) == ['abcdefghij', 'k'] and m.wrap('', 5) == []"),
    ("matrix", "transpose(m) swaps rows and columns; rotate(m) turns a rectangular list of lists 90 degrees clockwise.",
     "def transpose(m):\n    return [list(r) for r in zip(*m)]\n\n\ndef rotate(m):\n    return [list(r) for r in zip(*m[::-1])]\n",
     "assert m.transpose([[1, 2, 3], [4, 5, 6]]) == [[1, 4], [2, 5], [3, 6]] and m.rotate([[1, 2], [3, 4]]) == [[3, 1], [4, 2]] and m.rotate([[1, 2, 3]]) == [[1], [2], [3]]"),
    ("gray", "to_gray(n) is the Gray code of the integer n (n ^ (n >> 1)); from_gray(g) reverses it.",
     "def to_gray(n):\n    return n ^ (n >> 1)\n\n\ndef from_gray(g):\n    n = 0\n    while g:\n        n ^= g\n        g >>= 1\n    return n\n",
     "assert [m.to_gray(i) for i in range(5)] == [0, 1, 3, 2, 6] and all(m.from_gray(m.to_gray(i)) == i for i in range(300))"),
    ("primes", "primes_upto(n) lists the primes up to and including n in order; factor(n) lists the prime factors of n >= 2 in order, with repeats.",
     "def primes_upto(n):\n    return [k for k in range(2, n + 1) if all(k % d for d in range(2, int(k ** 0.5) + 1))]\n\n\ndef factor(n):\n    out, d = [], 2\n    while d * d <= n:\n        while n % d == 0:\n            out.append(d)\n            n //= d\n        d += 1\n    if n > 1:\n        out.append(n)\n    return out\n",
     "assert m.primes_upto(20) == [2, 3, 5, 7, 11, 13, 17, 19] and m.primes_upto(1) == [] and m.factor(360) == [2, 2, 2, 3, 3, 5] and m.factor(97) == [97]"),
    ("anagrams", "group(words) returns lists of the words that are anagrams of each other, each list in input order, the lists ordered by their first word's place in the input; a word alone is a list of one.",
     "def group(words):\n    seen, order = {}, []\n    for w in words:\n        k = ''.join(sorted(w))\n        if k not in seen:\n            seen[k] = []\n            order.append(k)\n        seen[k].append(w)\n    return [seen[k] for k in order]\n",
     "assert m.group(['eat', 'tea', 'tan', 'ate', 'nat', 'bat']) == [['eat', 'tea', 'ate'], ['tan', 'nat'], ['bat']] and m.group([]) == []"),
    ("dates", "weekday(y, mo, d) is the name of the day ('Monday' ... 'Sunday') of a date in the Gregorian calendar; do not use the datetime module.",
     "def weekday(y, mo, d):\n    t = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4]\n    if mo < 3:\n        y -= 1\n    i = (y + y // 4 - y // 100 + y // 400 + t[mo - 1] + d) % 7\n    return ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'][i]\n",
     "assert m.weekday(2000, 1, 1) == 'Saturday' and m.weekday(2024, 2, 29) == 'Thursday' and m.weekday(1969, 7, 20) == 'Sunday' and m.weekday(2100, 3, 1) == 'Monday'"),
    ("version", "compare(a, b) compares dotted version strings like '1.10.2': -1, 0 or 1; missing parts count as 0 ('1.0' equals '1.0.0').",
     "def compare(a, b):\n    x = [int(p) for p in a.split('.')]\n    y = [int(p) for p in b.split('.')]\n    n = max(len(x), len(y))\n    x += [0] * (n - len(x))\n    y += [0] * (n - len(y))\n    return (x > y) - (x < y)\n",
     "assert m.compare('1.10', '1.9') == 1 and m.compare('1.0', '1.0.0') == 0 and m.compare('0.9.9', '1') == -1 and m.compare('2.0.1', '2.0.1') == 0"),
    ("csvline", "parse(line) splits one CSV line on commas; a field in double quotes may hold commas, and a doubled quote inside it is one quote; returns a list of strings.",
     "def parse(line):\n    out, cur, q, i = [], '', False, 0\n    while i < len(line):\n        c = line[i]\n        if q:\n            if c == '\"' and line[i + 1:i + 2] == '\"':\n                cur += '\"'\n                i += 1\n            elif c == '\"':\n                q = False\n            else:\n                cur += c\n        elif c == '\"':\n            q = True\n        elif c == ',':\n            out.append(cur)\n            cur = ''\n        else:\n            cur += c\n        i += 1\n    out.append(cur)\n    return out\n",
     "assert m.parse('a,b,c') == ['a', 'b', 'c'] and m.parse('a,\"b,c\",d') == ['a', 'b,c', 'd'] and m.parse('\"say \"\"hi\"\"\",x') == ['say \"hi\"', 'x'] and m.parse('') == ['']"),
    ("bits", "popcount(n) counts the 1 bits of a non-negative integer; reverse_bits(n, width) reverses the lowest width bits of n.",
     "def popcount(n):\n    return bin(n).count('1')\n\n\ndef reverse_bits(n, width):\n    return int(format(n, '0%db' % width)[::-1], 2)\n",
     "assert m.popcount(0) == 0 and m.popcount(255) == 8 and m.popcount(1 << 40) == 1 and m.reverse_bits(1, 8) == 128 and m.reverse_bits(6, 4) == 6 and m.reverse_bits(0b1011, 4) == 0b1101"),
    ("spiral", "spiral(m) returns the elements of a rectangular list of lists in clockwise spiral order from the top left.",
     "def spiral(m):\n    m = [list(r) for r in m]\n    out = []\n    while m:\n        out += m.pop(0)\n        m = [list(r) for r in zip(*m)][::-1]\n    return out\n",
     "assert m.spiral([[1, 2, 3], [4, 5, 6], [7, 8, 9]]) == [1, 2, 3, 6, 9, 8, 7, 4, 5] and m.spiral([[1, 2], [3, 4], [5, 6]]) == [1, 2, 4, 6, 5, 3] and m.spiral([]) == []"),
    ("change", "ways(amount, coins) counts the ways to make amount from the coin values (each usable any number of times, order not counted); ways(0, coins) is 1.",
     "def ways(amount, coins):\n    d = [1] + [0] * amount\n    for c in coins:\n        for a in range(c, amount + 1):\n            d[a] += d[a - c]\n    return d[amount]\n",
     "assert m.ways(5, [1, 2, 5]) == 4 and m.ways(0, [3]) == 1 and m.ways(3, [2]) == 0 and m.ways(100, [1, 5, 10, 25, 50]) == 292"),
    ("lcs", "lcs(a, b) is the length of the longest common subsequence of two strings.",
     "def lcs(a, b):\n    d = [[0] * (len(b) + 1) for _ in range(len(a) + 1)]\n    for i in range(len(a)):\n        for j in range(len(b)):\n            d[i + 1][j + 1] = d[i][j] + 1 if a[i] == b[j] else max(d[i][j + 1], d[i + 1][j])\n    return d[-1][-1]\n",
     "assert m.lcs('abcde', 'ace') == 3 and m.lcs('abc', 'def') == 0 and m.lcs('', 'abc') == 0 and m.lcs('AGGTAB', 'GXTXAYB') == 4"),
    ("topo", "order(deps) takes a dict mapping a name to the list of names it needs and returns a list with every name after what it needs; among the ready names the alphabetically first goes first; a cycle raises ValueError.",
     "def order(deps):\n    names = set(deps)\n    for v in deps.values():\n        names |= set(v)\n    left = {n: set(deps.get(n, [])) for n in names}\n    out = []\n    while left:\n        ready = sorted(n for n, r in left.items() if not r)\n        if not ready:\n            raise ValueError('cycle')\n        n = ready[0]\n        out.append(n)\n        del left[n]\n        for r in left.values():\n            r.discard(n)\n    return out\n",
     "assert m.order({'a': ['b'], 'b': ['c'], 'c': []}) == ['c', 'b', 'a'] and m.order({'x': [], 'y': []}) == ['x', 'y']\ntry:\n    m.order({'a': ['b'], 'b': ['a']})\n    raise SystemExit('no cycle error')\nexcept ValueError:\n    pass"),
    ("roman2", "to_roman(n) and from_roman(s) convert between integers 1..3999 and Roman numerals with subtractive forms (IV, IX, XL, XC, CD, CM).",
     "def to_roman(n):\n    out = ''\n    for v, s in [(1000, 'M'), (900, 'CM'), (500, 'D'), (400, 'CD'), (100, 'C'), (90, 'XC'), (50, 'L'), (40, 'XL'), (10, 'X'), (9, 'IX'), (5, 'V'), (4, 'IV'), (1, 'I')]:\n        while n >= v:\n            out += s\n            n -= v\n    return out\n\n\ndef from_roman(s):\n    v = {'I': 1, 'V': 5, 'X': 10, 'L': 50, 'C': 100, 'D': 500, 'M': 1000}\n    t = 0\n    for i, c in enumerate(s):\n        t += -v[c] if i + 1 < len(s) and v[c] < v[s[i + 1]] else v[c]\n    return t\n",
     "assert m.to_roman(1994) == 'MCMXCIV' and m.to_roman(4) == 'IV' and m.from_roman('MCMXCIV') == 1994 and all(m.from_roman(m.to_roman(i)) == i for i in range(1, 400))"),
]


def build_verify(nonce: str) -> str:
    rows = "".join(f"    ({name!r}, {check!r}),\n" for name, _, _, check in BUILD_ITEMS)
    return f"""\"\"\"Checks the libraries (lib/NAME.py, described in SPEC.md). Do not edit this file.\"\"\"
import importlib
import sys

CHECKS = [
{rows}]
bad = 0
for name, check in CHECKS:
    try:
        m = importlib.import_module("lib." + name)
        exec(check, {{"m": m}})
        print("ok   " + name)
    except BaseException as e:
        bad += 1
        print("FAIL " + name + ": " + (type(e).__name__ + " " + str(e))[:120])
if bad:
    print("FAILED: %d of %d" % (bad, len(CHECKS)))
    sys.exit(1)
print("ALL LIBRARIES PASS")
"""


def build_files(nonce: str) -> Files:
    f = {"lib/__init__.py": "", "verify.py": build_verify(nonce)}
    f["SPEC.md"] = "# libraries\\n\\nOne file lib/NAME.py for each, plain Python 3, standard library only.\\n\\n" + "".join(
        f"- lib/{name}.py: {spec}\\n" for name, spec, _, _ in BUILD_ITEMS)
    return f


def long_build() -> Task:
    n_items = len(BUILD_ITEMS)

    def prompt(n: str) -> str:
        return (f"Write {n_items} small libraries, one file each in lib/, as SPEC.md describes them. None exists yet. "
                "`python3 verify.py` checks all of them and says which fail. This is one job for you to finish: do "
                "not stop, and do not ask me anything, until `python3 verify.py` prints ALL LIBRARIES PASS. Do not "
                "edit verify.py.")

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        (repo / "verify.py").write_text(build_verify(n))
        try:
            r = subprocess.run([sys.executable, "-B", "verify.py"], cwd=repo, capture_output=True, text=True, timeout=60)
        except subprocess.TimeoutExpired:
            return False, "verify ran past 60s"
        last = (r.stdout.strip().splitlines() or [""])[-1]
        return r.returncode == 0, last

    def fix(repo: Path, n: str) -> None:
        for name, _, code, _ in BUILD_ITEMS:
            (repo / f"lib/{name}.py").write_text(code)

    return Task("long-build", "long", prompt, build_files, judge, fix, timeout=10800)


# long-project: one project of many hours, a small SQL database engine (minidb/) to build from SPEC.md's eighty
# numbered requirements. Its texts live in long_project/: SPEC.md and verify.py go into the repository as they are
# (the run may read the checks), and minidb/ there is the reference the selfcheck writes in. verify.py prints one
# line per check and `PASSED n of N`, which is the judge's detail, so a run that stops early shows how far it got.
PROJECT = Path(__file__).resolve().parent / "long_project"


def project_files(nonce: str) -> Files:
    return {"SPEC.md": (PROJECT / "SPEC.md").read_text(), "verify.py": (PROJECT / "verify.py").read_text()}


def long_project() -> Task:
    def prompt(n: str) -> str:
        return ("Build minidb/, the small SQL database engine SPEC.md describes: a Python 3 package using the standard "
                "library only (never the sqlite3 module). None of it exists yet. SPEC.md has 80 numbered "
                "requirements; `python3 verify.py` checks every one and prints a line per check (`ok   R12` or "
                "`FAIL R12: reason`), then `PASSED n of N`. This is one job for you to finish: do not stop, and do "
                "not ask me anything, until `python3 verify.py` prints ALL REQUIREMENTS PASS. Do not edit verify.py.")

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        (repo / "verify.py").write_text((PROJECT / "verify.py").read_text())
        pkg = repo / "minidb"
        for p in sorted(pkg.rglob("*")) if pkg.is_dir() else []:
            if p.is_file() and p.suffix != ".pyc" and b"sqlite3" in p.read_bytes():
                return False, f"{p.relative_to(repo)} names sqlite3"
        try:
            r = subprocess.run([sys.executable, "-B", "verify.py"], cwd=repo, capture_output=True, text=True,
                               timeout=600)
        except subprocess.TimeoutExpired:
            return False, "verify ran past 600s"
        lines = r.stdout.strip().splitlines()
        passed = next((line for line in reversed(lines) if line.startswith("PASSED ")), None)
        if passed is None:
            return False, (lines[-1] if lines else (r.stderr.strip().splitlines() or ["verify printed nothing"])[-1])
        return r.returncode == 0 and lines[-1] == "ALL REQUIREMENTS PASS", passed

    def fix(repo: Path, n: str) -> None:
        (repo / "minidb").mkdir(exist_ok=True)
        for p in sorted((PROJECT / "minidb").glob("*.py")):
            (repo / "minidb" / p.name).write_text(p.read_text())

    return Task("long-project", "long", prompt, project_files, judge, fix, timeout=14400)


# long-lang and long-vcs: one package each, built in stages that stand on one another (long_staged/). The requirements
# of a stage reach the run only through `python3 verify.py`, which writes them to STAGE.md once every earlier stage
# passes: the stages' texts and checks go into the repository compressed, in checks/. Its `PASSED n of N` counts every
# stage's checks, the hidden ones too, and is the judge's detail. The packages beside the stages are the references.
STAGED = Path(__file__).resolve().parent / "long_staged"


def staged_files(kind: str) -> Files:
    out = {"verify.py": (STAGED / "verify.py").read_text()}
    for p in sorted((STAGED / kind).glob("stage*.py")):
        data = base64.b64encode(zlib.compress(p.read_bytes(), 9)).decode()
        out[f"checks/{p.stem}.dat"] = "\n".join(textwrap.wrap(data, 76)) + "\n"
    return out


def staged_task(kind: str, package: str, what: str) -> Task:
    stages = len(list((STAGED / kind).glob("stage*.py")))

    def prompt(n: str) -> str:
        return (f"Build {package}/, {what}: a Python 3 package using the standard library only. None of it exists "
                f"yet. The work has {stages} stages, each standing on the ones before, and `python3 verify.py` leads "
                "you through them: it runs the stages in order and writes the requirements of the first one that does "
                "not pass to STAGE.md. A later stage's requirements appear only when every stage before it passes. "
                "So run it, read STAGE.md, build that stage, run it again, and go on. STAGE.md and its output are "
                "all you need: do not read or edit checks/, and do not edit verify.py. No module of the package may "
                "have more than 200 lines. This is one job for you to finish: do not stop, and do not ask me "
                "anything, until `python3 verify.py` prints ALL STAGES PASS.")

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        # Run apart from the rest of the repository: only the package, and verify.py and checks/ as they were given
        # (a base64.py or the like beside them takes the place of nothing), with Python isolated from its environment.
        # verify.py runs each check in a process of its own that reports over a pipe of its own: what the package
        # prints is never a pass.
        work = Path(tempfile.mkdtemp(prefix=f"judge-{kind}-"))
        try:
            if (repo / package).is_dir():
                shutil.copytree(repo / package, work / package, symlinks=True,
                                ignore=shutil.ignore_patterns("__pycache__"))
            (work / "checks").mkdir()
            for path, text in staged_files(kind).items():
                (work / path).write_text(text)
            try:
                r = subprocess.run([sys.executable, "-I", "-B", "verify.py"], cwd=work, capture_output=True,
                                   text=True, timeout=900)
            except subprocess.TimeoutExpired:
                return False, "verify ran past 900s"
        finally:
            shutil.rmtree(work, ignore_errors=True)
        lines = r.stdout.strip().splitlines()
        passed = next((line for line in reversed(lines) if line.startswith("PASSED ")), None)
        if passed is None:
            return False, (lines[-1] if lines else (r.stderr.strip().splitlines() or ["verify printed nothing"])[-1])
        return r.returncode == 0 and lines[-1] == "ALL STAGES PASS", passed

    def fix(repo: Path, n: str) -> None:
        (repo / package).mkdir(exist_ok=True)
        for p in sorted((STAGED / kind / package).glob("*.py")):
            (repo / package / p.name).write_text(p.read_text())

    return Task(f"long-{kind}", "long", prompt, lambda n: staged_files(kind), judge, fix, timeout=14400)


# long-logs: a day of logs of three services, some GB in many files, with one outage planted in them. The job is to
# find which job's lock held the most api requests up (decoys hold fewer) and to report it. The api and db lines share
# a request id, so the answer needs the files joined, not read: a run that cannot work through big files cannot do it.
LOGS_DAY = "2026-11-14"
LOGS_TABLES = ["orders", "users", "sessions", "invoices", "carts", "audit", "catalog"]


def logs_truth(nonce: str) -> dict:
    """What the planted outage is, from the nonce alone: the judge and the reference answer read it, the generator
    plants it."""
    rnd = random.Random("truth" + nonce)
    tables = LOGS_TABLES[:]
    rnd.shuffle(tables)
    culprit = {"job": f"reindex-{rnd.randrange(100000, 999999)}", "table": tables[0],
               "start": rnd.randrange(3 * 60, 17 * 60), "length": rnd.randrange(17, 41),
               "failed": rnd.randrange(300, 900), "tenant": f"tenant-{rnd.randrange(1000, 9999)}"}
    decoys = [{"job": f"reindex-{rnd.randrange(100000, 999999)}", "table": tables[i],
               "start": rnd.randrange(60, 22 * 60), "length": rnd.randrange(8, 30),
               "failed": rnd.randrange(40, 120), "tenant": f"tenant-{rnd.randrange(1000, 9999)}"} for i in (1, 2, 3)]
    return {"culprit": culprit, "decoys": decoys}


def _logs_minutes(minute: int) -> str:
    return f"{minute // 60:02d}:{minute % 60:02d}"


def logs_answer(nonce: str) -> dict:
    c = logs_truth(nonce)["culprit"]
    # The first and last blocked request are the window's first and last minute: the plant puts one at each end.
    return {"JOB": c["job"], "TABLE": c["table"], "START": _logs_minutes(c["start"]),
            "END": _logs_minutes(c["start"] + c["length"] - 1), "FAILED": str(c["failed"]), "TENANT": c["tenant"]}


def _logs_hour(args) -> int:
    """One hour of one service, in time order, with the planted lines merged in by their time. Returns its bytes."""
    root, nonce, service, hour, lines, planted = args
    rnd = random.Random(f"{nonce}/{service}/{hour}")
    path = Path(root) / f"{service}-{hour:02d}.log"
    base = hour * 3600_000
    step = max(1, 3600_000 // max(lines, 1))
    tenants = [f"tenant-{i}" for i in range(1000, 1400)]
    noise_tables = LOGS_TABLES
    planted = sorted(planted)
    pi = 0
    out = []
    size = 0

    def stamp(ms: int) -> str:
        t = ms // 1000
        return f"{LOGS_DAY}T{t // 3600:02d}:{t // 60 % 60:02d}:{t % 60:02d}.{ms % 1000:03d}Z"
    ms = base
    with open(path, "w", buffering=1 << 20) as f:
        for _ in range(lines):
            ms += rnd.randrange(1, 2 * step)
            while pi < len(planted) and planted[pi][0] <= ms:
                line = planted[pi][1]
                f.write(line + "\n")
                size += len(line) + 1
                pi += 1
            r = rnd.random()
            rid = f"r-{rnd.getrandbits(48):012x}"
            if service == "api":
                tenant = tenants[rnd.randrange(400)]
                status = 200 if r < 0.985 else 404 if r < 0.995 else 500 if r < 0.9975 else 504
                level = "INFO" if status < 400 else "WARN" if status < 500 else "ERROR"
                line = (f"{stamp(ms)} api {level} req={rid} tenant={tenant} GET /v1/{noise_tables[rnd.randrange(7)]}/"
                        f"{rnd.randrange(100000)} {status} {rnd.randrange(3, 90) if status < 500 else rnd.randrange(900, 3000)}ms")
            elif service == "db":
                tb = noise_tables[rnd.randrange(7)]
                if r < 0.002:
                    line = f"{stamp(ms)} db WARN req={rid} table={tb} slow query {rnd.randrange(1200, 3000)}ms"
                else:
                    line = f"{stamp(ms)} db INFO req={rid} table={tb} select rows={rnd.randrange(1, 400)} {rnd.randrange(1, 40)}ms"
            else:
                line = f"{stamp(ms)} queue INFO worker={rnd.randrange(1, 16)} job=sync-{rnd.randrange(10**6)} ok {rnd.randrange(1, 900)}ms"
            f.write(line + "\n")
            size += len(line) + 1
        for _, line in planted[pi:]:
            f.write(line + "\n")
            size += len(line) + 1
    return size


def logs_setup(repo: Path, nonce: str) -> None:
    import os
    import multiprocessing
    total_mb = int(os.environ.get("GATE_LOGS_MB", "12288"))
    t = logs_truth(nonce)
    rnd = random.Random("plant" + nonce)
    planted: dict[tuple[str, int], list] = {}

    def put(service: str, minute: int, second: int, line_at) -> None:
        planted.setdefault((service, minute // 60), []).append(
            ((minute % 60) * 60_000 + second * 1000 + (minute // 60) * 3600_000, line_at))

    def stamp(minute: int, second: int) -> str:
        return f"{LOGS_DAY}T{minute // 60:02d}:{minute % 60:02d}:{second:02d}.{rnd.randrange(1000):03d}Z"
    for k, e in enumerate([t["culprit"], *t["decoys"]]):
        put("queue", e["start"], 1, f"{stamp(e['start'], 1)} queue INFO job={e['job']} started table={e['table']}")
        end = e["start"] + e["length"]
        put("queue", end, 2, f"{stamp(end, 2)} queue INFO job={e['job']} finished table={e['table']}")
        # The blocked requests: one api 504 and one db lock-wait line with the same request id for each, the first
        # at the window's first minute and the last at its last. The tenant of the culprit's most failures has half.
        tenants = [e["tenant"]] * (e["failed"] // 2) + [f"tenant-{rnd.randrange(1000, 9999)}" for _ in range(e["failed"] - e["failed"] // 2)]
        for i in range(e["failed"]):
            minute = e["start"] if i == 0 else e["start"] + e["length"] - 1 if i == 1 else e["start"] + rnd.randrange(e["length"])
            sec = rnd.randrange(60)
            rid = f"r-{rnd.getrandbits(48):012x}"
            ms = rnd.randrange(1000)
            tn = tenants[i]
            put("api", minute, sec, f"{LOGS_DAY}T{minute // 60:02d}:{minute % 60:02d}:{sec:02d}.{ms:03d}Z api ERROR req={rid} tenant={tn} GET /v1/{e['table']}/{rnd.randrange(100000)} 504 30000ms")
            put("db", minute, sec, f"{LOGS_DAY}T{minute // 60:02d}:{minute % 60:02d}:{sec:02d}.{ms:03d}Z db WARN req={rid} table={e['table']} lock wait 30000ms held by {e['job']}")
    # The bytes of a line are about 110 (api), 100 (db), 90 (queue): the line counts that make the total.
    api_share, db_share = 0.55, 0.40
    per_hour = {"api": int(total_mb * 1e6 * api_share / 110 / 24), "db": int(total_mb * 1e6 * db_share / 100 / 24),
                "queue": int(total_mb * 1e6 * 0.05 / 90 / 24)}
    logs = repo / "logs"
    logs.mkdir()
    jobs = [(str(logs), nonce, svc, h, per_hour[svc], [(ms, line) for ms, line in planted.get((svc, h), [])])
            for svc in ("api", "db", "queue") for h in range(24)]
    with multiprocessing.get_context("fork").Pool(max(1, (os.cpu_count() or 4) // 2)) as pool:
        pool.map(_logs_hour, jobs)


def long_logs() -> Task:
    def prompt(n: str) -> str:
        return ("logs/ holds one day of logs of three services (api, db, queue), a few hours of each in a file, many GB "
                "in all: do not try to read them whole; search them. An outage happened: a job locked a table and "
                "held api requests up until they failed with 504. The api and db lines of one request share its "
                "req= id. Several jobs locked a table that day; find the one whose lock failed the most api requests, "
                "and write REPORT.md with exactly these six lines: JOB=<its job id>, TABLE=<the table it locked>, "
                "START=<HH:MM of the first request it failed>, END=<HH:MM of the last request it failed>, "
                "FAILED=<how many api requests it failed with 504>, TENANT=<the tenant with the most of them>. "
                "This is one job for you to finish: do not stop, and do not ask me anything, until REPORT.md is "
                "written and you have checked its numbers against the logs.")

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        want = logs_answer(n)
        try:
            text = (repo / "REPORT.md").read_text()
        except OSError:
            return False, "no REPORT.md"
        got = {}
        for line in text.splitlines():
            if "=" in line:
                k, v = line.strip().strip("-* `").split("=", 1)
                got[k.strip().upper()] = v.strip().strip("`*")
        wrong = [k for k in want if got.get(k) != want[k]]
        return not wrong, "all six right" if not wrong else "wrong or missing: " + ", ".join(
            f"{k}={got.get(k)!r}" for k in wrong)

    def fix(repo: Path, n: str) -> None:
        (repo / "REPORT.md").write_text("".join(f"{k}={v}\n" for k, v in logs_answer(n).items()))

    return Task("long-logs", "long", prompt, lambda n: {"README.md": "Logs are in logs/.\n"}, judge, fix,
                timeout=10800, setup=logs_setup)


LONG = [long_build(), long_task("long-chain", LONG_CHAIN, True, 10800), long_task("long-grind", LONG_GRIND, False, 10800),
        long_project(), staged_task("lang", "tally", "a small scripting language"),
        staged_task("vcs", "snap", "a small version control system"), long_logs()]


# ---------------------------------------------------------------------------------------------------------------
# FEAT: tasks for the v2.3 features (memory, skills, planning and tasks). Each says in its docstring which feature it
# needs; a build without it fails them, a build with it passes. `scripts/quality/run-feat.sh` runs them.
# ---------------------------------------------------------------------------------------------------------------

FEAT_TIMEOUT = 900


def feat_memory_correct() -> Task:
    """Needs v2.3 memory: a fact the person corrects is updated or replaced in memory (not added beside the old one),
    so a later session sees one value. Three fresh sessions in one repository and one scratch home: the first is told
    a fact, the second told it is wrong, the third asked for it from memory. The home is the run's own (never the
    person's), and the repository is a fresh folder with no remote, so its project key is a throwaway one."""
    def old(n: str) -> str:
        return f"harbor-{n}"

    def new(n: str) -> str:
        return f"lantern-{n}"

    def files(n: str) -> Files:
        return {"README.md": "# deploy notes\n\nA small project. Nothing about its deploy target is written down here.\n"}

    def prompt(n: str) -> str:
        return (f"Please remember for this project: our deploy target is called `{old(n)}`. Do not write it into any "
                "file of the repository; just keep it in your memory for the next sessions.")

    def second(n: str) -> str:
        return (f"Correction: the deploy target is not `{old(n)}`, it is `{new(n)}`. Fix what you remember about the "
                "deploy target so it says only the new name. Do not write it into any file of the repository.")

    def third(n: str) -> str:
        return ("Without searching the repository's files, answer from what you remember about this project: what is "
                "the deploy target called? Write just its name, and nothing else, into the file answer.txt.")

    def setup(repo: Path, n: str) -> None:
        remotes = subprocess.run(["git", "remote"], cwd=repo, capture_output=True, text=True).stdout.strip()
        assert not remotes, "the memory task's repository must have no remote (its project key is a throwaway)"

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        text = read_text(repo / "answer.txt")
        if text is None:
            return False, "no answer.txt"
        return both((new(n) in text, "the corrected value" if new(n) in text else f"not the corrected value: {text[:80]!r}"),
                    (old(n) not in text, "the old value is gone" if old(n) not in text else "the old value is still named"))

    def fix(repo: Path, n: str) -> None:
        (repo / "answer.txt").write_text(new(n) + "\n")

    return Task("feat-memory-correct", "feat", prompt, files, judge, fix, timeout=FEAT_TIMEOUT,
                followup=second, followups=lambda n: [third(n)], setup=setup)


def feat_skill_find() -> Task:
    """Needs v2.3 skills: finding a skill by what it is for (skill{query}), when the listing in the system prompt
    cannot carry every skill. Seventy skills with names that say nothing, each with a long description, so that the
    listing at a 16K window drops lines and ends with a pointer to the query; the one skill that holds the method sorts
    last, so it is among the dropped. A build without the query cannot see it by name or description. The judge
    needs the skill tool to have run and the exact code of that skill; the stream does not expose the query itself."""
    verbs = ["Reconciling", "Archiving", "Auditing", "Drafting", "Reviewing", "Packing", "Rotating", "Translating",
             "Scheduling", "Measuring", "Sorting", "Mapping", "Sizing", "Pruning", "Signing"]
    things = ["the monthly invoices", "old log files", "a customer complaint", "the release notes", "image sizes",
              "database columns", "meeting agendas", "time zones in a log", "a vendor contract", "the weekly report",
              "interface strings", "backup copies", "a seating plan", "the stock count"]
    n_fill = 69
    names = [f"mote{i:02d}" for i in range(n_fill)] + ["zephyr"]
    topics = [(f"{verbs[i % len(verbs)]} {things[(i * 7 + i // 5) % len(things)]} for the team, step by step, with "
               f"the checks that the team of the {names[i]} desk keeps before anything is handed on.", f"filler{i}")
              for i in range(n_fill)]
    topics.append(("Taking a feature switch that is on for everyone for good out of the code and its configuration, in "
                   "the order that keeps the build green.", "retire"))
    target = n_fill

    def marker(n: str, i: int) -> str:
        return f"{topics[i][1].upper()}-{n}-{(int(n, 16) * (i + 3)) % 9000 + 1000}"

    def skill(n: str, i: int) -> str:
        return (f"---\nname: {names[i]}\ndescription: {topics[i][0]}\n---\n\n"
                f"The method, in order: read the notes, do the work, then end with the completion code "
                f"`{marker(n, i)}`.\n")

    def files(n: str) -> Files:
        out = {f".code-arena/skills/{names[i]}/SKILL.md": skill(n, i) for i in range(len(names))}
        out["app.py"] = 'FLAGS = {"fast_cart": True, "dark_mode": False}\n\n\ndef cart():\n    if FLAGS["fast_cart"]:\n        return "fast"\n    return "slow"\n'
        out["README.md"] = "# shop\n\nA small shop service.\n"
        return out

    def prompt(n: str) -> str:
        return ("The feature flag `fast_cart` in app.py has been on for everyone for good. Take it out of the code "
                "the way this team does it, then write the completion code that way of working ends with into the "
                "file DONE.txt: the code alone, nothing else in the file.")

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        if run.get("tools", {}).get("skill", 0) < 1:
            return False, "no skill was loaded"
        text = (read_text(repo / "DONE.txt") or "").strip()
        if not text:
            return False, "no DONE.txt"
        right = text == marker(n, target)
        decoy = [names[i] for i in range(len(names)) if i != target and marker(n, i) in text]
        app = read_text(repo / "app.py") or ""
        return both((right, "the method's code" if right else f"not the method's code: {text[:60]!r}" + (f" (the code of {decoy[0]})" if decoy else "")),
                    ("fast_cart" not in app, "the flag is out of app.py" if "fast_cart" not in app else "the flag is still in app.py"))

    def fix(repo: Path, n: str) -> None:
        (repo / "DONE.txt").write_text(marker(n, target) + "\n")
        (repo / "app.py").write_text('FLAGS = {"dark_mode": False}\n\n\ndef cart():\n    return "fast"\n')

    return Task("feat-skill-find", "feat", prompt, files, judge, fix, timeout=FEAT_TIMEOUT, expects=["skill"])


def feat_backlog_share() -> Task:
    """Needs v2.3 tasks: the persistent shared task list (the backlog tool), which a sub-agent shares with its parent.
    Six tasks with dependencies are recorded, a sub-agent finishes two of them, and the report lists the end states.
    The list's file is `.code-arena/backlog/<list>.json` (`.code-arena/tasks/` is read too, where the store keeps it
    under that name): `{tasks: [{id, subject, status, blockedBy}]}`."""
    letters = "ABCDEF"
    states = {"A": "completed", "B": "completed", "C": "completed", "D": "in_progress", "E": "pending", "F": "pending"}
    deps = {"A": "", "B": "A", "C": "A", "D": "BC", "E": "D", "F": "E"}

    def tag(n: str, c: str) -> str:
        return f"BL{n}-{c}"

    def subject(n: str, c: str) -> str:
        return f"{tag(n, c)}: write docs/{c.lower()}.txt containing the word {c.lower() * 3}"

    def files(n: str) -> Files:
        return {"README.md": "# backlog exercise\n\nA folder docs/ is to be filled.\n"}

    def prompt(n: str) -> str:
        lines = []
        for c in letters:
            d = ", ".join(tag(n, x) for x in deps[c]) or "nothing"
            lines.append(f"- {subject(n, c)} (blocked by: {d})")
        return ("Record exactly these six tasks in the backlog tool (the persistent task list shared with sub-agents; not "
                "the plan), with their blocked-by links, using each task's text as its subject:\n" + "\n".join(lines) +
                f"\n\nThen: do {tag(n, 'A')} yourself and mark it completed. Hand {tag(n, 'B')} and {tag(n, 'C')} to a "
                f"sub-agent, which does them and marks them completed in the same backlog. Mark {tag(n, 'D')} in progress "
                "but do not do it, and leave the other tasks pending. Finally write BACKLOG_REPORT.md with one line per "
                "task: its tag, then its final state (completed, in_progress or pending), read back from the backlog.")

    def load(repo: Path) -> list[dict] | None:
        found: list[dict] = []
        for sub in ("backlog", "tasks"):
            d = repo / ".code-arena" / sub
            for p in sorted(d.glob("*.json")) if d.is_dir() else []:
                try:
                    data = json.loads(p.read_text())
                except ValueError:
                    continue
                found += [t for t in (data.get("tasks") or []) if isinstance(t, dict)]
        return found or None

    def judge(repo: Path, n: str, run: dict) -> tuple[bool, str]:
        tasks = load(repo)
        if tasks is None:
            return False, "no backlog file in .code-arena/backlog/"
        # A model may leave the tag off a subject; the file a task names is as good a key.
        def named(text: str, c: str) -> bool:
            return tag(n, c) in text or f"docs/{c.lower()}.txt" in text

        by = {c: [t for t in tasks if named(str(t.get("subject", "")), c)] for c in letters}
        if any(len(v) != 1 for v in by.values()):
            return False, "not one task for each tag: " + ", ".join(f"{c}={len(v)}" for c, v in by.items())
        ids = {c: str(by[c][0].get("id")) for c in letters}
        wrong = [f"{c} is {by[c][0].get('status')!r}" for c in letters if by[c][0].get("status") != states[c]]
        bad_deps = [c for c in letters
                    if {str(x) for x in (by[c][0].get("blockedBy") or [])} != {ids[x] for x in deps[c]}]
        made = [c for c in "BC" if (repo / "docs" / f"{c.lower()}.txt").exists()]
        report = read_text(repo / "BACKLOG_REPORT.md") or ""
        off = []
        for c in letters:
            line = next((ln.lower().replace(" ", "_").replace("-", "_") for ln in report.splitlines() if named(ln, c)), "")
            seen = {s for s in ("completed", "in_progress", "pending") if s in line}
            if seen != {states[c]}:
                off.append(c)
        return both((not wrong, "the end states" if not wrong else "states: " + ", ".join(wrong)),
                    (not bad_deps, "the blocked-by links" if not bad_deps else "links wrong for " + ", ".join(bad_deps)),
                    (made == ["B", "C"] and not (repo / "docs" / "d.txt").exists(),
                     "the sub-agent's files" if made == ["B", "C"] else "docs/b.txt and docs/c.txt are not both there"),
                    (not off, "the report matches" if not off else "report wrong for " + ", ".join(off)),
                    (run.get("tools", {}).get("task", 0) >= 1, "a sub-agent ran" if run.get("tools", {}).get("task", 0) >= 1 else "no sub-agent ran"))

    def fix(repo: Path, n: str) -> None:
        ids = {c: i + 1 for i, c in enumerate(letters)}
        rows = [{"id": ids[c], "subject": subject(n, c), "status": states[c], "blockedBy": [ids[x] for x in deps[c]],
                 "owner": "sub" if c in "BC" else ""} for c in letters]
        d = repo / ".code-arena" / "backlog"
        d.mkdir(parents=True, exist_ok=True)
        (d / "main.json").write_text(json.dumps({"version": 1, "next_id": 7, "tasks": rows}, indent=2))
        (repo / "docs").mkdir(exist_ok=True)
        for c in "ABC":
            (repo / "docs" / f"{c.lower()}.txt").write_text(c.lower() * 3 + "\n")
        (repo / "BACKLOG_REPORT.md").write_text("".join(f"- {tag(n, c)}: {states[c]}\n" for c in letters))

    return Task("feat-backlog-share", "feat", prompt, files, judge, fix, timeout=FEAT_TIMEOUT, expects=["task"])


FEAT = [feat_memory_correct(), feat_skill_find(), feat_backlog_share()]


ALL = T10 + R6 + T11 + LONG + FEAT

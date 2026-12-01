"""The quality gate's tasks: T10 (ten small bug fixes) and R6 (six context-retention tasks).

Each task is a `Task`: the files of its repository (made fresh for every run, from a per-run `nonce`), the prompt,
the judge that says pass or fail once the run has ended, and a reference fix (`fix`) that `gate.py selfcheck` applies
to prove the judge fails on the repository as made and passes once the bug is fixed.

The judges never trust the repository's own tests: they write the pristine test files back before they run them.
"""

from __future__ import annotations

import random
import re
import subprocess
import sys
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

ALL = T10 + R6

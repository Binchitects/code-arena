TITLE = "line diffs"
SPEC = r'''
- `snap.diff.unified(a_text, b_text, a_name="a", b_name="b", context=3)` -> the unified diff. Equal texts: "".
  Else `--- a_name\n+++ b_name\n`, then hunks `@@ -S,C +S,C @@\n` (both counts always written; S is the first line,
  from 1; with a count of 0, the number of lines before the hunk) with lines prefixed ` `, `-`, `+`; in a changed
  run all `-` lines come before the `+` lines. A last line without a newline is written with one added, and after it
  the line `\ No newline at end of file`. Changes parted by at most 2*context equal lines share a hunk.
  The diff is a shortest one: as few `-` and `+` lines as can be. It handles files of thousands of lines quickly.
- `repo.diff()` compares the index with the files (tracked files only), `repo.diff(staged=True)` the last commit
  with the index, `repo.diff(a, b)` two revisions. The files that differ, sorted by path, each with names `a/P` and
  `b/P`, or `/dev/null` for the side that lacks it; the results joined.
'''

import os
import random


def unified(*a, **k):
    from snap.diff import unified as u
    return u(*a, **k)


def patch(a, diff):
    """Applies a unified diff, checking every context line, the headers' counts and positions."""
    old = a.splitlines(True)
    text = diff.replace("\n\\ No newline at end of file", "\x00")
    rows = [x.replace("\x00\n", "") for x in text.splitlines(True)]
    out, at, i = [], 0, 2
    while i < len(rows):
        head = rows[i].split()
        assert head[0] == "@@" and head[3] == "@@", "bad hunk line %r" % rows[i]
        (s, c), (ns, nc) = [map(int, head[k][1:].split(",")) for k in (1, 2)]
        start = s - 1 if c else s
        out += old[at:start]
        at = start
        eq(len(out), ns - 1 if nc else ns, "new start of %r" % rows[i])
        i += 1
        got_old = got_new = 0
        while got_old < c or got_new < nc:
            tag, line = rows[i][0], rows[i][1:]
            if tag in " -":
                eq(old[at], line, "line %d of the old text" % (at + 1))
                at += 1
                got_old += 1
            if tag in " +":
                out.append(line)
                got_new += 1
            i += 1
        eq((got_old, got_new), (c, nc), "counts")
    return "".join(out + old[at:])


def shortest(a, b):
    a, b = a.splitlines(True), b.splitlines(True)
    row = [0] * (len(b) + 1)
    for x in a:
        prev = 0
        for j, y in enumerate(b, 1):
            prev, row[j] = row[j], prev + 1 if x == y else max(row[j], row[j - 1])
    return len(a) + len(b) - 2 * row[-1]


@check
def exact_forms():
    eq(unified("x\n", "x\n"), "")
    eq(unified("a\nb\nc\n", "a\nB\nc\n", "old", "new"), "--- old\n+++ new\n@@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n")
    eq(unified("", "a\nb\n"), "--- a\n+++ b\n@@ -0,0 +1,2 @@\n+a\n+b\n")
    eq(unified("a\n", ""), "--- a\n+++ b\n@@ -1,1 +0,0 @@\n-a\n")
    eq(unified("a\nb", "a\nc"), "--- a\n+++ b\n@@ -1,2 +1,2 @@\n a\n-b\n\\ No newline at end of file\n"
                                "+c\n\\ No newline at end of file\n")


@check
def hunks():
    a = "".join("%d\n" % i for i in range(1, 31))
    near = a.replace("5\n", "five\n", 1).replace("12\n", "twelve\n")
    far = a.replace("5\n", "five\n", 1).replace("13\n", "thirteen\n")
    eq(unified(a, near).count("@@ -"), 1)
    eq(unified(a, far).count("@@ -"), 2)
    assert "@@ -2,7 +2,7 @@\n" in unified(a, far), unified(a, far)
    eq(unified(a, far, context=0).count("@@ -"), 2)


@check
def random_texts_apply_and_are_shortest():
    rng = random.Random(4)
    for _ in range(300):
        a, b = ["".join(rng.choice("abcd") + "\n" for _ in range(rng.randrange(25))) for _ in range(2)]
        if rng.random() < 0.2:
            a = a[:-1]
        d = unified(a, b, context=rng.randrange(4))
        eq(patch(a, d) if d else a, b, "%r -> %r" % (a, b))
        rows = d.split("\n")[2:]
        eq(sum(x[:1] in ("-", "+") for x in rows), shortest(a, b), "size for %r -> %r" % (a, b))


@check
def long_files():
    rng = random.Random(5)
    a = "".join("line %d %d\n" % (i, rng.randrange(9)) for i in range(20000))
    b = a.replace("line 77 ", "LINE 77 ").replace("line 15000 ", "LINE 15000 ")
    d = unified(a, b)
    eq(patch(a, d), b)
    eq(len(d.split("\n")), 2 + 2 * 9 + 1)


@check
def repository_diffs():
    from snap import Repo

    def put(p, t):
        with open(p, "w") as f:
            f.write(t)
    r = Repo.init(".")
    put("a", "1\n")
    put("b", "2\n")
    r.add(".")
    r.commit("one", time=1)
    put("a", "one\n")
    put("new", "n\n")
    want = "--- a/a\n+++ b/a\n@@ -1,1 +1,1 @@\n-1\n+one\n"
    eq((r.diff(), r.diff(staged=True)), (want, ""))
    r.add("a", "new")
    r.remove("b")
    staged = want + "--- a/b\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-2\n--- /dev/null\n+++ b/new\n@@ -0,0 +1,1 @@\n+n\n"
    eq((r.diff(), r.diff(staged=True)), ("", staged))
    r.commit("two", time=2)
    eq(r.diff("HEAD~1", "HEAD"), staged)

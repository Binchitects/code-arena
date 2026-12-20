TITLE = "merging"
SPEC = r'''
- `snap.merge.merge3(base, ours, theirs, ours_label="ours", theirs_label="theirs")` -> `(text, conflicted)`. Take
  the changes base->ours and base->theirs as ranges of base lines replaced. Changes whose ranges overlap or touch
  form one region (two insertions at one place touch). A region changed by one side takes it; by both the same way,
  takes it once; otherwise it is a conflict, written `<<<<<<< ours_label\n`, our lines of the region, `=======\n`,
  their lines, `>>>>>>> theirs_label\n` (a missing final newline inside a conflict is added).
- `repo.merge_base(a, b)` -> the common ancestor no other common ancestor descends from (the latest of them).
- `repo.merge(rev, author="anon", time=None)` -> `{"result", "conflicts", "oid"}` with result "up-to-date" (rev
  already in HEAD), "fast-forward", "merged" (a commit with parents [HEAD, rev], message `Merge REV`) or "conflict"
  (oid None). Files are merged path by path; changed on both sides is merged by merge3 with labels `HEAD` and REV;
  changed on one side and deleted on the other is a conflict that keeps the changed file. Needs a clean repository
  (`uncommitted changes`).
- While conflicted: the files hold the markers, the paths are in `status()["conflicts"]` and in no other list,
  `commit` raises `unresolved conflicts`. `add` (or `remove`) resolves a path; `commit` then makes the merge commit
  with both parents (also when the result equals HEAD's files). `repo.merge_abort()` puts HEAD's files back
  (`no merge in progress`).
'''

import os


def put(path, text):
    with open(path, "w") as f:
        f.write(text)


def get(path):
    with open(path) as f:
        return f.read()


def m3(*a, **k):
    from snap.merge import merge3
    return merge3(*a, **k)


BASE = "".join("l%d\n" % i for i in range(10))


def save(r, message, time, **files):
    for name, text in files.items():
        if text is None:
            r.remove(name)
        else:
            put(name, text)
            r.add(name)
    return r.commit(message, "t", time)


def diverged(ours, theirs):
    from snap import Repo
    r = Repo.init(".")
    save(r, "base", 1, f=BASE, g="g\n")
    r.branch("other")
    r.checkout("other")
    t = save(r, "theirs", 2, **theirs)
    r.checkout("main")
    o = save(r, "ours", 3, **ours)
    return r, o, t


@check
def three_way_lines():
    eq(m3(BASE, BASE.replace("l1\n", "one\n"), BASE.replace("l8\n", "eight\n")),
       (BASE.replace("l1\n", "one\n").replace("l8\n", "eight\n"), False))
    same = BASE.replace("l4\n", "x\n")
    eq(m3(BASE, same, same), (same, False))
    eq(m3(BASE, BASE, ""), ("", False))
    eq(m3("a\nb\nc\n", "a\nX\nc\n", "a\nY\nc\n"), ("a\n<<<<<<< ours\nX\n=======\nY\n>>>>>>> theirs\nc\n", True))


@check
def touching_changes_conflict():
    eq(m3("a\nb\n", "A\nb\n", "a\nB\n"), ("<<<<<<< ours\nA\nb\n=======\na\nB\n>>>>>>> theirs\n", True))
    eq(m3("a\n", "a\nx\n", "a\ny", "me", "you"), ("a\n<<<<<<< me\nx\n=======\ny\n>>>>>>> you\n", True))
    eq(m3("a\nb\nc\n", "A\nb\nc\n", "a\nb\nC\n"), ("A\nb\nC\n", False))


@check
def fast_forward_and_up_to_date():
    from snap import Repo
    r = Repo.init(".")
    a = save(r, "one", 1, f="1\n")
    r.branch("dev")
    r.checkout("dev")
    b = save(r, "two", 2, g="2\n")
    eq(r.merge("main")["result"], "up-to-date")
    r.checkout("main")
    eq(r.merge("dev"), {"result": "fast-forward", "conflicts": [], "oid": b})
    eq((r.head(), get("g"), r.branches()[1], r.merge_base("main", a)), (b, "2\n", "main", a))


@check
def clean_merge():
    r, o, t = diverged({"f": BASE.replace("l1\n", "one\n"), "n": "n\n"}, {"f": BASE.replace("l8\n", "8\n"), "g": None})
    eq(r.merge_base("main", "other"), r.resolve("HEAD~1"))
    got = r.merge("other", time=4)
    c = r.read_commit(got["oid"])
    eq((got["result"], c["parents"], c["message"]), ("merged", [o, t], "Merge other"))
    eq((get("f"), os.path.exists("g")), (BASE.replace("l1\n", "one\n").replace("l8\n", "8\n"), False))
    eq(r.status()["staged"], {})
    eq([x["message"] for x in r.log()], ["Merge other", "ours", "theirs", "base"])


@check
def conflicts():
    from snap import SnapError
    r, o, t = diverged({"f": BASE.replace("l2\n", "ours\n"), "g": None}, {"f": BASE.replace("l2\n", "them\n"),
                                                                       "g": "changed\n"})
    got = r.merge("other")
    eq((got["result"], got["conflicts"], got["oid"]), ("conflict", ["f", "g"], None))
    eq(get("f"), BASE.replace("l2\n", "<<<<<<< HEAD\nours\n=======\nthem\n>>>>>>> other\n"))
    eq(get("g"), "changed\n")
    s = r.status()
    eq((s["conflicts"], s["staged"], s["unstaged"], s["untracked"]), (["f", "g"], {}, {}, []))
    raises(SnapError, "unresolved conflicts", r.commit, "x")
    put("f", "resolved\n")
    r.add("f", "g")
    c = r.read_commit(r.commit("merged by hand", time=9))
    eq((c["parents"], r.status()["conflicts"]), ([o, t], []))


@check
def abort():
    from snap import SnapError
    r, o, _ = diverged({"f": "mine\n"}, {"f": "theirs\n", "h": "h\n"})
    raises(SnapError, "no merge in progress", r.merge_abort)
    r.merge("other")
    raises(SnapError, "uncommitted changes", r.merge, "other")
    r.merge_abort()
    eq((get("f"), os.path.exists("h"), r.head()), ("mine\n", False, o))
    eq(r.status(), {"staged": {}, "unstaged": {}, "untracked": [], "conflicts": []})

TITLE = "cherry-pick, revert, reset and the reflog"
SPEC = r'''
- `repo.cherry_pick(rev, time=None)`: applies the change rev made to its first parent onto HEAD (a three-way merge
  as in merge, labels `HEAD` and `cherry-pick`) and commits it with rev's message and author. Returns
  `{"result": "picked"|"conflict", "conflicts", "oid"}`. A conflict is resolved with add and an ordinary commit
  (one parent). Nothing changed by it: `nothing to commit`.
- `repo.revert(rev, author="anon", time=None)`: the reverse change, message `Revert "FIRST LINE"`, result
  "reverted" or "conflict" (label `revert`). Both need a clean repository.
- `repo.reset(rev, mode="mixed")`: moves the current branch (or detached HEAD) to rev. "soft" leaves index and
  files; "mixed" also sets the index to rev's; "hard" also the tracked files. A merge in progress is forgotten.
  Another mode: `unknown reset mode: M`.
- `repo.reflog()` -> a list, oldest first, of `(old id or None, new id, what)`, one for each operation that changed
  which commit HEAD names; what is "commit", "checkout", "merge", "reset", "cherry-pick" or "revert".
'''

import os


def put(path, text):
    with open(path, "w") as f:
        f.write(text)


def get(path):
    with open(path) as f:
        return f.read()


def save(r, message, time, **files):
    for name, text in files.items():
        put(name, text)
        r.add(name)
    return r.commit(message, "ann", time)


BASE = "".join("l%d\n" % i for i in range(10))


def make():
    from snap import Repo
    r = Repo.init(".")
    save(r, "base", 1, f=BASE)
    return r


@check
def cherry_pick():
    r = make()
    r.branch("dev")
    r.checkout("dev")
    d = save(r, "change one", 2, f=BASE.replace("l1\n", "one\n"), n="n\n")
    r.checkout("main")
    m = save(r, "other", 3, f=BASE.replace("l8\n", "eight\n"))
    got = r.cherry_pick("dev", time=4)
    c = r.read_commit(got["oid"])
    eq((got["result"], c["parents"], c["message"], c["author"]), ("picked", [m], "change one", "ann"))
    eq((get("f"), get("n")), (BASE.replace("l1\n", "one\n").replace("l8\n", "eight\n"), "n\n"))


@check
def cherry_pick_conflict():
    from snap import SnapError
    r = make()
    r.branch("dev")
    r.checkout("dev")
    save(r, "theirs", 2, f=BASE.replace("l1\n", "T\n"))
    r.checkout("main")
    m = save(r, "mine", 3, f=BASE.replace("l1\n", "M\n"))
    eq(r.cherry_pick("dev")["conflicts"], ["f"])
    assert ">>>>>>> cherry-pick\n" in get("f")
    put("f", BASE)
    r.add("f")
    eq(r.read_commit(r.commit("done", time=5))["parents"], [m])
    raises(SnapError, "nothing to commit", r.cherry_pick, "HEAD")


@check
def revert():
    r = make()
    save(r, "bad idea\n\nlong", 2, f=BASE.replace("l1\n", "one\n"), n="n\n")
    save(r, "later", 3, f=BASE.replace("l1\n", "one\n").replace("l8\n", "eight\n"))
    got = r.revert("HEAD~1", time=4)
    eq((got["result"], r.read_commit(got["oid"])["message"]), ("reverted", 'Revert "bad idea"'))
    eq((get("f"), os.path.exists("n")), (BASE.replace("l8\n", "eight\n"), False))


@check
def reset_modes():
    from snap import SnapError
    r = make()
    a = r.head()
    b = save(r, "two", 2, f="2\n", n="n\n")
    raises(SnapError, "unknown reset mode: firm", r.reset, a, "firm")
    r.reset(a, "soft")
    eq((r.head(), r.status()["staged"]), (a, {"f": "modified", "n": "new"}))
    r.reset(a)
    eq((r.status()["staged"], r.status()["unstaged"], r.status()["untracked"]), ({}, {"f": "modified"}, ["n"]))
    r.reset(b, "hard")
    put("f", "dirty\n")
    r.reset(a, "hard")
    eq((r.head(), get("f"), os.path.exists("n"), r.resolve("main")), (a, BASE, False, a))


@check
def reflog():
    r = make()
    a = r.head()
    r.branch("dev")
    r.checkout("dev")
    b = save(r, "two", 2, n="n\n")
    r.checkout("main")
    r.merge("dev")
    r.reset(a, "hard")
    eq(r.reflog(), [(None, a, "commit"), (a, b, "commit"), (b, a, "checkout"), (a, b, "merge"), (b, a, "reset")])
    c = r.cherry_pick(b, time=9)["oid"]
    d = r.revert(c, time=10)["oid"]
    eq(r.reflog()[-2:], [(a, c, "cherry-pick"), (c, d, "revert")])

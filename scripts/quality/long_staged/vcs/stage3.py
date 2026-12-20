TITLE = "commits, branches and checkout"
SPEC = r'''
- `repo.commit(message, author="anon", time=None)` commits the index and returns the commit id. A commit's data is
  `tree T\nparent P\nauthor A\ntime N\n\nMESSAGE\n` (no parent line for the first; N an int, now when not given).
  The index equal to the last commit (or empty with none): `nothing to commit`.
- A new repository is on branch `main`, which appears once it has a commit. `repo.head()` is the current commit id
  or None. `repo.read_commit(id)` -> `{"oid", "tree", "parents": [..], "author", "time", "message"}`.
- `repo.branch(name, rev="HEAD")` makes a branch without moving to it: `branch exists: NAME`, `no commits yet`.
  `repo.branches()` -> `(sorted names, current name or None)`.
- `repo.resolve(rev)` -> commit id, for `HEAD`, a branch name, a full id or a unique prefix of 4 or more hex digits
  (among several objects only commits count), each optionally followed by `~N`, `~` or `^` (first parent).
  `unknown revision: REV` / `ambiguous revision: REV`.
- `repo.log(rev="HEAD")` -> the commit dicts reachable from rev, each before all its parents, the later time first
  among those free to come next. No commits: `[]`.
- `repo.checkout(rev)`: the files and index become that commit's (files it does not have are deleted, folders left
  empty removed; untracked files stay). A branch name moves onto the branch, anything else detaches HEAD (current
  branch None; a commit then moves HEAD alone). Refused when anything is staged or unstaged: `uncommitted changes`;
  when an untracked file is in the way with other content: `would overwrite untracked file: P`.
'''

import os


def put(path, text):
    os.makedirs(os.path.dirname(path) or ".", exist_ok=True)
    with open(path, "w") as f:
        f.write(text)


def get(path):
    with open(path) as f:
        return f.read()


def make():
    from snap import Repo
    return Repo.init(".")


def save(r, message, time, **files):
    for name, text in files.items():
        put(name.replace("__", "/"), text)
    r.add(".")
    return r.commit(message, "tess", time)


@check
def commit_format():
    r = make()
    eq((r.head(), r.log(), r.branches()), (None, [], ([], "main")))
    a = save(r, "one", 100, a="1")
    b = save(r, "two\n\nmore", 200, a="2")
    want = "tree %s\nparent %s\nauthor tess\ntime 200\n\ntwo\n\nmore\n" % (r.write_tree(), a)
    eq(r.read_object(b), ("commit", want.encode()))
    c = r.read_commit(b)
    eq((c["oid"], c["parents"], c["author"], c["time"], c["message"]), (b, [a], "tess", 200, "two\n\nmore"))


@check
def nothing_to_commit():
    from snap import SnapError
    r = make()
    raises(SnapError, "nothing to commit", r.commit, "x")
    save(r, "one", 100, a="1")
    raises(SnapError, "nothing to commit", r.commit, "x")
    eq(r.status(), {"staged": {}, "unstaged": {}, "untracked": [], "conflicts": []})


@check
def status_against_head():
    r = make()
    save(r, "one", 100, a="1", b="2")
    put("a", "new a")
    put("c", "3")
    r.add("a", "c")
    r.remove("b")
    eq(r.status()["staged"], {"a": "modified", "b": "deleted", "c": "new"})


@check
def revisions():
    from snap import SnapError
    r = make()
    raises(SnapError, "no commits yet", r.branch, "x")
    ids = [save(r, "c%d" % i, 100 + i, a=str(i)) for i in range(5)]
    eq((r.resolve("HEAD"), r.resolve("main~2"), r.resolve("HEAD^^"), r.resolve(ids[1]), r.resolve(ids[2][:9])),
       (ids[4], ids[2], ids[2], ids[1], ids[2]))
    raises(SnapError, "unknown revision: HEAD~9", r.resolve, "HEAD~9")
    raises(SnapError, "unknown revision: nope", r.resolve, "nope")
    eq([c["message"] for c in r.log("HEAD~2")], ["c2", "c1", "c0"])


@check
def branches():
    from snap import SnapError
    r = make()
    a = save(r, "one", 100, a="1")
    r.branch("dev")
    raises(SnapError, "branch exists: dev", r.branch, "dev")
    r.checkout("dev")
    b = save(r, "two", 200, d__f="2")
    eq((r.branches(), r.resolve("main"), r.resolve("dev")), ((["dev", "main"], "dev"), a, b))
    r.checkout("main")
    eq((os.path.exists("d"), r.head()), (False, a))
    r.checkout("dev")
    eq(get("d/f"), "2")


@check
def detached():
    r = make()
    a = save(r, "one", 100, a="1")
    b = save(r, "two", 200, a="2")
    r.checkout("HEAD~1")
    eq((get("a"), r.branches()[1], r.head()), ("1", None, a))
    c = save(r, "side", 300, z="z")
    eq((r.head(), r.resolve("main"), r.read_commit(c)["parents"]), (c, b, [a]))


@check
def checkout_refusals():
    from snap import SnapError
    r = make()
    save(r, "one", 100, a="1")
    r.branch("dev")
    save(r, "two", 200, b="2")
    put("a", "dirty")
    raises(SnapError, "uncommitted changes", r.checkout, "dev")
    put("a", "1")
    r.checkout("dev")
    put("b", "mine")
    raises(SnapError, "would overwrite untracked file: b", r.checkout, "main")
    eq((get("b"), r.branches()[1]), ("mine", "dev"))
    put("b", "2")
    put("u", "kept")
    r.checkout("main")
    eq((get("u"), get("b")), ("kept", "2"))

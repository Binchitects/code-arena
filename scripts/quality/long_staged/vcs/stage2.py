TITLE = "the index, trees and status"
SPEC = r'''
Paths are relative to the repository root, with `/`.
- `repo.add(*paths)` stages files; a folder stages all under it (`.` is everything), never `.snap`. A tracked file
  that is gone is staged as deleted (also when its folder is added). A path that neither exists nor is tracked:
  `no such path: P`.
- `repo.remove(path)` takes a tracked file out of the index and deletes it (and folders left empty). Else
  `not tracked: P`.
- `repo.index()` returns `{path: blob id}`.
- `repo.write_tree()` stores the index as tree objects, one per folder, and returns the top one's id. A tree's data
  is one line per entry, sorted by name (Python's str order): `<mode> <kind> <id>\t<name>\n`, mode `100644` with
  kind `blob`, or `040000` with kind `tree`.
- `.snapignore` at the root: one pattern a line, blank lines and `#` comments skipped. `name/` ignores everything
  under any folder so named; a pattern with a `/` is matched (fnmatch) against the whole path, any other against the
  file name. Ignored files are not added (not even by name) and not listed as untracked; a tracked one stays tracked.
- `repo.status()` returns `{"staged": {path: "new"|"modified"|"deleted"}, "unstaged": {path: "modified"|"deleted"},
  "untracked": [paths, sorted], "conflicts": []}`. staged compares the index with the last commit (none yet:
  everything is new), unstaged compares the files with the index.
'''

import hashlib
import os


def make(**files):
    from snap import Repo
    r = Repo.init(".")
    for name, text in files.items():
        put(name.replace("__", "/"), text)
    return r


def put(path, text):
    os.makedirs(os.path.dirname(path) or ".", exist_ok=True)
    with open(path, "w") as f:
        f.write(text)


def blob(text):
    return hashlib.sha1(b"blob %d\0%s" % (len(text), text.encode())).hexdigest()


@check
def add_files_and_folders():
    r = make(a="1", d__b="2", d__e__c="3")
    r.add("a")
    eq(r.index(), {"a": blob("1")})
    r.add("d")
    eq(sorted(r.index()), ["a", "d/b", "d/e/c"])
    eq(r.read_object(blob("3")), ("blob", b"3"))


@check
def add_everything_and_deletions():
    from snap import SnapError
    r = make(a="1", d__b="2")
    r.add(".")
    os.remove("d/b")
    os.rmdir("d")
    r.add("d")
    eq(sorted(r.index()), ["a"])
    raises(SnapError, "no such path: nope", r.add, "nope")


@check
def remove():
    from snap import SnapError
    r = make(d__e__c="3", d__b="2")
    r.add(".")
    r.remove("d/e/c")
    eq((sorted(r.index()), os.path.exists("d/e"), os.path.exists("d/b")), (["d/b"], False, True))
    raises(SnapError, "not tracked: x", r.remove, "x")


@check
def trees():
    r = make(b="2", a__x="1", c="3")
    r.add(".")
    sub = "100644 blob %s\tx\n" % blob("1")
    sub_id = hashlib.sha1(b"tree %d\0%s" % (len(sub), sub.encode())).hexdigest()
    want = "040000 tree %s\ta\n100644 blob %s\tb\n100644 blob %s\tc\n" % (sub_id, blob("2"), blob("3"))
    eq(r.read_object(r.write_tree()), ("tree", want.encode()))
    eq(r.read_object(sub_id), ("tree", sub.encode()))


@check
def ignore():
    r = make(keep__a="1", build__out="2", x__build__y="3", log__one__tmp="4", n__z="5")
    put("n/q.log", "6")
    put(".snapignore", "# junk\nbuild/\n\n*.log\nlog/one/*\n")
    r.add(".")
    r.add("n/q.log")
    eq(sorted(r.index()), [".snapignore", "keep/a", "n/z"])
    eq(r.status()["untracked"], [])


@check
def status_before_a_commit():
    r = make(a="1", b="2", c="3")
    r.add("a", "b")
    put("a", "changed")
    os.remove("b")
    eq(r.status(), {"staged": {"a": "new", "b": "new"}, "unstaged": {"a": "modified", "b": "deleted"},
                    "untracked": ["c"], "conflicts": []})

TITLE = "remotes and the command line"
SPEC = r'''
A remote is another repository in a folder.
- `Repo.clone(source, target)` -> Repo: target (new or empty, else `target is not empty`) gets every commit of
  source's branches, remembers source as `origin`, has `origin/NAME` for each of its branches, and has source's
  current branch checked out. `resolve("origin/NAME")` works.
- `repo.fetch()` brings new objects and updates `origin/NAME`. Without a remote: `no remote`.
- `repo.push(branch=None)` (default: the current one) sends the branch: "pushed" or "up-to-date". Refused with
  `non-fast-forward` when the remote's branch has commits this one lacks. When the remote has that branch checked
  out, its files and index follow, or, if it is not clean, `remote has uncommitted changes` and nothing changes.
- `repo.pull(author="anon", time=None)` = fetch, then merge `origin/<current branch>`; returns merge's result.

`python -m snap CMD` works on the current folder:
  init | add PATH... | rm PATH | commit -m MSG [--author A] [--time N] (prints the 7-hex id)
  log [REV] (lines `<7 hex> <first line of the message>`)
  status (lines `conflict: P`, `staged: new P`, `unstaged: modified P`, `untracked: P`, in that order; or `clean`)
  branch [NAME] (lists `* current` / `  other`) | checkout REV | diff [--staged] | reset MODE REV | gc
  merge REV, pull (print the result word, then `conflict: P` lines; exit 1 on conflicts)
  clone SRC DST | fetch | push [BRANCH] (prints push's word)
A SnapError: `error: MESSAGE` on stderr, exit 1. Unknown command or missing argument: a usage line on stderr, exit 2.
'''

import os
import subprocess
import sys


def put(path, text):
    os.makedirs(os.path.dirname(path) or ".", exist_ok=True)
    with open(path, "w") as f:
        f.write(text)


def get(path):
    with open(path) as f:
        return f.read()


def save(r, message, time, **files):
    for name, text in files.items():
        put(os.path.join(r.root, name), text)
        r.add(name)
    return r.commit(message, "t", time)


def pair():
    from snap import Repo
    os.mkdir("one")
    a = Repo.init("one")
    save(a, "base", 1, f="1\n")
    return a, Repo.clone("one", "two")


def cli(*args, cwd="."):
    r = subprocess.run([sys.executable, "-B", "-m", "snap", *args], capture_output=True, text=True, timeout=15, cwd=cwd,
                       env={**os.environ, "PYTHONPATH": HERE})
    return r.returncode, r.stdout, r.stderr


@check
def clone():
    from snap import Repo, SnapError
    a, b = pair()
    eq((get("two/f"), b.head(), b.resolve("origin/main"), b.branches()), ("1\n", a.head(), a.head(), (["main"], "main")))
    eq(b.status(), {"staged": {}, "unstaged": {}, "untracked": [], "conflicts": []})
    raises(SnapError, "target is not empty", Repo.clone, "one", "two")
    raises(SnapError, "no remote", a.fetch)


@check
def fetch_and_pull():
    a, b = pair()
    c = save(a, "theirs", 2, g="g\n")
    b.fetch()
    eq((b.resolve("origin/main"), os.path.exists("two/g")), (c, False))
    d = save(b, "mine", 3, h="h\n")
    got = b.pull(time=4)
    eq((got["result"], b.read_commit(got["oid"])["parents"], get("two/g")), ("merged", [d, c], "g\n"))


@check
def push():
    from snap import SnapError
    a, b = pair()
    c = save(b, "mine", 2, f="2\n")
    eq((b.push(), b.push()), ("pushed", "up-to-date"))
    eq((a.head(), get("one/f"), a.status()["staged"], a.status()["unstaged"]), (c, "2\n", {}, {}))
    save(a, "theirs", 3, f="3\n")
    save(b, "mine again", 4, x="x\n")
    raises(SnapError, "non-fast-forward", b.push)
    b.pull(time=5)
    put("one/f", "dirty\n")
    before = a.head()
    raises(SnapError, "remote has uncommitted changes", b.push)
    eq((a.head(), get("one/f")), (before, "dirty\n"))
    b.branch("topic")
    eq(b.push("topic"), "pushed")
    eq(a.resolve("topic"), b.head())


@check
def cli_basic():
    eq(cli("init")[0], 0)
    put("a", "1\n")
    eq(cli("status"), (0, "untracked: a\n", ""))
    cli("add", "a")
    eq(cli("status"), (0, "staged: new a\n", ""))
    code, out, _ = cli("commit", "-m", "first", "--time", "5")
    eq((code, len(out)), (0, 8))
    eq(cli("log"), (0, out[:7] + " first\n", ""))
    eq(cli("status"), (0, "clean\n", ""))
    put("a", "2\n")
    eq(cli("diff"), (0, "--- a/a\n+++ b/a\n@@ -1,1 +1,1 @@\n-1\n+2\n", ""))
    eq(cli("commit", "-m", "x"), (1, "", "error: nothing to commit\n"))
    code, out, err = cli("frobnicate")
    eq((code, out, "usage" in err), (2, "", True))


@check
def cli_branches_and_merge():
    cli("init")

    def step(text, message):
        put("f", text)
        cli("add", "f")
        cli("commit", "-m", message)
    step("1\n", "base")
    cli("branch", "dev")
    eq(cli("branch"), (0, "  dev\n* main\n", ""))
    cli("checkout", "dev")
    step("dev\n", "dev")
    cli("checkout", "main")
    step("main\n", "main")
    eq(cli("merge", "dev"), (1, "conflict\nconflict: f\n", ""))
    eq(cli("status"), (0, "conflict: f\n", ""))
    cli("reset", "hard", "HEAD")
    eq((cli("status")[1], cli("gc")[0], len(cli("log")[1].splitlines())), ("clean\n", 0, 2))


@check
def cli_remotes():
    a, _ = pair()
    eq(cli("clone", "one", "three")[0], 0)
    save(a, "new", 2, g="g\n")
    eq(cli("pull", cwd="three"), (0, "fast-forward\n", ""))
    eq(cli("push", cwd="three"), (0, "up-to-date\n", ""))
    eq(cli("fetch", cwd="one"), (1, "", "error: no remote\n"))

"""python -m snap COMMAND ..., in the current folder."""
import sys

from .errors import SnapError
from .repo import Repo

USAGE = "usage: python -m snap init|add|rm|commit|log|status|branch|checkout|diff|merge|reset|gc|clone|fetch|push|pull"


def options(args, names):
    found = {}
    for name in names:
        if name in args:
            at = args.index(name)
            found[name] = args[at + 1]
            del args[at:at + 2]
    return found


def status(repo):
    s = repo.status()
    out = ["conflict: %s" % p for p in s["conflicts"]]
    for part in ("staged", "unstaged"):
        out += ["%s: %s %s" % (part, s[part][p], p) for p in sorted(s[part])]
    out += ["untracked: %s" % p for p in s["untracked"]]
    return out or ["clean"]


def run(command, args):
    if command == "init":
        Repo.init(".")
        return 0
    if command == "clone":
        Repo.clone(args[0], args[1])
        return 0
    repo = Repo(".")
    if command == "add":
        repo.add(*args)
    elif command == "rm":
        repo.remove(args[0])
    elif command == "commit":
        o = options(args, ["-m", "--author", "--time"])
        print(repo.commit(o["-m"], o.get("--author", "anon"), int(o["--time"]) if "--time" in o else None)[:7])
    elif command == "log":
        for c in repo.log(*args[:1]):
            print(c["oid"][:7], c["message"].split("\n")[0])
    elif command == "status":
        print("\n".join(status(repo)))
    elif command == "branch":
        if args:
            repo.branch(args[0])
        else:
            names, current = repo.branches()
            for n in names:
                print(("* " if n == current else "  ") + n)
    elif command == "checkout":
        repo.checkout(args[0])
    elif command == "diff":
        sys.stdout.write(repo.diff(staged="--staged" in args))
    elif command in ("merge", "pull"):
        r = repo.merge(args[0]) if command == "merge" else repo.pull()
        print(r["result"])
        for p in r["conflicts"]:
            print("conflict: " + p)
        return 1 if r["conflicts"] else 0
    elif command == "reset":
        repo.reset(args[1], args[0])
    elif command == "gc":
        repo.gc()
    elif command == "fetch":
        repo.fetch()
    elif command == "push":
        print(repo.push(*args[:1]))
    else:
        raise IndexError(command)
    return 0


def main(argv):
    try:
        return run(argv[0], list(argv[1:]))
    except SnapError as e:
        print("error: %s" % e, file=sys.stderr)
        return 1
    except (IndexError, KeyError, ValueError):
        print(USAGE, file=sys.stderr)
        return 2


sys.exit(main(sys.argv[1:]))

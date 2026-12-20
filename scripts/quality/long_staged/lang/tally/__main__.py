"""python -m tally run|check|fmt FILE."""
import sys

from .check import check
from .fmt import format
from .interp import run
from .lexer import LexError
from .parser import ParseError
from .values import TallyError


def main(argv):
    if len(argv) != 2 or argv[0] not in ("run", "check", "fmt"):
        print("usage: python -m tally run|check|fmt FILE", file=sys.stderr)
        return 2
    command, path = argv
    try:
        with open(path) as f:
            src = f.read()
    except OSError:
        print("error: cannot read %s" % path, file=sys.stderr)
        return 2
    try:
        if command == "fmt":
            sys.stdout.write(format(src))
        elif command == "check":
            found = check(src)
            for line in found:
                print(line)
            return 1 if found else 0
        else:
            for line in run(src):
                print(line)
    except (LexError, ParseError) as e:
        print("error: %s" % e, file=sys.stderr)
        return 2
    except TallyError as e:
        for line in e.output:
            print(line)
        print("error: %s" % e, file=sys.stderr)
        return 1
    return 0


sys.exit(main(sys.argv[1:]))

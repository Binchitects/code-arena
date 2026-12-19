"""python3 -m minidb [FILE]: runs the statements read from stdin, printing the rows of each SELECT."""

import os
import sys

from minidb import Database, DbError


def fmt(v):
    if v is None:
        return "NULL"
    if isinstance(v, float):
        return repr(v)
    return str(v)


def split(text):
    """(complete statements, the rest): splits on `;` outside string literals, quoted names and comments."""
    out, start, i, n = [], 0, 0, len(text)
    while i < n:
        c = text[i]
        if c in "'\"":
            j = text.find(c, i + 1)
            while j >= 0 and c == "'" and text[j + 1:j + 2] == "'":
                j = text.find(c, j + 2)
            if j < 0:
                break
            i = j + 1
        elif text.startswith("--", i):
            j = text.find("\n", i)
            if j < 0:
                break
            i = j + 1
        elif text.startswith("/*", i):
            j = text.find("*/", i + 2)
            if j < 0:
                break
            i = j + 2
        elif c == ";":
            out.append(text[start:i + 1])
            start = i = i + 1
        else:
            i += 1
    return out, text[start:]


def main(argv):
    path = argv[1] if len(argv) > 1 else None
    status = 0

    def error(msg):
        nonlocal status
        status = 1
        print("Error: " + msg, file=sys.stderr)

    db = Database.load(path) if path and os.path.exists(path) else Database()

    def run(stmt):
        try:
            for row in db.execute(stmt):
                print("\t".join(fmt(v) for v in row))
        except DbError as e:
            error(str(e))

    buf = ""
    for line in sys.stdin:
        if not buf.strip() and line.strip().startswith("."):
            buf = ""
            words = line.split()
            try:
                if words[0] == ".tables":
                    for name in sorted(db.tables):
                        print(name)
                elif words[0] == ".schema":
                    for s in db.schema(words[1] if len(words) > 1 else None):
                        print(s)
                else:
                    error("unknown command: " + words[0])
            except DbError as e:
                error(str(e))
            continue
        buf += line
        stmts, buf = split(buf)
        for s in stmts:
            run(s)
    if buf.strip():
        run(buf)
    if db.in_transaction:
        db.execute("ROLLBACK")
    if path:
        db.save(path)
    sys.stdout.flush()
    return status


sys.exit(main(sys.argv))

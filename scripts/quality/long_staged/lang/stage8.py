TITLE = "the formatter and the command line"
SPEC = r'''
`tally.fmt.format(src)` returns the program written the one canonical way (comments are dropped); every line ends
with "\n", and an empty program gives "".
- One statement per line, 4 spaces per block level. `if c {` / `} elif c {` / `} else {` / `}` with the closing brace
  and the next arm on one line. `while c {`, `fn name(a, b) {`. An empty block is `{}` (`while x {}`); after an empty
  first arm the next one follows it on the line: `if a {} else {`.
- One space around binary operators and `=`, `, ` between items, `not x`, `-x`, `return;` / `return x;`.
- Only the parentheses the parse needs (left association: `(a - b) - c` is `a - b - c`, `a - (b - c)` stays).
- Strings are written with the four escapes of the lexer.
Formatting is stable (formatting the result changes nothing) and keeps the meaning: `dump` of both is the same.

`python -m tally run|check|fmt FILE`:
- `run`: prints the program's lines. A `TallyError`: the lines printed before it, then `error: line N: MESSAGE` on
  stderr, exit 1.
- `check`: prints each diagnostic on stdout; exit 1 if there is any, else 0.
- `fmt`: writes the formatted text.
- A lex or parse error: `error: LINE:COL: ...` on stderr, exit 2. An unreadable file: `error: cannot read FILE`,
  exit 2. Wrong usage: a usage line on stderr, exit 2.
'''

import subprocess
import sys


def fmt(src):
    from tally.fmt import format
    return format(src)


def cli(*args, source=None):
    import os
    if source is not None:
        with open("p.tl", "w") as f:
            f.write(source)
    r = subprocess.run([sys.executable, "-B", "-m", "tally", *args], capture_output=True, text=True, timeout=15,
                       env={**os.environ, "PYTHONPATH": HERE})
    return r.returncode, r.stdout, r.stderr


@check
def layout():
    src = "if a{print 1;}elif b{}else{while c{x=x+1;}} fn f(a,b){return;}  #c\n"
    eq(fmt(src), "if a {\n    print 1;\n} elif b {} else {\n    while c {\n        x = x + 1;\n    }\n}\n"
                 "fn f(a, b) {\n    return;\n}\n")
    eq(fmt(""), "")


@check
def parentheses():
    for src, want in [("print (a-b)-c;", "print a - b - c;"), ("print a-(b-c);", "print a - (b - c);"),
                      ("print (1+2)*(3*4);", "print (1 + 2) * (3 * 4);"), ("print ((a))[0];", "print a[0];"),
                      ("print not (a and b) or (c or d);", "print not (a and b) or (c or d);"),
                      ("print -(a+1)*-b;", "print -(a + 1) * -b;"), ("print (not a)==b;", "print (not a) == b;"),
                      ('print [1,"a\\tb\\""];', 'print [1, "a\\tb\\""];'), ("(f(1))(2);", "f(1)(2);")]:
        eq(fmt(src), want + "\n", src + " ->")


@check
def stable_and_faithful():
    import random

    from tally.parser import dump
    rng = random.Random(8)

    def make(d):
        if d == 0:
            return rng.choice(["a", "b", "1", "2.5", '"s"', "nil", "true"])
        a, b = make(d - 1), make(rng.randrange(d))
        form = rng.choice(["(%s) + (%s)", "(%s) - (%s)", "(%s) * (%s)", "not (%s) == (%s)", "(%s) and (%s)",
                           "(%s) or (%s)", "-(%s) < (%s)", "f((%s), [%s])", "(%s)[%s]", "not ((%s) or %s)"])
        return form % (a, b)
    for _ in range(300):
        src = "print %s;" % make(4)
        out = fmt(src)
        eq(dump(out), dump(src), src + " ->")
        eq(fmt(out), out)


@check
def cli_run():
    eq(cli("run", "p.tl", source="print 1; print [2];"), (0, "1\n[2]\n", ""))
    eq(cli("run", "p.tl", source="print 1;\nprint 1/0;"), (1, "1\n", "error: line 2: division by zero\n"))


@check
def cli_check_and_fmt():
    eq(cli("check", "p.tl", source="print a;"), (1, "1: undefined name 'a'\n", ""))
    eq(cli("check", "p.tl", source="print 1;"), (0, "", ""))
    eq(cli("fmt", "p.tl", source="print   1 ;"), (0, "print 1;\n", ""))


@check
def cli_errors():
    eq(cli("run", "p.tl", source="print ;"), (2, "", "error: 1:7: expected an expression, found ';'\n"))
    eq(cli("run", "nope.tl"), (2, "", "error: cannot read nope.tl\n"))
    code, out, err = cli("dance", "p.tl")
    eq((code, out), (2, ""))
    assert "usage" in err, err

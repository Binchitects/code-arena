TITLE = "running statements and expressions"
SPEC = r'''
`from tally import run, TallyError`. `run(src)` runs the program and returns the list of lines `print` wrote. It
evaluates the tree directly, and that evaluator lives in `tally/interp.py`, which also holds `run`.

Values: int, float, string, true/false, nil, list. Printing: ints and floats as Python's repr; strings as they are;
`true` `false` `nil`; a list as `[1, 2.5, "a", [true]]` (strings inside a list are quoted as json.dumps does).
- Only `nil` and `false` are false. `and`/`or` give one of their operands and do not run the second when the first
  decides. `not` gives true or false.
- `+ - * / %` on numbers: int with int gives int, `/` truncating toward zero and `%` with the sign of the left side
  (`-7 / 2` is -3, `-7 % 2` is -1); with a float the result is a float (`%` as math.fmod). Zero divisor:
  `division by zero`. `+` also joins two strings or two lists (a new list). Other mixes: `type error`. A bool is not
  a number.
- `== !=` take any two values (`1 == 1.0` is true, `true == 1` false, lists compare item by item).
  `< <= > >=` take two numbers or two strings, else `type error`.
- `let` declares in the current block; a second `let` of a name in one block: `'x' already declared`. Every block
  (`{}`, the arms of `if`, each turn of `while`) is a new scope; inner scopes may shadow. Reading or assigning a name
  never declared: `undefined name 'x'`.
- `a[i]` reads and `a[i] = v;` writes an item of a list, i an int from 0 to the length less one; any other int (a
  negative one too) is `index out of range`. Lists are shared, not copied, by `let`, assignment and calls.

A runtime error raises `TallyError`, str() `line N: MESSAGE`, N the line of the innermost statement being run (an
`elif` condition counts as the line of its `elif`); it has attributes `line`, `message`, and `output`, the lines
printed before it. A parse error raises `ParseError` and nothing is run.
'''


def run(src):
    from tally import run as r
    return r(src)


def fails(src, line, message, output=()):
    from tally import TallyError
    e = raises(TallyError, "line %d: %s" % (line, message), run, src)
    eq((e.line, e.message, list(e.output)), (line, message, list(output)), src + " ->")


@check
def arithmetic():
    eq(run("print 1+2*3; print -7/2; print -7%2; print 7%-2; print 7/2.0; print 1.0/4;"),
       ["7", "-3", "-1", "1", "3.5", "0.25"])
    eq(run('print "a"+"b"; print 2*1.5;'), ["ab", "3.0"])


@check
def printing():
    eq(run('print [1, 2.5, "a\\"", [true, nil, false], []]; print "x y";'),
       ['[1, 2.5, "a\\"", [true, nil, false], []]', "x y"])


@check
def truth():
    eq(run('print 0 and 1; print nil or "d"; print false and x; print 1 or x; print not 0; print not nil;'),
       ["1", "d", "false", "1", "false", "true"])


@check
def compare():
    eq(run('print 1==1.0; print true==1; print [1,[2]]==[1,[2]]; print nil!=false; print "ab"<"b"; print 2>=2;'),
       ["true", "false", "true", "true", "true", "true"])


@check
def scopes():
    eq(run("let x = 1; { let x = 2; print x; } print x; { x = 3; } print x;"), ["2", "1", "3"])
    eq(run("let i = 0; while i < 3 { let y = i * 10; print y; i = i + 1; }"), ["0", "10", "20"])


@check
def control():
    src = """
let i = 0; let out = [];
while true {
  i = i + 1;
  if i > 9 { break; } elif i % 2 == 0 { continue; } else { out = out + [i]; }
}
print out;"""
    eq(run(src), ["[1, 3, 5, 7, 9]"])


@check
def lists():
    eq(run("let a = [1,2,3]; let b = a; a[0] = 9; print b; print a[2]; print a[1] + a[0];"), ["[9, 2, 3]", "3", "11"])


@check
def runtime_errors():
    fails("print 1;\nprint 1/0;", 2, "division by zero", ["1"])
    fails("let a = 1;\nlet a = 2;", 2, "'a' already declared")
    fails("x = 1;", 1, "undefined name 'x'")
    fails("print 1 + true;", 1, "type error")
    fails('print 1 < "a";', 1, "type error")
    fails("if true {\n print [1][1];\n}", 2, "index out of range")
    fails("print [1][-1];", 1, "index out of range")
    fails("if false { } elif q {\n}", 1, "undefined name 'q'")


@check
def random_arithmetic():
    import random
    rng = random.Random(31)

    def make(depth):
        if depth == 0 or rng.random() < 0.3:
            n = rng.randrange(-9, 10)
            return ("(%d)" % n if n < 0 else str(n)), n
        (a, x), (b, y), op = make(depth - 1), make(depth - 1), rng.choice("+-*/%")
        if op in "/%" and y == 0:
            op = "+"
        if op == "/":
            v = abs(x) // abs(y) * (1 if (x < 0) == (y < 0) else -1)
        elif op == "%":
            v = abs(x) % abs(y) * (1 if x >= 0 else -1)
        else:
            v = {"+": x + y, "-": x - y, "*": x * y}[op]
        return "(%s %s %s)" % (a, op, b), v
    cases = [make(4) for _ in range(300)]
    eq(run("".join("print %s;\n" % src for src, _ in cases)), [str(v) for _, v in cases])

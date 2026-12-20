TITLE = "for loops, compound assignment and maps, in every layer"
SPEC = r'''
The language grows; lexer (done), parser, dump, both runners, checker, optimizer and formatter all follow.
- `for x in e {..}`: e is a list (its items as they were when the loop began), a string (its characters) or a map (its
  keys, sorted); else `type error`. Each turn is a new scope with its own `x` (closures made in different turns differ).
  `break`/`continue` work. Dump `(for x e (do..))`. The checker treats x as a parameter.
- `x += e;` and `-= *= /= %=`, on names and on indexes (`a[i] += e`). The target's old value is read before `e` is
  run, and for an index the object and the index are evaluated once. Dump `(aug + x e)`, `(augindex + a i e)`. A
  `let` changed only by `+=` and never otherwise read is still unused.
- Maps: `{"k": e, ...}` in an expression (`{` at the start of a statement is still a block). Keys are strings (else
  `type error`); reading a missing key: `no such key`; `m[k] = v` adds or replaces; `len(m)`; `keys(m)` (sorted list);
  `==` compares keys and values. Printed `{"a": 1, "b": [2]}`, keys sorted. Dump `(map k v k v)`, the empty one `(map)`.
- `format` writes `for x in e {`, `x += e;`, `{"a": 1}`, and puts parentheses around an expression statement that
  begins with `{`.
'''

PROGRAMS = [
    ('let m = {"b": 2, "a": [1]}; print m; m["c"] = 3; print keys(m); print len(m); print m["a"];',
     ['{"a": [1], "b": 2}', '["a", "b", "c"]', "3", "[1]"]),
    ('let t = ""; for c in "abc" { t += c + c; } print t; for k in {"z": 1, "y": 2} { print k; }', ["aabbcc", "y", "z"]),
    ("let a = [1, 2, 3]; for x in a { push(a, x); if x == 2 { continue; } print x; } print len(a);", ["1", "3", "6"]),
    ("let fs = []; for i in range(3) { fn f() { return i; } push(fs, f); } print fs[0]() + fs[1]() * 10 + fs[2]() * 100;",
     ["210"]),
    ('let n = [10]; fn at() { print "at"; return 0; } n[at()] -= 4; print n; let v = 7; v %= 4; v *= -5; v /= 2; print v;',
     ["at", "[6]", "-7"]),
    ("for i in range(9) { for j in range(9) { if j > i { break; } } if i == 3 { break; } print i; }", ["0", "1", "2"]),
    ('print {} == {}; print {"a": 1} == {"a": 1.0}; ({"q": 1}); print str({"q": "w"});', ["true", "true", '{"q": "w"}']),
]


def outcome(run, src):
    from tally import TallyError
    try:
        return run(src)
    except TallyError as e:
        return (e.line, e.message)


@check
def both_runners():
    from tally import run, vm
    for src, want in PROGRAMS:
        eq(run(src), want, src + " ->")
        eq(vm.run(src), want, "vm " + src + " ->")


@check
def new_errors():
    from tally import run, vm
    for src, want in [('print {"a": 1}["b"];', (1, "no such key")), ("print {1: 2};", (1, "type error")),
                      ("for x in 5 {\n}", (1, "type error")), ('let m = {};\nm["x"] += 1;', (2, "no such key")),
                      ("q += nope;", (1, "undefined name 'q'")), ("let s = 1;\ns += true;", (2, "type error"))]:
        eq(outcome(run, src), want, src + " ->")
        eq(outcome(vm.run, src), want, "vm " + src + " ->")


@check
def dumps():
    from tally.parser import dump
    eq(dump('for x in a { x += 1; } a[0] *= 2; print {"k": 1}; print {};'),
       '(for x a (do (aug + x 1)))\n(augindex * a 0 2)\n(print (map "k" 1))\n(print (map))')


@check
def checker():
    from tally import check as lint
    eq(lint("for x in y {\n break;\n}\nlet n = 0;\nn += 1;\nlet m = 0;\nm += q;\nprint m;\nprint x;"),
       ["1: undefined name 'y'", "4: unused variable 'n'", "7: undefined name 'q'", "9: undefined name 'x'"])
    eq(lint('for i in [1] { continue; }\nprint keys({"a": 1});'), [])


@check
def formatter():
    from tally.fmt import format
    from tally.parser import dump
    src = 'for x in [1]{x+=1;} a[0]%=2; ({"a":{}}); print {"a":1};'
    out = format(src)
    eq(out, 'for x in [1] {\n    x += 1;\n}\na[0] %= 2;\n({"a": {}});\nprint {"a": 1};\n')
    eq(dump(out), dump(src))


@check
def optimizer():
    from tally import run
    from tally.opt import optimize
    from tally.parser import dump
    src = 'for x in [1+1] { x += 2*3; continue; print 9; } print {"a"+"b": 1+1};'
    eq(dump(optimize(src)), dump('for x in [2] { x += 6; continue; } print {"ab": 2};'))
    for program, want in PROGRAMS:
        eq(run(optimize(program)), want, program + " ->")

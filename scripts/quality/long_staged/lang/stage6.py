TITLE = "a compiler and a stack machine"
SPEC = r'''
`tally.vm.run(src)` runs a program by compiling it to instructions and running them on a machine of your own. It must
give exactly what `tally.run` gives: the same printed lines, and for a failing program the same `TallyError` (line,
message, output).

`tally.vm.instructions(src)` returns every instruction of the program and of all its functions as a list of tuples
`(opname, argument)`; the names are yours, one tuple per instruction executed. They are compact: `print 1;` is at
most 4 of them.

The machine keeps its own frames: a tally call must not be a Python recursion. It runs calls 5000 deep while Python's
recursion limit is 1000, and gives `stack overflow` beyond 10000 calls. (`tally.run` keeps its limit of 200.)
The machine must be its own: `vm.py` and whatever it imports may not use the tree-walking evaluator to run code.
'''

PROGRAMS = [
    "print 1+2*3; print -7/2; print -7%2; print [1,\"a\"]+[true]; print nil or 2; print false and q;",
    "let x = 1; { let x = 2; print x; } print x;",
    "let i = 0; while i < 6 { let k = i; i = i + 1; if k == 2 { continue; } if k == 4 { break; } print k; } print i;",
    "fn c() { let n = 0; fn t() { n = n + 1; return n; } return t; } let a = c(); a(); print a(); print c()();",
    "let fs = []; let i = 0; while i < 3 { let j = i * i; fn f() { return j; } push(fs, f); i = i + 1; } print fs[0]() + fs[2]();",
    "fn f(n) { while true { if n > 3 { return n; } n = n + 1; } } print f(0); print f; print str(f);",
    "let a = [[1,2],[3]]; a[1][0] = 7; print a; print len(a[0]) + pop(a)[0]; print a;",
    "print 1; print 2;\nprint 1/0;",
    "fn f(a) {}\nprint 0;\nf(1, 2);",
    "if false { } elif q {\n}",
    "let a = 1;\nwhile a < 3 {\n  a = a + 1;\n  print a[0];\n}",
    "fn f() {\n let z = 1;\n let z = 2;\n}\nf();",
    "let i = 0;\nwhile i < nope {\n}",
    "print [1][5];",
]


def outcome(run, src):
    from tally import TallyError
    try:
        return ("ok", run(src))
    except TallyError as e:
        return ("error", e.line, e.message, list(e.output))


@check
def same_as_the_interpreter():
    from tally import run, vm
    for src in PROGRAMS:
        eq(outcome(vm.run, src), outcome(run, src), src + " ->")


@check
def known_answers():
    from tally import vm
    eq(vm.run(PROGRAMS[2]), ["0", "1", "3", "5"])
    eq(vm.run(PROGRAMS[4]), ["4"])


@check
def deep_calls():
    import sys

    from tally import vm
    sys.setrecursionlimit(1000)
    eq(vm.run("fn d(n) { if n == 0 { return 0; } return 1 + d(n - 1); } print d(5000);"), ["5000"])


@check
def endless_recursion():
    from tally import TallyError, vm
    raises(TallyError, "line 2: stack overflow", vm.run, "fn f() {\n return f();\n}\nf();")


@check
def instruction_list():
    from tally import vm
    ins = vm.instructions("fn f(a) { return a + 1; } print f(2);")
    assert len(ins) >= 8 and all(isinstance(t, tuple) and len(t) == 2 and isinstance(t[0], str) for t in ins), ins
    small = vm.instructions("print 1;")
    assert len(small) <= 4, "print 1; needs few instructions: %r" % small


@check
def does_not_walk_the_tree():
    import sys

    from tally import vm
    vm.run("print 1;")
    import tally.interp as interp

    def never(*a, **k):
        raise AssertionError("the machine ran the tree-walking evaluator")
    saved = {}
    for name in dir(interp):
        thing = getattr(interp, name)
        if isinstance(thing, type) and thing.__module__ == "tally.interp" and not issubclass(thing, BaseException):
            for attr, value in list(vars(thing).items()):
                if callable(value) and attr != "__init__":
                    saved[thing, attr] = value
                    setattr(thing, attr, never)
    saved_run, interp.run = getattr(interp, "run", None), never
    try:
        eq(vm.run("fn f(x) { return x * 2; } print f(4);"), ["8"])
    finally:
        interp.run = saved_run
        for (thing, attr), value in saved.items():
            setattr(thing, attr, value)


@check
def a_long_loop():
    from tally import vm
    eq(vm.run("let i = 0; let t = 0; while i < 100000 { t = t + i % 7; i = i + 1; } print t;"),
       [str(sum(i % 7 for i in range(100000)))])

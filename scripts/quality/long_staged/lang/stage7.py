TITLE = "the optimizer"
SPEC = r'''
`tally.opt.optimize(src)` returns the source of a tally program (any layout that parses) that behaves as `src` does
and has nothing needless:
- an operator whose operands are constants is replaced by its result (`1+2*3` by `7`, `"a"+"b"` by `"ab"`, `not 1`
  by `false`, also comparisons); a negative result is written `-N`. An operation that would fail (`1/0`, `1+true`)
  stays as it is, to fail when run. `and`/`or` with a constant left side become the side that would be the result.
- `if` with a constant condition keeps only the arm taken, as a plain block (nothing when there is none);
  `while` with a condition constantly false is removed.
- statements after `return`, `break` or `continue` in a block are removed.
The result must run, on `tally.run` and on `tally.vm.run`, to the same lines and the same error message as `src`
(line numbers may differ).
The instructions stay compact: a block `{ t = t + 2; }` with its empty scope costs a handful. The check holds 100
repeats of such a block, between `let t = 0;` and `print t;`, to at most 910 instructions after optimizing.
'''


def opt(src):
    from tally.opt import optimize
    return optimize(src)


def same(src, want):
    from tally.parser import dump
    eq(dump(opt(src)), dump(want), src + " ->")


def result(run, src):
    from tally import TallyError
    try:
        return run(src)
    except TallyError as e:
        return [e.message] + list(e.output)


@check
def folds_constants():
    same("print 1+2*3; print 1-5; print 7.0/2;", "print 7; print -4; print 3.5;")
    same('print "a"+"b"; print not 1; print 2<3; print -(2+3); print - -4;',
         'print "ab"; print false; print true; print -5; print 4;')
    same("print x + 2*3;", "print x + 6;")


@check
def keeps_failures():
    same("print 1/0; print 1+true; print 2 % (1-1);", "print 1/0; print 1+true; print 2 % 0;")


@check
def logic():
    same("print true and x; print false and x; print nil or y; print 3 or y;",
         "print x; print false; print y; print 3;")


@check
def conditions():
    same("if 1 < 2 { print 1; } else { print 2; }", "{ print 1; }")
    same("if false { print 1; } print 2;", "print 2;")
    same("while 1 > 2 { print 1; } if x { } elif false { print 2; } else { print 3; }",
         "if x { } else { { print 3; } }")


@check
def dead_code():
    same("fn f() { return 1; print 2; } while true { break; print 3; }",
         "fn f() { return 1; } while true { break; }")


@check
def behaves_the_same():
    from tally import run, vm
    for src in [
        "fn f(n) { if 1 == 1 { return n * (2 + 3); } print 9; } print f(2); { let a = -3 * -3; print a; }",
        "let i = 0; while i < 10 - 7 { if true { i = i + 1; } } print i; print 10 / (5 - 5);",
        'print "x" + "y"; print [1 + 1, 2 > 1 and "z"]; if nil { print q; } print 1 + nil;',
        "print -7 / 2; print -7 % 2; print 1.0 / 4; print 0 - 0;",
    ]:
        for runner in (run, vm.run):
            eq(result(runner, opt(src)), result(runner, src), src + " ->")


@check
def fewer_instructions():
    from tally import vm
    src = "let t = 0;\n" + "if 2 > 1 { t = t + 2 * 3 * 4; } else { t = 0; }\nwhile false { t = 0; }\n" * 100 + "print t;"
    eq(vm.run(opt(src)), ["2400"])
    before, after = len(vm.instructions(src)), len(vm.instructions(opt(src)))
    assert after <= 910, "%d instructions after optimizing, at most 910 (%d before)" % (after, before)

TITLE = "the parser"
SPEC = r'''
`tally.parser.parse(src)` parses a whole program (the tree it returns is yours), and `tally.parser.dump(src)` returns
it as s-expressions, one line per top-level statement, joined with "\n". `from tally import ParseError`.

Statements (`;` ends the simple ones; a block is `{ statement* }`):
  `let x = e;`   `x = e;`   `a[i] = e;`   `print e;`   `e;`   `{ ... }`
  `if e {..} elif e {..} else {..}` (elif and else optional)   `while e {..}`   `break;`   `continue;`
  `fn name(a, b) {..}`   `return;`   `return e;`
Expressions, loosest first: `or`; `and`; `not x`; `== != < <= > >=`; `+ -`; `* / %`; unary `-`; calls `f(a, b)` and
indexing `a[i]` (which chain: `f(1)[2](3)`). Binary operators of one level associate to the left. Primaries: numbers,
strings, `true false nil`, names, `(e)`, list literals `[a, b]`.

The dump: numbers as Python's repr; strings as json.dumps; `true` `false` `nil`; names as they are;
`(+ a b)` and likewise every binary operator, `(and a b)`, `(or a b)`, `(not a)`, `(neg a)`, `(call f a b)`,
`(index a i)`, `(list a b)`. Statements: `(let x e)`, `(set x e)`, `(setindex a i e)`, `(print e)`; an expression
statement is `(expr e)`; a block is `(do s1 s2)`, the empty one `(do)`; `(if c (do..))` or `(if c (do..) (do..))`,
where an elif is an else block holding one `if`; `(while c (do..))`, `(break)`, `(continue)`,
`(fn name (a b) (do..))`, `(return)`, `(return e)`.

Errors raise `ParseError` whose str() is `LINE:COL: expected WHAT, found 'TOKEN'` (or `found end of input`), at the
token found. WHAT is `';'`, `'{'`, `'}'`, `')'`, `']'`, `'('`, `','`, `'='`, `a name` or `an expression`.
Assigning to anything but a name or an index is `expected ';'` at the `=`.
'''


def dump(src):
    from tally.parser import dump as d
    return d(src)


def same(src, want):
    eq(dump(src), want, src + " ->")


@check
def precedence():
    same("1+2*3-4;", "(expr (- (+ 1 (* 2 3)) 4))")
    same("(1+2)*3 % 4;", "(expr (% (* (+ 1 2) 3) 4))")
    same("a < b + 1;", "(expr (< a (+ b 1)))")


@check
def logic_and_unary():
    same("not a == b and c or d;", "(expr (or (and (not (== a b)) c) d))")
    same("- -x * 2;", "(expr (* (neg (neg x)) 2))")
    same("not not x;", "(expr (not (not x)))")


@check
def literals_and_postfix():
    same('print [1, 2.5, "a\\n", true, nil, []];', '(print (list 1 2.5 "a\\n" true nil (list)))')
    same("f(1)[2](a, b);", "(expr (call (index (call f 1) 2) a b))")


@check
def simple_statements():
    same("let x = 1; x = x; x[0][1] = 2;", "(let x 1)\n(set x x)\n(setindex (index x 0) 1 2)")


@check
def blocks_and_conditions():
    same("if a { } elif b { x; } else { y; }", "(if a (do) (do (if b (do (expr x)) (do (expr y)))))")
    same("if a { b; }", "(if a (do (expr b)))")
    same("while x { break; continue; { } }", "(while x (do (break) (continue) (do)))")


@check
def functions():
    same("fn f(a, b) { return a; } fn g() { return; }", "(fn f (a b) (do (return a)))\n(fn g () (do (return)))")


@check
def errors():
    from tally import ParseError
    for src, want in [("let = 1;", "1:5: expected a name, found '='"), ("print 1", "1:8: expected ';', found end of input"),
                      ("if a b;", "1:6: expected '{', found 'b'"), ("{ x;", "1:5: expected '}', found end of input"),
                      ("print (1;", "1:9: expected ')', found ';'"), ("print ;", "1:7: expected an expression, found ';'"),
                      ("1 = 2;", "1:3: expected ';', found '='"), ("\n a[1;", "2:5: expected ']', found ';'"),
                      ("fn f(a b) {}", "1:8: expected ',', found 'b'")]:
        raises(ParseError, want, dump, src)


@check
def long_programs():
    src = "let t = 0;\n" + "if t < 10 { t = t + 1; }\n" * 300
    eq(dump(src).count("(set t (+ t 1))"), 300)

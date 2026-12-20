TITLE = "the static checker"
SPEC = r'''
`from tally import check`. `check(src)` returns the diagnostics of a program without running it, as strings
`LINE: MESSAGE`, sorted by line and then message. LINE is that of the statement. Parse errors raise `ParseError`.

- `undefined name 'x'`: a name used (read or assigned) with no declaration visible. Visible are: built-ins; names
  declared earlier in this block or in an enclosing one (parameters too); and, from inside a function's body, names
  declared anywhere in the blocks around the function, even after it. `let x = x;` with no outer x is undefined.
- `'x' already declared`: a second `let`/`fn` of a name in one block (a parameter and a `let` of the body's top
  block are one block too; two parameters of one name count).
- `wrong number of arguments for 'f': expected N, got M`: a call by name of a `fn` declaration that is never assigned
  to anywhere. A call through a variable or parameter is not checked.
- `break outside loop`, `continue outside loop` (a function's body is not inside the loops around it),
  `return outside function`.
- `unreachable code`: statements after `return`, `break` or `continue` in the same block: once per block, at the
  first such statement. They are still checked for the rest.
- `unused variable 'x'`: a `let` whose variable is never read (assigning is not reading), at the line of the `let`.
  Names starting with `_`, functions and parameters are not reported.
'''


def lint(src):
    from tally import check as c
    return c(src)


@check
def clean():
    src = """let total = 0;
fn add(x) { total = total + x; return total; }
let i = 0;
while i < 3 { if i == 1 { i = i + 1; continue; } add(i); i = i + 1; }
print total + len([i]);"""
    eq(lint(src), [])


@check
def undefined():
    eq(lint("print a;\nb = 1;\nlet c = c;\nprint c;\n{ let d = 1; print d; }\nprint d;"),
       ["1: undefined name 'a'", "2: undefined name 'b'", "3: undefined name 'c'", "6: undefined name 'd'"])


@check
def later_names_seen_from_functions():
    eq(lint("fn f() { return g() + k; }\nfn g() { return 1; }\nlet k = 2;\nprint f();"), [])
    eq(lint("print z;\nlet z = 1;\nprint z;"), ["1: undefined name 'z'"])


@check
def redeclared():
    eq(lint("let a = 1;\nlet a = 2;\nprint a;\nfn f(p, p) {}\nfn g(q) {\n let q = 1; return q; }"),
       ["2: 'a' already declared", "4: 'p' already declared", "6: 'q' already declared"])


@check
def arity():
    eq(lint("fn f(a, b) { return a + b; }\nprint f(1);\nfn g() { return f(1, 2, 3); }\nprint g();"),
       ["2: wrong number of arguments for 'f': expected 2, got 1",
        "3: wrong number of arguments for 'f': expected 2, got 3"])
    eq(lint("fn f(a) { return a; }\nlet h = f;\nprint h(1, 2);\nf = len;\nprint f(1, 2);"), [])


@check
def jumps():
    eq(lint("break;\ncontinue;\nreturn 1;\nwhile true { fn f() {\n break; } f(); break; }"),
       ["1: break outside loop", "2: continue outside loop", "2: unreachable code", "3: return outside function",
        "5: break outside loop"])


@check
def unreachable():
    eq(lint("fn f() {\n return 1;\n print 2;\n print q;\n}\nprint f();"),
       ["3: unreachable code", "4: undefined name 'q'"])


@check
def unused():
    eq(lint("let a = 1;\nlet b = 2;\nb = 3;\nlet _c = 1;\nfn f(p) {\n let d = d0;\n}"),
       ["1: unused variable 'a'", "2: unused variable 'b'", "6: undefined name 'd0'", "6: unused variable 'd'"])

TITLE = "functions and built-ins"
SPEC = r'''
- `fn name(a, b) {..}` declares `name` in the current scope as `let` does. Calls: the arguments are evaluated left to
  right after the callee. A function sees the variables of the scope it was written in (closures share them, they are
  not copies), and itself by name. `return e;` gives e; `return;` or running off the end gives nil.
- Functions are values: pass them, return them, keep them in lists. One prints as `<fn name>`.
- Errors: `not a function`, `wrong number of arguments`, and `stack overflow` for a call that would be more than 200
  calls deep (200 nested calls must work).
- Built-ins, ordinary names in a scope outside the program's (`let` may shadow them): `len(x)` (string or list),
  `push(list, v)` (changes the list, gives nil), `pop(list)` (removes and gives the last; `index out of range` when
  empty), `str(v)` (the text `print` would write), `range(n)` and `range(a, b)` (a list of ints).
  A built-in given the wrong count: `wrong number of arguments`; a wrong type: `type error`.
- Strings index like lists (`"abc"[1]` is "b") and cannot be written to (`type error`).
'''


def run(src):
    from tally import run as r
    return r(src)


def fails(src, line, message):
    from tally import TallyError
    raises(TallyError, "line %d: %s" % (line, message), run, src)


@check
def calls():
    eq(run("fn add(a, b) { return a + b; } print add(2, 3); fn n() {} print n(); fn r() { return; } print r();"),
       ["5", "nil", "nil"])


@check
def closures():
    src = """
fn counter() {
  let n = 0;
  fn next() { n = n + 1; return n; }
  return next;
}
let a = counter(); let b = counter();
print a(); print a(); print b(); print a;"""
    eq(run(src), ["1", "2", "1", "<fn next>"])
    eq(run("let x = 1; fn f() { return x; } x = 2; print f();"), ["2"])


@check
def recursion():
    eq(run("fn fib(n) { if n < 2 { return n; } return fib(n-1) + fib(n-2); } print fib(18);"), ["2584"])
    eq(run("fn d(n) { if n == 1 { return 1; } return 1 + d(n - 1); } print d(200);"), ["200"])


@check
def higher_order():
    src = """
fn map(f, xs) { let out = []; let i = 0; while i < len(xs) { push(out, f(xs[i])); i = i + 1; } return out; }
fn sq(x) { return x * x; }
print map(sq, range(5)); print map(str, [1, "a", [2]]); let fs = [sq]; print fs[0](7);"""
    eq(run(src), ["[0, 1, 4, 9, 16]", '["1", "a", "[2]"]', "49"])


@check
def builtins():
    eq(run('let a = [1]; print push(a, 2); print a; print pop(a); print a; print len("abc"); print range(2, 5);'),
       ["nil", "[1, 2]", "2", "[1]", "3", "[2, 3, 4]"])
    eq(run('print "abc"[1]; let len = 4; print len;'), ["b", "4"])


@check
def call_errors():
    fails("let x = 1;\nx();", 2, "not a function")
    fails("fn f(a) {}\nf();", 2, "wrong number of arguments")
    fails("print len(1);", 1, "type error")
    fails("print len();", 1, "wrong number of arguments")
    fails("print pop([]);", 1, "index out of range")
    fails('let s = "ab"; s[0] = "c";', 1, "type error")
    fails("fn f() {\n return f();\n}\nf();", 2, "stack overflow")
    fails("fn g() {\n return 1 / 0;\n}\nprint 2;\ng();", 2, "division by zero")


@check
def a_sieve():
    src = """
fn primes(limit) {
  let out = []; let n = 2;
  while n < limit {
    let prime = true; let i = 0;
    while i < len(out) and out[i] * out[i] <= n { if n % out[i] == 0 { prime = false; break; } i = i + 1; }
    if prime { push(out, n); }
    n = n + 1;
  }
  return out;
}
print len(primes(5000));"""
    eq(run(src), ["669"])

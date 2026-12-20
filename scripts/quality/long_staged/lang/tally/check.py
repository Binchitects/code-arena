"""What can be said of a program without running it."""
from .builtins import BUILTINS
from .parser import parse

ENDS = ("return", "break", "continue")


class Var:
    def __init__(self, name, line, kind, params=None):
        self.name, self.line, self.kind, self.params = name, line, kind, params
        self.read = self.written = False


class Scope:
    def __init__(self, parent, statements=(), function=False):
        self.parent, self.function, self.names = parent, function, {}
        # What the block declares anywhere: seen by the bodies of functions written inside it.
        self.later = {}
        for s in statements:
            if s[0] in ("let", "fn"):
                self.later.setdefault(s[2], Var(s[2], s[1], s[0], s[3] if s[0] == "fn" else None))

    def find(self, name):
        scope, crossed = self, False
        while scope is not None:
            if name in scope.names:
                return scope.names[name]
            if crossed and name in scope.later:
                return scope.later[name]
            crossed = crossed or scope.function
            scope = scope.parent
        return None


class Checker:
    def __init__(self):
        self.found, self.calls, self.vars = [], [], []

    def say(self, line, text):
        self.found.append((line, text))

    def block(self, statements, scope, loop, fn):
        reported = ended = False
        for s in statements:
            if ended and not reported:
                self.say(s[1], "unreachable code")
                reported = True
            ended = ended or s[0] in ENDS
            self.statement(s, scope, loop, fn)

    def child(self, statements, scope, loop, fn, names=()):
        inner = Scope(scope, statements)
        for var in names:
            inner.names[var.name] = var
        self.block(statements, inner, loop, fn)

    def declare(self, scope, name, line, kind, params=None):
        if name in scope.names:
            self.say(line, "'%s' already declared" % name)
            return
        var = scope.later.get(name)
        if var is None or var.line != line:
            var = Var(name, line, kind, params)
        scope.names[name] = var
        self.vars.append(var)

    def use(self, scope, name, line, write=False):
        var = scope.find(name)
        if var is None:
            if name not in BUILTINS:
                self.say(line, "undefined name '%s'" % name)
        elif write:
            var.written = True
        else:
            var.read = True
        return var

    def statement(self, s, scope, loop, fn):
        kind, line = s[0], s[1]
        if kind == "let":
            self.expr(s[3], scope, line)
            self.declare(scope, s[2], line, "let")
        elif kind == "fn":
            self.declare(scope, s[2], line, "fn", s[3])
            inner = Scope(scope, s[4], function=True)
            for p in s[3]:
                if p in inner.names:
                    self.say(line, "'%s' already declared" % p)
                inner.names[p] = Var(p, line, "param")
            self.block(s[4], inner, False, True)
        elif kind == "set":
            self.expr(s[3], scope, line)
            self.use(scope, s[2], line, write=True)
        elif kind == "aug":
            self.expr(s[4], scope, line)
            self.use(scope, s[3], line, write=True)
        elif kind in ("setindex", "augindex", "print", "expr"):
            for e in s[3 if kind == "augindex" else 2:]:
                self.expr(e, scope, line)
        elif kind == "block":
            self.child(s[2], scope, loop, fn)
        elif kind == "if":
            self.expr(s[2], scope, line)
            self.child(s[3], scope, loop, fn)
            self.child(s[4] or [], scope, loop, fn)
        elif kind == "while":
            self.expr(s[2], scope, line)
            self.child(s[3], scope, True, fn)
        elif kind == "for":
            self.expr(s[3], scope, line)
            self.child(s[4], scope, True, fn, [Var(s[2], line, "param")])
        elif kind in ("break", "continue") and not loop:
            self.say(line, "%s outside loop" % kind)
        elif kind == "return":
            if not fn:
                self.say(line, "return outside function")
            if s[2] is not None:
                self.expr(s[2], scope, line)

    def expr(self, e, scope, line):
        kind = e[0]
        if kind == "name":
            self.use(scope, e[1], line)
        elif kind == "call":
            if e[1][0] == "name":
                var = self.use(scope, e[1][1], line)
                if var and var.kind == "fn":
                    self.calls.append((var, len(e[2]), line))
            else:
                self.expr(e[1], scope, line)
            for a in e[2]:
                self.expr(a, scope, line)
        elif kind == "list":
            for a in e[1]:
                self.expr(a, scope, line)
        elif kind == "map":
            for pair in e[1]:
                for a in pair:
                    self.expr(a, scope, line)
        elif kind not in ("num", "str", "lit"):
            for a in e[2 if kind == "bin" else 1:]:
                self.expr(a, scope, line)


def check(src):
    tree = parse(src)
    c = Checker()
    c.block(tree, Scope(None, tree), False, False)
    for var, got, line in c.calls:
        if not var.written and len(var.params) != got:
            c.say(line, "wrong number of arguments for '%s': expected %d, got %d" % (var.name, len(var.params), got))
    for var in c.vars:
        if var.kind == "let" and not var.read and not var.name.startswith("_"):
            c.say(var.line, "unused variable '%s'" % var.name)
    return ["%d: %s" % pair for pair in sorted(c.found)]

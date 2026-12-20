"""The tree to instructions: (op, arg, line)."""


class Code:
    def __init__(self, name, params):
        self.name, self.params, self.ins = name, params, []


class Compiler:
    def __init__(self, name="<main>", params=()):
        self.code = Code(name, list(params))
        self.depth, self.loops = 0, []

    def emit(self, op, arg=None, line=0):
        self.code.ins.append((op, arg, line))
        return len(self.code.ins) - 1

    def patch(self, at, arg=None):
        op, _, line = self.code.ins[at]
        self.code.ins[at] = (op, len(self.code.ins) if arg is None else arg, line)

    def scoped(self, statements, line):
        self.emit("ENTER", None, line)
        self.depth += 1
        for s in statements:
            self.statement(s)
        self.depth -= 1
        self.emit("LEAVE", None, line)

    def statement(self, s):
        kind, line = s[0], s[1]
        if kind in ("print", "expr"):
            self.expr(s[2], line)
            self.emit("PRINT" if kind == "print" else "POP", None, line)
        elif kind in ("let", "set"):
            self.expr(s[3], line)
            self.emit("DECL" if kind == "let" else "STORE", s[2], line)
        elif kind == "aug":
            self.emit("LOAD", s[3], line)
            self.expr(s[4], line)
            self.emit("BIN", s[2], line)
            self.emit("STORE", s[3], line)
        elif kind == "setindex":
            for e in s[2:]:
                self.expr(e, line)
            self.emit("SETINDEX", None, line)
        elif kind == "augindex":
            self.expr(s[3], line)
            self.expr(s[4], line)
            self.emit("DUP2", None, line)
            self.emit("INDEX", None, line)
            self.expr(s[5], line)
            self.emit("BIN", s[2], line)
            self.emit("SETINDEX", None, line)
        elif kind == "block":
            self.scoped(s[2], line)
        elif kind == "if":
            self.expr(s[2], line)
            skip = self.emit("JFALSE", None, line)
            self.scoped(s[3], line)
            if s[4] is None:
                self.patch(skip)
            else:
                done = self.emit("JMP", None, line)
                self.patch(skip)
                self.scoped(s[4], line)
                self.patch(done)
        elif kind == "while":
            top = len(self.code.ins)
            self.expr(s[2], line)
            out = self.emit("JFALSE", None, line)
            self.loop(top, s[3], line)
            self.patch(out)
        elif kind == "for":
            self.expr(s[3], line)
            self.emit("ITER", None, line)
            top = len(self.code.ins)
            out = self.emit("NEXT", None, line)
            self.loop(top, s[4], line, s[2])
            self.patch(out)
            self.emit("POP", None, line)
        elif kind in ("break", "continue"):
            if not self.loops:
                self.emit("BAD", kind, line)
                return
            top, depth, breaks = self.loops[-1]
            for _ in range(self.depth - depth):
                self.emit("LEAVE", None, line)
            if kind == "break":
                breaks.append(self.emit("JMP", None, line))
            else:
                self.emit("JMP", top, line)
        elif kind == "return":
            self.expr(("lit", None) if s[2] is None else s[2], line)
            self.emit("RET", None, line)
        elif kind == "fn":
            inner = Compiler(s[2], s[3])
            for t in s[4]:
                inner.statement(t)
            inner.expr(("lit", None), line)
            inner.emit("RET", None, line)
            self.emit("FUNC", inner.code, line)
            self.emit("DECL", s[2], line)

    def loop(self, top, body, line, name=None):
        self.loops.append((top, self.depth, []))
        self.emit("ENTER", None, line)
        self.depth += 1
        if name:
            self.emit("DECL", name, line)
        for s in body:
            self.statement(s)
        self.depth -= 1
        self.emit("LEAVE", None, line)
        self.emit("JMP", top, line)
        for at in self.loops.pop()[2]:
            self.patch(at)

    def expr(self, e, line):
        kind = e[0]
        if kind in ("num", "str", "lit"):
            self.emit("CONST", e[1], line)
        elif kind == "name":
            self.emit("LOAD", e[1], line)
        elif kind == "bin":
            self.expr(e[2], line)
            self.expr(e[3], line)
            self.emit("BIN", e[1], line)
        elif kind in ("and", "or"):
            self.expr(e[1], line)
            skip = self.emit("AND" if kind == "and" else "OR", None, line)
            self.expr(e[2], line)
            self.patch(skip)
        elif kind in ("not", "neg"):
            self.expr(e[1], line)
            self.emit(kind.upper(), None, line)
        elif kind in ("list", "map"):
            items = e[1] if kind == "list" else [x for pair in e[1] for x in pair]
            for x in items:
                self.expr(x, line)
            self.emit(kind.upper(), len(e[1]), line)
        elif kind == "index":
            self.expr(e[1], line)
            self.expr(e[2], line)
            self.emit("INDEX", None, line)
        else:
            self.expr(e[1], line)
            for a in e[2]:
                self.expr(a, line)
            self.emit("CALL", len(e[2]), line)


def compile_tree(tree):
    c = Compiler()
    for s in tree:
        c.statement(s)
    return c.code

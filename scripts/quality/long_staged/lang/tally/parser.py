"""Tokens to a tree of tuples. A statement is (kind, line, ...); an expression is (kind, ...)."""
from .exprs import Expressions
from .lexer import tokenize

AUG = ("+=", "-=", "*=", "/=", "%=")


class ParseError(Exception):
    pass


class Parser(Expressions):
    def __init__(self, src):
        self.tokens = tokenize(src)
        self.i = 0

    def peek(self):
        return self.tokens[self.i]

    def next(self):
        t = self.tokens[self.i]
        self.i += t[0] != "eof"
        return t

    def at(self, text):
        t = self.peek()
        return t[0] in ("op", "kw") and t[1] == text

    def eat(self, text):
        if self.at(text):
            self.next()
            return True
        return False

    def fail(self, wanted):
        t = self.peek()
        found = "end of input" if t[0] == "eof" else "'%s'" % t[1]
        raise ParseError("%d:%d: expected %s, found %s" % (t[2], t[3], wanted, found))

    def expect(self, text):
        if not self.eat(text):
            self.fail("'%s'" % text)

    def name(self):
        if self.peek()[0] != "name":
            self.fail("a name")
        return self.next()[1]

    def program(self):
        out = []
        while self.peek()[0] != "eof":
            out.append(self.statement())
        return out

    def block(self):
        self.expect("{")
        out = []
        while not self.eat("}"):
            if self.peek()[0] == "eof":
                self.fail("'}'")
            out.append(self.statement())
        return out

    def statement(self):
        t = self.peek()
        line = t[2]
        if self.at("{"):
            return ("block", line, self.block())
        if t[0] == "kw":
            if self.eat("if"):
                return self.if_(line)
            if self.eat("while"):
                return ("while", line, self.expr(), self.block())
            if self.eat("for"):
                name = self.name()
                self.expect("in")
                return ("for", line, name, self.expr(), self.block())
            if self.eat("fn"):
                return self.function(line)
            if self.eat("break"):
                return self.end(("break", line))
            if self.eat("continue"):
                return self.end(("continue", line))
            if self.eat("return"):
                return self.end(("return", line, None if self.at(";") else self.expr()))
            if self.eat("print"):
                return self.end(("print", line, self.expr()))
            if self.eat("let"):
                name = self.name()
                self.expect("=")
                return self.end(("let", line, name, self.expr()))
        e = self.expr()
        op = self.peek()[1] if self.peek()[0] == "op" else None
        if op == "=" or op in AUG:
            if e[0] not in ("name", "index"):
                self.fail("';'")
            self.next()
            value = self.expr()
            if e[0] == "name":
                node = ("set", line, e[1], value) if op == "=" else ("aug", line, op[0], e[1], value)
            else:
                node = ("setindex", line, e[1], e[2], value) if op == "=" else \
                    ("augindex", line, op[0], e[1], e[2], value)
            return self.end(node)
        return self.end(("expr", line, e))

    def end(self, node):
        self.expect(";")
        return node

    def if_(self, line):
        cond, then = self.expr(), self.block()
        t = self.peek()
        other = None
        if self.eat("elif"):
            other = [self.if_(t[2])]
        elif self.eat("else"):
            other = self.block()
        return ("if", line, cond, then, other)

    def function(self, line):
        name = self.name()
        self.expect("(")
        params = []
        while not self.eat(")"):
            if params:
                self.expect(",")
            params.append(self.name())
        return ("fn", line, name, params, self.block())


def parse(src):
    return Parser(src).program()


def dump(src):
    from .dump import statement
    return "\n".join(statement(s) for s in parse(src))

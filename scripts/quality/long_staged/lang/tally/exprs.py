"""The expressions of the parser, lowest binding first."""

LEVELS = [("==", "!=", "<", "<=", ">", ">="), ("+", "-"), ("*", "/", "%")]


class Expressions:
    def expr(self):
        left = self.and_()
        while self.eat("or"):
            left = ("or", left, self.and_())
        return left

    def and_(self):
        left = self.not_()
        while self.eat("and"):
            left = ("and", left, self.not_())
        return left

    def not_(self):
        if self.eat("not"):
            return ("not", self.not_())
        return self.binary(0)

    def binary(self, level):
        if level == len(LEVELS):
            return self.unary()
        left = self.binary(level + 1)
        while self.peek()[0] == "op" and self.peek()[1] in LEVELS[level]:
            op = self.next()[1]
            left = ("bin", op, left, self.binary(level + 1))
        return left

    def unary(self):
        if self.eat("-"):
            return ("neg", self.unary())
        e = self.primary()
        while True:
            if self.eat("("):
                e = ("call", e, self.items(")"))
            elif self.eat("["):
                e = ("index", e, self.expr())
                self.expect("]")
            else:
                return e

    def items(self, close):
        out = []
        while not self.eat(close):
            if out:
                self.expect(",")
            out.append(self.expr())
        return out

    def primary(self):
        t = self.peek()
        if t[0] in ("num", "str", "name"):
            self.next()
            return (t[0], t[1])
        for word, value in (("true", True), ("false", False), ("nil", None)):
            if self.eat(word):
                return ("lit", value)
        if self.eat("("):
            e = self.expr()
            self.expect(")")
            return e
        if self.eat("["):
            return ("list", self.items("]"))
        if self.eat("{"):
            pairs = []
            while not self.eat("}"):
                if pairs:
                    self.expect(",")
                key = self.expr()
                self.expect(":")
                pairs.append((key, self.expr()))
            return ("map", pairs)
        self.fail("an expression")

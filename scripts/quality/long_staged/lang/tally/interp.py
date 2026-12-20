"""The tree walker."""
import sys

from . import values as V
from .builtins import Builtin, Env, root
from .parser import parse

MOST_DEPTH = 200


class Function:
    def __init__(self, name, params, body, env):
        self.name, self.params, self.body, self.env = name, params, body, env


class Break(Exception):
    pass


class Continue(Exception):
    pass


class Return(Exception):
    def __init__(self, value):
        self.value = value


class Interp:
    def __init__(self):
        self.out, self.depth = [], 0

    def block(self, statements, env):
        for s in statements:
            try:
                self.statement(s, env)
            except V.Fail as e:
                raise V.TallyError(s[1], str(e), self.out) from None

    def statement(self, s, env):
        kind = s[0]
        if kind == "print":
            self.out.append(V.show(self.eval(s[2], env)))
        elif kind == "expr":
            self.eval(s[2], env)
        elif kind == "let":
            env.declare(s[2], self.eval(s[3], env))
        elif kind == "set":
            value = self.eval(s[3], env)
            env.set(s[2], value)
        elif kind == "aug":
            old = env.get(s[3])
            env.set(s[3], V.binop(s[2], old, self.eval(s[4], env)))
        elif kind == "setindex":
            obj, key = self.eval(s[2], env), self.eval(s[3], env)
            V.put(obj, key, self.eval(s[4], env))
        elif kind == "augindex":
            obj, key = self.eval(s[3], env), self.eval(s[4], env)
            old = V.get(obj, key)
            V.put(obj, key, V.binop(s[2], old, self.eval(s[5], env)))
        elif kind == "block":
            self.block(s[2], Env(env))
        elif kind == "if":
            if V.truthy(self.eval(s[2], env)):
                self.block(s[3], Env(env))
            elif s[4] is not None:
                self.block(s[4], Env(env))
        elif kind == "while":
            while V.truthy(self.eval(s[2], env)):
                if self.once(s[3], Env(env)):
                    break
        elif kind == "for":
            for item in V.iterate(self.eval(s[3], env)):
                if self.once(s[4], Env(env, {s[2]: item})):
                    break
        elif kind == "break":
            raise Break()
        elif kind == "continue":
            raise Continue()
        elif kind == "return":
            raise Return(None if s[2] is None else self.eval(s[2], env))
        elif kind == "fn":
            env.declare(s[2], Function(s[2], s[3], s[4], env))

    def once(self, body, env):
        """One turn of a loop; true when it was broken out of."""
        try:
            self.block(body, env)
        except Continue:
            pass
        except Break:
            return True
        return False

    def eval(self, e, env):
        kind = e[0]
        if kind in ("num", "str", "lit"):
            return e[1]
        if kind == "name":
            return env.get(e[1])
        if kind == "bin":
            return V.binop(e[1], self.eval(e[2], env), self.eval(e[3], env))
        if kind in ("and", "or"):
            left = self.eval(e[1], env)
            return self.eval(e[2], env) if V.truthy(left) == (kind == "and") else left
        if kind == "not":
            return not V.truthy(self.eval(e[1], env))
        if kind == "neg":
            return V.negate(self.eval(e[1], env))
        if kind == "list":
            return [self.eval(x, env) for x in e[1]]
        if kind == "map":
            return V.make_map([(self.eval(k, env), self.eval(v, env)) for k, v in e[1]])
        if kind == "index":
            return V.get(self.eval(e[1], env), self.eval(e[2], env))
        return self.call(self.eval(e[1], env), [self.eval(a, env) for a in e[2]])

    def call(self, fn, args):
        if isinstance(fn, Builtin):
            return fn(args)
        if not isinstance(fn, Function):
            raise V.Fail("not a function")
        if len(args) != len(fn.params):
            raise V.Fail("wrong number of arguments")
        if self.depth >= MOST_DEPTH:
            raise V.Fail("stack overflow")
        self.depth += 1
        try:
            self.block(fn.body, Env(fn.env, dict(zip(fn.params, args))))
        except Return as r:
            return r.value
        finally:
            self.depth -= 1
        return None


def run(src):
    tree = parse(src)
    interp = Interp()
    limit = sys.getrecursionlimit()
    sys.setrecursionlimit(max(limit, 20000))
    try:
        interp.block(tree, root())
    finally:
        sys.setrecursionlimit(limit)
    return interp.out

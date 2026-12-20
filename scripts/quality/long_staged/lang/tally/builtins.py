"""The functions every program has."""
from .values import Fail, show


def need(ok):
    if not ok:
        raise Fail("type error")


def b_len(x):
    need(isinstance(x, (str, list, dict)))
    return len(x)


def b_push(xs, v):
    need(isinstance(xs, list))
    xs.append(v)


def b_pop(xs):
    need(isinstance(xs, list))
    if not xs:
        raise Fail("index out of range")
    return xs.pop()


def b_range(*a):
    need(all(type(x) is int for x in a))
    return list(range(*a))


def b_keys(m):
    need(isinstance(m, dict))
    return sorted(m)


class Builtin:
    def __init__(self, name, fn, arity):
        self.name, self.fn, self.arity = name, fn, arity

    def __call__(self, args):
        if len(args) not in self.arity:
            raise Fail("wrong number of arguments")
        return self.fn(*args)


BUILTINS = {name: Builtin(name, fn, arity) for name, fn, arity in (
    ("len", b_len, (1,)), ("push", b_push, (2,)), ("pop", b_pop, (1,)), ("str", show, (1,)),
    ("range", b_range, (1, 2)), ("keys", b_keys, (1,)))}


class Env:
    def __init__(self, parent=None, names=None):
        self.names = {} if names is None else names
        self.parent = parent

    def declare(self, name, value):
        if name in self.names:
            raise Fail("'%s' already declared" % name)
        self.names[name] = value

    def holder(self, name):
        env = self
        while env is not None:
            if name in env.names:
                return env.names
            env = env.parent
        raise Fail("undefined name '%s'" % name)

    def get(self, name):
        return self.holder(name)[name]

    def set(self, name, value):
        self.holder(name)[name] = value


def root():
    return Env(Env(names=dict(BUILTINS)))

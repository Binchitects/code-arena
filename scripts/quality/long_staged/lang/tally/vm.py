"""The stack machine: tally calls live in a list of frames, never in Python's own stack."""
from . import values as V
from .builtins import Builtin, Env, root
from .compiler import compile_tree
from .parser import parse

MOST_DEPTH = 10000


class Closure:
    def __init__(self, code, env):
        self.code, self.env, self.name = code, env, code.name


class Frame:
    def __init__(self, code, env):
        self.code, self.env, self.ip, self.stack = code, env, 0, []


def compile(src):
    return compile_tree(parse(src))


def instructions(src):
    """Every instruction of the program and of its functions, as (op, arg)."""
    out, todo = [], [compile(src)]
    while todo:
        for op, arg, _ in todo.pop().ins:
            if op == "FUNC":
                todo.append(arg)
                arg = arg.name
            out.append((op, arg))
    return out


def run(src):
    out = []
    frames = [Frame(compile(src), root())]
    while frames:
        f = frames[-1]
        if f.ip >= len(f.code.ins):
            break
        op, arg, line = f.code.ins[f.ip]
        f.ip += 1
        try:
            step(op, arg, f, frames, out)
        except V.Fail as e:
            raise V.TallyError(line, str(e), out) from None
    return out


def step(op, arg, f, frames, out):
    s = f.stack
    if op == "CONST":
        s.append(arg)
    elif op == "LOAD":
        s.append(f.env.get(arg))
    elif op == "DECL":
        f.env.declare(arg, s.pop())
    elif op == "STORE":
        f.env.set(arg, s.pop())
    elif op == "BIN":
        b = s.pop()
        s.append(V.binop(arg, s.pop(), b))
    elif op == "ENTER":
        f.env = Env(f.env)
    elif op == "LEAVE":
        f.env = f.env.parent
    elif op == "POP":
        s.pop()
    elif op == "PRINT":
        out.append(V.show(s.pop()))
    elif op == "JMP":
        f.ip = arg
    elif op == "JFALSE":
        if not V.truthy(s.pop()):
            f.ip = arg
    elif op in ("AND", "OR"):
        if V.truthy(s[-1]) == (op == "OR"):
            f.ip = arg
        else:
            s.pop()
    elif op == "NOT":
        s.append(not V.truthy(s.pop()))
    elif op == "NEG":
        s.append(V.negate(s.pop()))
    elif op == "LIST":
        items = s[len(s) - arg:]
        del s[len(s) - arg:]
        s.append(items)
    elif op == "MAP":
        flat = s[len(s) - 2 * arg:]
        del s[len(s) - 2 * arg:]
        s.append(V.make_map(zip(flat[::2], flat[1::2])))
    elif op == "INDEX":
        k = s.pop()
        s.append(V.get(s.pop(), k))
    elif op == "SETINDEX":
        v, k = s.pop(), s.pop()
        V.put(s.pop(), k, v)
    elif op == "DUP2":
        s.extend(s[-2:])
    elif op == "ITER":
        s.append(iter(V.iterate(s.pop())))
    elif op == "NEXT":
        item = next(s[-1], StopIteration)
        if item is StopIteration:
            f.ip = arg
        else:
            s.append(item)
    elif op == "FUNC":
        s.append(Closure(arg, f.env))
    elif op == "CALL":
        call(arg, f, frames)
    elif op == "RET":
        value = s.pop()
        frames.pop()
        if frames:
            frames[-1].stack.append(value)
    elif op == "BAD":
        raise V.Fail("%s outside loop" % arg)


def call(count, f, frames):
    s = f.stack
    args = s[len(s) - count:]
    del s[len(s) - count:]
    fn = s.pop()
    if isinstance(fn, Builtin):
        s.append(fn(args))
    elif not isinstance(fn, Closure):
        raise V.Fail("not a function")
    elif count != len(fn.code.params):
        raise V.Fail("wrong number of arguments")
    elif len(frames) > MOST_DEPTH:
        raise V.Fail("stack overflow")
    else:
        frames.append(Frame(fn.code, Env(fn.env, dict(zip(fn.code.params, args)))))

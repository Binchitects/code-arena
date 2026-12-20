"""Values and what may be done with them; shared by the interpreter, the machine and the optimizer."""
import json
import math


class Fail(Exception):
    """A runtime error whose line is not known yet."""


class TallyError(Exception):
    def __init__(self, line, message, output=()):
        super().__init__("line %d: %s" % (line, message))
        self.line, self.message, self.output = line, message, list(output)


def number(v):
    return type(v) in (int, float)


def truthy(v):
    return v is not None and v is not False


def equal(a, b):
    if number(a) and number(b):
        return a == b
    if type(a) is not type(b):
        return False
    if isinstance(a, list):
        return len(a) == len(b) and all(equal(x, y) for x, y in zip(a, b))
    if isinstance(a, dict):
        return a.keys() == b.keys() and all(equal(a[k], b[k]) for k in a)
    return a == b


def binop(op, a, b):
    if op in ("==", "!="):
        return equal(a, b) == (op == "==")
    both = number(a) and number(b)
    texts = isinstance(a, str) and isinstance(b, str)
    if op == "+" and (both or texts or isinstance(a, list) and isinstance(b, list)):
        return a + b
    if op in ("<", "<=", ">", ">=") and (both or texts):
        return {"<": a < b, "<=": a <= b, ">": a > b, ">=": a >= b}[op]
    if not both or op in ("<", "<=", ">", ">="):
        raise Fail("type error")
    if op in ("-", "*"):
        return a - b if op == "-" else a * b
    if b == 0:
        raise Fail("division by zero")
    whole = type(a) is int and type(b) is int
    if op == "/":
        if not whole:
            return a / b
        q = abs(a) // abs(b)
        return q if (a < 0) == (b < 0) else -q
    if not whole:
        return math.fmod(a, b)
    r = abs(a) % abs(b)
    return r if a >= 0 else -r


def negate(v):
    if not number(v):
        raise Fail("type error")
    return -v


def place(obj, key):
    """Checks that `obj[key]` can be written."""
    if isinstance(obj, dict):
        if not isinstance(key, str):
            raise Fail("type error")
    elif not isinstance(obj, list) or type(key) is not int:
        raise Fail("type error")
    elif not 0 <= key < len(obj):
        raise Fail("index out of range")


def get(obj, key):
    if isinstance(obj, str):
        if type(key) is not int:
            raise Fail("type error")
        if not 0 <= key < len(obj):
            raise Fail("index out of range")
        return obj[key]
    place(obj, key)
    if isinstance(obj, dict) and key not in obj:
        raise Fail("no such key")
    return obj[key]


def put(obj, key, value):
    place(obj, key)
    obj[key] = value


def make_map(pairs):
    out = {}
    for k, v in pairs:
        if not isinstance(k, str):
            raise Fail("type error")
        out[k] = v
    return out


def iterate(v):
    if isinstance(v, (list, str)):
        return list(v)
    if isinstance(v, dict):
        return sorted(v)
    raise Fail("type error")


def show(v, inside=False):
    if v is None:
        return "nil"
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, str):
        return json.dumps(v) if inside else v
    if number(v):
        return repr(v)
    if isinstance(v, list):
        return "[%s]" % ", ".join(show(x, True) for x in v)
    if isinstance(v, dict):
        return "{%s}" % ", ".join("%s: %s" % (json.dumps(k), show(v[k], True)) for k in sorted(v))
    return "<fn %s>" % v.name

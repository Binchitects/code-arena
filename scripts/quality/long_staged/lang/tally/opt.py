"""Folds what is constant and drops what can never run."""
from . import values as V
from .fmt import unparse
from .parser import parse

CONSTANT = ("num", "str", "lit")


def literal(v):
    if type(v) in (int, float):
        return ("neg", ("num", -v)) if str(v).startswith("-") else ("num", v)
    return ("str", v) if isinstance(v, str) else ("lit", v)


def value(e):
    """(True, v) for a constant expression."""
    if e[0] in CONSTANT:
        return True, e[1]
    if e[0] == "neg" and e[1][0] == "num":
        return True, -e[1][1]
    return False, None


def expr(e):
    kind = e[0]
    if kind in CONSTANT or kind == "name":
        return e
    if kind == "call":
        return ("call", expr(e[1]), [expr(a) for a in e[2]])
    if kind == "list":
        return ("list", [expr(a) for a in e[1]])
    if kind == "map":
        return ("map", [(expr(k), expr(v)) for k, v in e[1]])
    if kind == "index":
        return ("index", expr(e[1]), expr(e[2]))
    if kind in ("and", "or"):
        a, b = expr(e[1]), expr(e[2])
        known, v = value(a)
        if known:
            return b if V.truthy(v) == (kind == "and") else a
        return (kind, a, b)
    if kind == "bin":
        a, b = expr(e[2]), expr(e[3])
        (ka, va), (kb, vb) = value(a), value(b)
        if ka and kb:
            try:
                folded = V.binop(e[1], va, vb)
                # A float the source cannot spell stays an operation.
                if type(folded) is not float or not set(repr(folded)) & set("en"):
                    return literal(folded)
            except (V.Fail, OverflowError):
                pass
        return ("bin", e[1], a, b)
    a = expr(e[1])
    known, v = value(a)
    if known and kind == "not":
        return ("lit", not V.truthy(v))
    if known and V.number(v):
        return literal(-v)
    return (kind, a)


def block(statements):
    out = []
    for s in statements:
        t = statement(s)
        if t is not None:
            out.append(t)
            if t[0] in ("return", "break", "continue"):
                break
    return out


def statement(s):
    kind, line = s[0], s[1]
    if kind == "block":
        return ("block", line, block(s[2]))
    if kind == "if":
        cond = expr(s[2])
        known, v = value(cond)
        other = None if s[4] is None else block(s[4])
        if not known:
            return ("if", line, cond, block(s[3]), other)
        taken = block(s[3]) if V.truthy(v) else other
        return None if taken is None else ("block", line, taken)
    if kind == "while":
        cond = expr(s[2])
        known, v = value(cond)
        return None if known and not V.truthy(v) else ("while", line, cond, block(s[3]))
    if kind == "for":
        return ("for", line, s[2], expr(s[3]), block(s[4]))
    if kind == "fn":
        return ("fn", line, s[2], s[3], block(s[4]))
    if kind in ("let", "set"):
        return (kind, line, s[2], expr(s[3]))
    if kind == "aug":
        return (kind, line, s[2], s[3], expr(s[4]))
    if kind == "augindex":
        return (kind, line, s[2]) + tuple(expr(e) for e in s[3:])
    if kind == "return":
        return (kind, line, None if s[2] is None else expr(s[2]))
    return (kind, line) + tuple(expr(e) for e in s[2:])


def optimize(src):
    return unparse(block(parse(src)))

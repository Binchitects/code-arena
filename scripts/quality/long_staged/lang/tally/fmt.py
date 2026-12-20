"""The tree back to source, the one canonical way."""
import json

from .parser import parse

PREC = {"or": 1, "and": 2, "not": 3, "==": 4, "!=": 4, "<": 4, "<=": 4, ">": 4, ">=": 4, "+": 5, "-": 5, "*": 6,
        "/": 6, "%": 6, "neg": 7}


def string(s):
    return '"%s"' % s.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n").replace("\t", "\\t")


def expr(e, least=0):
    kind = e[0]
    if kind == "num":
        return repr(e[1]) if e[1] < 1e16 or type(e[1]) is int else "%.1f" % e[1]
    if kind == "str":
        return string(e[1])
    if kind == "lit":
        return json.dumps(e[1]).replace("null", "nil")
    if kind == "name":
        return e[1]
    if kind == "list":
        return "[%s]" % ", ".join(expr(x) for x in e[1])
    if kind == "map":
        return "{%s}" % ", ".join("%s: %s" % (expr(k), expr(v)) for k, v in e[1])
    if kind == "call":
        return "%s(%s)" % (expr(e[1], 8), ", ".join(expr(x) for x in e[2]))
    if kind == "index":
        return "%s[%s]" % (expr(e[1], 8), expr(e[2]))
    if kind in ("not", "neg"):
        p = PREC[kind]
        text = ("not " if kind == "not" else "-") + expr(e[1], p)
    else:
        op, a, b = (e[1], e[2], e[3]) if kind == "bin" else (kind, e[1], e[2])
        p = PREC[op]
        text = "%s %s %s" % (expr(a, p), op, expr(b, p + 1))
    return "(%s)" % text if p < least else text


def block(head, statements, pad):
    if not statements:
        return [pad + head + "{}"]
    return [pad + head + "{"] + lines(statements, pad + "    ") + [pad + "}"]


def lines(statements, pad):
    out = []
    for s in statements:
        out += statement(s, pad)
    return out


def if_(s, head, pad):
    out = block("%s %s " % (head, expr(s[2])), s[3], pad)
    other = s[4]
    if other is None:
        return out
    if len(other) == 1 and other[0][0] == "if":
        rest = if_(other[0], "elif", pad)
    else:
        rest = block("else ", other, pad)
    if s[3]:
        out.pop()
        return out + [pad + "} " + rest[0][len(pad):]] + rest[1:]
    out[-1] += " " + rest[0][len(pad):]
    return out + rest[1:]


def statement(s, pad):
    kind = s[0]
    if kind == "block":
        return block("", s[2], pad)
    if kind == "if":
        return if_(s, "if", pad)
    if kind == "while":
        return block("while %s " % expr(s[2]), s[3], pad)
    if kind == "for":
        return block("for %s in %s " % (s[2], expr(s[3])), s[4], pad)
    if kind == "fn":
        return block("fn %s(%s) " % (s[2], ", ".join(s[3])), s[4], pad)
    if kind == "let":
        text = "let %s = %s" % (s[2], expr(s[3]))
    elif kind == "set":
        text = "%s = %s" % (s[2], expr(s[3]))
    elif kind == "aug":
        text = "%s %s= %s" % (s[3], s[2], expr(s[4]))
    elif kind == "setindex":
        text = "%s[%s] = %s" % (expr(s[2], 8), expr(s[3]), expr(s[4]))
    elif kind == "augindex":
        text = "%s[%s] %s= %s" % (expr(s[3], 8), expr(s[4]), s[2], expr(s[5]))
    elif kind == "print":
        text = "print " + expr(s[2])
    elif kind == "expr":
        text = expr(s[2])
        if text.startswith("{"):
            text = "(%s)" % text
    elif kind == "return":
        text = "return" if s[2] is None else "return " + expr(s[2])
    else:
        text = kind
    return [pad + text + ";"]


def unparse(tree):
    return "".join(line + "\n" for line in lines(tree, ""))


def format(src):
    return unparse(parse(src))

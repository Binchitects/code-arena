"""The tree as s-expressions."""
import json


def expr(e):
    kind = e[0]
    if kind == "num":
        return repr(e[1])
    if kind == "str":
        return json.dumps(e[1])
    if kind == "lit":
        return {True: "true", False: "false", None: "nil"}[e[1]]
    if kind == "name":
        return e[1]
    if kind == "bin":
        return "(%s %s %s)" % (e[1], expr(e[2]), expr(e[3]))
    if kind == "call":
        return form("call", [expr(e[1])] + [expr(a) for a in e[2]])
    if kind == "list":
        return form("list", [expr(a) for a in e[1]])
    if kind == "map":
        return form("map", [expr(x) for pair in e[1] for x in pair])
    return form(kind, [expr(a) for a in e[1:]])


def form(head, parts):
    return "(%s)" % " ".join([head] + parts)


def body(statements):
    return form("do", [statement(s) for s in statements])


def statement(s):
    kind = s[0]
    if kind in ("break", "continue"):
        return "(%s)" % kind
    if kind == "block":
        return body(s[2])
    if kind == "let":
        return "(let %s %s)" % (s[2], expr(s[3]))
    if kind == "set":
        return "(set %s %s)" % (s[2], expr(s[3]))
    if kind == "aug":
        return "(aug %s %s %s)" % (s[2], s[3], expr(s[4]))
    if kind == "setindex":
        return form("setindex", [expr(x) for x in s[2:]])
    if kind == "augindex":
        return form("augindex", [s[2]] + [expr(x) for x in s[3:]])
    if kind == "if":
        return form("if", [expr(s[2]), body(s[3])] + ([body(s[4])] if s[4] is not None else []))
    if kind == "while":
        return form("while", [expr(s[2]), body(s[3])])
    if kind == "for":
        return form("for", [s[2], expr(s[3]), body(s[4])])
    if kind == "fn":
        return form("fn", [s[2], "(%s)" % " ".join(s[3]), body(s[4])])
    if kind == "return":
        return form("return", [] if s[2] is None else [expr(s[2])])
    return form(kind, [expr(s[2])])

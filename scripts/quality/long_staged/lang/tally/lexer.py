"""Source text to tokens: (kind, value, line, col)."""
import re

KEYWORDS = {"let", "if", "elif", "else", "while", "break", "continue", "fn", "return", "print", "true", "false",
            "nil", "and", "or", "not", "for", "in"}
TOKEN = re.compile(r"(?P<ws>[ \t\r]+|#[^\n]*)|(?P<nl>\n)|(?P<num>\d+(\.\d+)?)|(?P<name>[A-Za-z_]\w*)"
                   r"|(?P<op>==|!=|<=|>=|\+=|-=|\*=|/=|%=|[-+*/%<>=(){}\[\],;:])")
ESCAPES = {"n": "\n", "t": "\t", '"': '"', "\\": "\\"}


class LexError(Exception):
    pass


def string(src, i, line, col):
    out, j = [], i + 1
    while j < len(src) and src[j] != "\n":
        if src[j] == '"':
            return "".join(out), j + 1
        if src[j] == "\\":
            if j + 1 >= len(src) or src[j + 1] == "\n":
                break
            if src[j + 1] not in ESCAPES:
                raise LexError("%d:%d: bad escape" % (line, col + j - i))
            out.append(ESCAPES[src[j + 1]])
            j += 2
        else:
            out.append(src[j])
            j += 1
    raise LexError("%d:%d: unterminated string" % (line, col))


def tokenize(src):
    tokens, i, line, start = [], 0, 1, 0
    while i < len(src):
        col = i - start + 1
        if src[i] == '"':
            value, i = string(src, i, line, col)
            tokens.append(("str", value, line, col))
            continue
        m = TOKEN.match(src, i)
        if not m:
            raise LexError("%d:%d: unexpected character '%s'" % (line, col, src[i]))
        i, kind, text = m.end(), m.lastgroup, m.group()
        if kind == "nl":
            line, start = line + 1, i
        elif kind == "num":
            tokens.append(("num", float(text) if "." in text else int(text), line, col))
        elif kind == "name":
            tokens.append(("kw" if text in KEYWORDS else "name", text, line, col))
        elif kind == "op":
            tokens.append(("op", text, line, col))
    tokens.append(("eof", "", line, i - start + 1))
    return tokens

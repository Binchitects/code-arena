PACKAGE = "tally"
TITLE = "the lexer"
SPEC = r'''
Build `tally/`, a small scripting language: a Python 3 package, standard library only. This project has 9 stages;
each adds to the ones before, and every earlier stage keeps being checked. No module of the package may have more than
200 lines, so split the work into files.

`tally.lexer.tokenize(src)` returns a list of tuples `(kind, value, line, col)`, line and col from 1, ending with
`("eof", "", line, col)`. Also `from tally import LexError`.

- Spaces, tabs, carriage returns, newlines and comments (`#` to the end of the line) separate tokens and give none.
- kind "num": `12` (value int) or `12.5` (value float). A `.` needs digits on both sides.
- kind "str": double quotes, escapes `\n` `\t` `\"` `\\`; the value is the decoded text. A string ends on its line.
- kind "name": `[A-Za-z_][A-Za-z0-9_]*`, except the keywords, whose kind is "kw": let if elif else while break
  continue fn return print true false nil and or not for in.
- kind "op", the longest first: `== != <= >= += -= *= /= %=` and `+ - * / % < > = ( ) { } [ ] , ; :`.
- Errors raise `LexError` whose str() is `LINE:COL: unexpected character 'X'`, `LINE:COL: unterminated string` (at the
  opening quote) or `LINE:COL: bad escape` (at the backslash).
'''


def lex(src):
    from tally.lexer import tokenize
    return tokenize(src)


def pairs(src):
    return [(t[0], t[1]) for t in lex(src)]


@check
def numbers_and_names():
    eq(pairs("x1 12 3.25 _a"), [("name", "x1"), ("num", 12), ("num", 3.25), ("name", "_a"), ("eof", "")])
    eq(type(lex("7")[0][1]), int)
    eq(type(lex("7.0")[0][1]), float)


@check
def keywords():
    words = "let if elif else while break continue fn return print true false nil and or not for in".split()
    eq(pairs(" ".join(words)), [("kw", w) for w in words] + [("eof", "")])
    eq(pairs("lets iffy")[0], ("name", "lets"))


@check
def operators():
    text = "== != <= >= += -= *= /= %= + - * / % < > = ( ) { } [ ] , ; :"
    eq(pairs(text), [("op", w) for w in text.split()] + [("eof", "")])
    eq(pairs("a<=-1==b")[1:4], [("op", "<="), ("op", "-"), ("num", 1)])


@check
def positions():
    got = lex("let a = 1;\n  # note\n  print a;")
    eq(got[0], ("kw", "let", 1, 1))
    eq(got[4], ("op", ";", 1, 10))
    eq(got[5], ("kw", "print", 3, 3))
    eq(got[-1], ("eof", "", 3, 11))


@check
def strings():
    eq(pairs(r'"a\n\t\"b\\" "#not a comment"')[:2], [("str", 'a\n\t"b\\'), ("str", "#not a comment")])
    eq(pairs('""')[0], ("str", ""))


@check
def lex_errors():
    from tally import LexError
    raises(LexError, "1:3: unexpected character '@'", lex, "a @")
    raises(LexError, "2:1: unterminated string", lex, 'x\n"abc')
    raises(LexError, "1:1: unterminated string", lex, '"abc\n"')
    raises(LexError, "1:3: bad escape", lex, r'"a\q"')
    raises(LexError, "1:2: unexpected character '.'", lex, "1.")

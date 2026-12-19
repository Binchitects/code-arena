"""minidb: a small SQL database engine in plain Python (the reference for SPEC.md)."""

import json
import math
import re
from decimal import Decimal, ROUND_HALF_UP

__all__ = ["Database", "DbError"]


class DbError(Exception):
    pass


KEYWORDS = set("""SELECT DISTINCT FROM WHERE GROUP BY HAVING ORDER ASC DESC NULLS FIRST LAST LIMIT OFFSET AS AND OR
NOT NULL IS IN LIKE BETWEEN CASE WHEN THEN ELSE END CAST EXISTS JOIN INNER LEFT OUTER CROSS ON INSERT INTO VALUES
UPDATE SET DELETE CREATE TABLE INDEX UNIQUE DROP ALTER ADD COLUMN RENAME TO IF PRIMARY KEY DEFAULT BEGIN COMMIT
ROLLBACK TRANSACTION""".split())
TYPES = ("INTEGER", "TEXT", "REAL")
AGGS = ("COUNT", "SUM", "AVG", "MIN", "MAX", "GROUP_CONCAT")
FUNCS = {"UPPER": (1, 1), "LOWER": (1, 1), "LENGTH": (1, 1), "SUBSTR": (2, 3), "TRIM": (1, 1), "REPLACE": (3, 3),
         "ABS": (1, 1), "ROUND": (1, 2), "COALESCE": (2, 99), "IFNULL": (2, 2)}
DIGITS = "0123456789"


# ------------------------------------------------------------------------------------------------------- values

def totext(v):
    if isinstance(v, str):
        return v
    if isinstance(v, float):
        return repr(v)
    return str(v)


def truth(v):
    if v is None:
        return None
    if isinstance(v, str):
        return v != ""
    return v != 0


def compare(a, b):
    ta, tb = isinstance(a, str), isinstance(b, str)
    if ta != tb:
        return 1 if ta else -1
    return (a > b) - (a < b)


def sortkey(v):
    return (0, v) if not isinstance(v, str) else (1, v)


def num(v):
    if isinstance(v, str):
        raise DbError("cannot do arithmetic on text")
    return v


def arith(op, a, b):
    if a is None or b is None:
        return None
    a, b = num(a), num(b)
    if op == "+":
        return a + b
    if op == "-":
        return a - b
    if op == "*":
        return a * b
    if b == 0:
        return None
    if isinstance(a, int) and isinstance(b, int):
        q = abs(a) // abs(b)
        if (a < 0) != (b < 0):
            q = -q
        return q if op == "/" else a - b * q
    return a / b if op == "/" else math.fmod(a, b)


def round_half_away(x, n):
    x = float(x)
    if math.isinf(x) or math.isnan(x) or abs(x) >= 1e15:
        return x
    d = Decimal(repr(x)).quantize(Decimal(1).scaleb(-n), rounding=ROUND_HALF_UP)
    return float(d)


def cast(v, ty):
    if v is None:
        return None
    if ty == "TEXT":
        return totext(v)
    if ty == "REAL":
        if isinstance(v, str):
            try:
                return float(v.strip())
            except ValueError:
                return 0.0
        return float(v)
    if isinstance(v, str):
        s = v.strip()
        try:
            return int(s)
        except ValueError:
            try:
                return int(float(s))
            except (ValueError, OverflowError):
                return 0
    return int(v)


def literal_text(v):
    if v is None:
        return "NULL"
    if isinstance(v, str):
        return "'" + v.replace("'", "''") + "'"
    return totext(v)


_like_cache = {}


def like(value, pattern):
    rx = _like_cache.get(pattern)
    if rx is None:
        parts = []
        for ch in pattern:
            parts.append(".*" if ch == "%" else "." if ch == "_" else re.escape(ch))
        rx = _like_cache[pattern] = re.compile("".join(parts), re.IGNORECASE | re.ASCII | re.DOTALL)
    return rx.fullmatch(value) is not None


# ---------------------------------------------------------------------------------------------------- tokenizer

class Tok:
    __slots__ = ("kind", "val", "start", "end")

    def __init__(self, kind, val, start, end):
        self.kind, self.val, self.start, self.end = kind, val, start, end


def tokenize(sql):
    toks, i, n = [], 0, len(sql)
    while i < n:
        c = sql[i]
        if c.isspace():
            i += 1
            continue
        if sql.startswith("--", i):
            j = sql.find("\n", i)
            i = n if j < 0 else j + 1
            continue
        if sql.startswith("/*", i):
            j = sql.find("*/", i + 2)
            if j < 0:
                raise DbError("unterminated comment")
            i = j + 2
            continue
        start = i
        if c in DIGITS or (c == "." and i + 1 < n and sql[i + 1] in DIGITS):
            j = i
            while j < n and sql[j] in DIGITS:
                j += 1
            real = False
            if j < n and sql[j] == ".":
                real = True
                j += 1
                while j < n and sql[j] in DIGITS:
                    j += 1
            if j < n and sql[j] in "eE":
                k = j + 1
                if k < n and sql[k] in "+-":
                    k += 1
                if k < n and sql[k] in DIGITS:
                    real = True
                    j = k
                    while j < n and sql[j] in DIGITS:
                        j += 1
            text = sql[i:j]
            toks.append(Tok("num", float(text) if real else int(text), start, j))
            i = j
            continue
        if c == "'":
            j, buf = i + 1, []
            while True:
                if j >= n:
                    raise DbError("unterminated string")
                if sql[j] == "'":
                    if j + 1 < n and sql[j + 1] == "'":
                        buf.append("'")
                        j += 2
                        continue
                    break
                buf.append(sql[j])
                j += 1
            toks.append(Tok("str", "".join(buf), start, j + 1))
            i = j + 1
            continue
        if c == '"':
            j = sql.find('"', i + 1)
            if j < 0:
                raise DbError("unterminated identifier")
            toks.append(Tok("id", sql[i + 1:j], start, j + 1))
            i = j + 1
            continue
        if c.isalpha() or c == "_":
            j = i
            while j < n and (sql[j].isalnum() or sql[j] == "_"):
                j += 1
            w = sql[i:j]
            if w.upper() in KEYWORDS:
                toks.append(Tok("kw", w.upper(), start, j))
            else:
                toks.append(Tok("id", w, start, j))
            i = j
            continue
        two = sql[i:i + 2]
        if two in ("<=", ">=", "!=", "<>", "==", "||"):
            toks.append(Tok("op", two, start, i + 2))
            i += 2
            continue
        if c in "+-*/%=<>(),.;?":
            toks.append(Tok("op", c, start, i + 1))
            i += 1
            continue
        raise DbError("unexpected character: " + c)
    return toks


def split_tokens(toks, n):
    """Splits a token list on `;` into statements (each ending with an eof token); empty ones are dropped."""
    out, cur = [], []
    for t in toks:
        if t.kind == "op" and t.val == ";":
            if cur:
                out.append(cur + [Tok("eof", None, t.start, t.start)])
            cur = []
        else:
            cur.append(t)
    if cur:
        out.append(cur + [Tok("eof", None, n, n)])
    return out


# ------------------------------------------------------------------------------------------------------- parser

class Select:
    __slots__ = ("distinct", "items", "frm", "joins", "where", "group", "having", "order", "limit", "offset")


class Parser:
    def __init__(self, toks, sql):
        self.t, self.p, self.sql, self.nparams = toks, 0, sql, 0

    def peek(self, k=0):
        return self.t[min(self.p + k, len(self.t) - 1)]

    def iskw(self, *ws, k=0):
        t = self.peek(k)
        return t.kind == "kw" and t.val in ws

    def isop(self, *ops, k=0):
        t = self.peek(k)
        return t.kind == "op" and t.val in ops

    def kw(self, w):
        if self.iskw(w):
            self.p += 1
            return True
        return False

    def op(self, o):
        if self.isop(o):
            self.p += 1
            return True
        return False

    def need_kw(self, w):
        if not self.kw(w):
            self.error()

    def need_op(self, o):
        if not self.op(o):
            self.error()

    def error(self):
        t = self.peek()
        near = "end of input" if t.kind == "eof" else self.sql[t.start:t.end]
        raise DbError('syntax error near "%s"' % near)

    def ident(self):
        t = self.peek()
        if t.kind != "id":
            self.error()
        self.p += 1
        return t.val

    # statements
    def statement(self):
        if self.iskw("SELECT"):
            st = ("select", self.select())
        elif self.kw("INSERT"):
            st = self.insert()
        elif self.kw("UPDATE"):
            st = self.update()
        elif self.kw("DELETE"):
            self.need_kw("FROM")
            name = self.ident()
            where = self.expr() if self.kw("WHERE") else None
            st = ("delete", name, where)
        elif self.kw("CREATE"):
            st = self.create()
        elif self.kw("DROP"):
            what = "table" if self.kw("TABLE") else "index" if self.kw("INDEX") else self.error()
            ifx = False
            if self.kw("IF"):
                self.need_kw("EXISTS")
                ifx = True
            st = ("drop", what, self.ident(), ifx)
        elif self.kw("ALTER"):
            self.need_kw("TABLE")
            name = self.ident()
            if self.kw("RENAME"):
                self.need_kw("TO")
                st = ("rename", name, self.ident())
            elif self.kw("ADD"):
                self.kw("COLUMN")
                st = ("addcol", name, self.coldef())
            else:
                self.error()
        elif self.kw("BEGIN") or self.kw("COMMIT") or self.kw("ROLLBACK"):
            st = (self.t[self.p - 1].val.lower(),)
            self.kw("TRANSACTION")
        else:
            self.error()
        if self.peek().kind != "eof":
            self.error()
        return st

    def create(self):
        if self.kw("TABLE"):
            ifx = False
            if self.kw("IF"):
                self.need_kw("NOT")
                self.need_kw("EXISTS")
                ifx = True
            name = self.ident()
            self.need_op("(")
            cols = [self.coldef()]
            while self.op(","):
                cols.append(self.coldef())
            self.need_op(")")
            return ("create", name, cols, ifx)
        unique = self.kw("UNIQUE")
        self.need_kw("INDEX")
        ifx = False
        if self.kw("IF"):
            self.need_kw("NOT")
            self.need_kw("EXISTS")
            ifx = True
        name = self.ident()
        self.need_kw("ON")
        table = self.ident()
        self.need_op("(")
        cols = [self.ident()]
        while self.op(","):
            cols.append(self.ident())
        self.need_op(")")
        return ("index", name, table, cols, unique, ifx)

    def coldef(self):
        name = self.ident()
        t = self.peek()
        if t.kind != "id":
            self.error()
        self.p += 1
        ty = t.val.upper()
        if ty not in TYPES:
            raise DbError("unknown type: " + t.val)
        c = Column(name, ty)
        while True:
            if self.kw("PRIMARY"):
                self.need_kw("KEY")
                c.pk = True
            elif self.kw("NOT"):
                self.need_kw("NULL")
                c.notnull = True
            elif self.kw("DEFAULT"):
                t = self.peek()
                neg = self.op("-")
                t = self.peek()
                if t.kind == "num":
                    c.default = -t.val if neg else t.val
                elif neg:
                    self.error()
                elif t.kind == "str":
                    c.default = t.val
                elif t.kind == "kw" and t.val == "NULL":
                    c.default = None
                else:
                    self.error()
                self.p += 1
            else:
                return c

    def insert(self):
        self.need_kw("INTO")
        name = self.ident()
        cols = None
        if self.isop("(") and not self.iskw("SELECT", k=1):
            self.p += 1
            cols = [self.ident()]
            while self.op(","):
                cols.append(self.ident())
            self.need_op(")")
        if self.kw("VALUES"):
            rows = []
            while True:
                self.need_op("(")
                row = [self.expr()]
                while self.op(","):
                    row.append(self.expr())
                self.need_op(")")
                rows.append(row)
                if not self.op(","):
                    break
            return ("insert", name, cols, rows, None)
        if self.iskw("SELECT"):
            return ("insert", name, cols, None, self.select())
        self.error()

    def update(self):
        name = self.ident()
        self.need_kw("SET")
        sets = []
        while True:
            col = self.ident()
            self.need_op("=")
            sets.append((col, self.expr()))
            if not self.op(","):
                break
        where = self.expr() if self.kw("WHERE") else None
        return ("update", name, sets, where)

    def select(self):
        self.need_kw("SELECT")
        s = Select()
        s.distinct = self.kw("DISTINCT")
        s.items = [self.result_col()]
        while self.op(","):
            s.items.append(self.result_col())
        s.frm, s.joins, s.where, s.group, s.having, s.order, s.limit, s.offset = None, [], None, [], None, [], None, None
        if self.kw("FROM"):
            s.frm = self.table_ref()
            while True:
                if self.op(","):
                    s.joins.append(("cross", self.table_ref(), None))
                    continue
                if self.kw("CROSS"):
                    self.need_kw("JOIN")
                    s.joins.append(("cross", self.table_ref(), None))
                    continue
                if self.kw("LEFT"):
                    self.kw("OUTER")
                    self.need_kw("JOIN")
                    ref = self.table_ref()
                    self.need_kw("ON")
                    s.joins.append(("left", ref, self.expr()))
                    continue
                if self.kw("INNER") or self.iskw("JOIN"):
                    self.need_kw("JOIN")
                    ref = self.table_ref()
                    s.joins.append(("inner", ref, self.expr() if self.kw("ON") else None))
                    continue
                break
        if self.kw("WHERE"):
            s.where = self.expr()
        if self.kw("GROUP"):
            self.need_kw("BY")
            s.group = [self.expr()]
            while self.op(","):
                s.group.append(self.expr())
        if self.kw("HAVING"):
            s.having = self.expr()
        if self.kw("ORDER"):
            self.need_kw("BY")
            while True:
                e = self.expr()
                desc = False
                if self.kw("DESC"):
                    desc = True
                else:
                    self.kw("ASC")
                nulls_first = not desc
                if self.kw("NULLS"):
                    if self.kw("FIRST"):
                        nulls_first = True
                    elif self.kw("LAST"):
                        nulls_first = False
                    else:
                        self.error()
                s.order.append((e, desc, nulls_first))
                if not self.op(","):
                    break
        if self.kw("LIMIT"):
            s.limit = self.expr()
            if self.kw("OFFSET"):
                s.offset = self.expr()
        return s

    def result_col(self):
        if self.op("*"):
            return ("star", None)
        if self.peek().kind == "id" and self.isop(".", k=1) and self.isop("*", k=2):
            q = self.ident()
            self.p += 2
            return ("star", q)
        start = self.peek().start
        e = self.expr()
        text = self.sql[start:self.t[self.p - 1].end]
        alias = None
        if self.kw("AS"):
            alias = self.ident()
        elif self.peek().kind == "id":
            alias = self.ident()
        return ("item", e, alias, text)

    def table_ref(self):
        if self.op("("):
            s = self.select()
            self.need_op(")")
            self.kw("AS")
            return ("sub", s, self.ident())
        name = self.ident()
        alias = None
        if self.kw("AS"):
            alias = self.ident()
        elif self.peek().kind == "id":
            alias = self.ident()
        return ("table", name, alias)

    # expressions
    def expr(self):
        a = self.and_()
        while self.kw("OR"):
            a = ("or", a, self.and_())
        return a

    def and_(self):
        a = self.not_()
        while self.kw("AND"):
            a = ("and", a, self.not_())
        return a

    def not_(self):
        if self.kw("NOT"):
            return ("not", self.not_())
        return self.cmp()

    def cmp(self):
        a = self.add()
        while True:
            t = self.peek()
            if t.kind == "op" and t.val in ("=", "==", "!=", "<>", "<", "<=", ">", ">="):
                self.p += 1
                op = {"==": "=", "<>": "!="}.get(t.val, t.val)
                a = ("cmp", op, a, self.add())
            elif self.kw("IS"):
                neg = self.kw("NOT")
                self.need_kw("NULL")
                a = ("isnull", a, neg)
            else:
                neg = False
                if self.iskw("NOT") and self.iskw("IN", "LIKE", "BETWEEN", k=1):
                    self.p += 1
                    neg = True
                if self.kw("IN"):
                    self.need_op("(")
                    if self.iskw("SELECT"):
                        s = self.select()
                        self.need_op(")")
                        a = ("insub", a, s, neg)
                    else:
                        items = [self.expr()]
                        while self.op(","):
                            items.append(self.expr())
                        self.need_op(")")
                        a = ("in", a, items, neg)
                elif self.kw("LIKE"):
                    a = ("like", a, self.add(), neg)
                elif self.kw("BETWEEN"):
                    lo = self.add()
                    self.need_kw("AND")
                    a = ("between", a, lo, self.add(), neg)
                else:
                    if neg:
                        self.error()
                    return a

    def add(self):
        a = self.mul()
        while self.isop("+", "-"):
            op = self.t[self.p].val
            self.p += 1
            a = ("arith", op, a, self.mul())
        return a

    def mul(self):
        a = self.concat()
        while self.isop("*", "/", "%"):
            op = self.t[self.p].val
            self.p += 1
            a = ("arith", op, a, self.concat())
        return a

    def concat(self):
        a = self.unary()
        while self.op("||"):
            a = ("concat", a, self.unary())
        return a

    def unary(self):
        if self.op("-"):
            e = self.unary()
            if e[0] == "lit" and isinstance(e[1], (int, float)) and not isinstance(e[1], str):
                return ("lit", -e[1])
            return ("neg", e)
        if self.op("+"):
            return self.unary()
        return self.primary()

    def primary(self):
        t = self.peek()
        if t.kind in ("num", "str"):
            self.p += 1
            return ("lit", t.val)
        if t.kind == "op":
            if t.val == "?":
                self.p += 1
                self.nparams += 1
                return ("param", self.nparams - 1)
            if t.val == "(":
                self.p += 1
                if self.iskw("SELECT"):
                    s = self.select()
                    self.need_op(")")
                    return ("sub", s)
                e = self.expr()
                self.need_op(")")
                return e
            self.error()
        if t.kind == "kw":
            if self.kw("NULL"):
                return ("lit", None)
            if self.kw("EXISTS"):
                self.need_op("(")
                s = self.select()
                self.need_op(")")
                return ("exists", s)
            if self.kw("CASE"):
                whens = []
                while self.kw("WHEN"):
                    w = self.expr()
                    self.need_kw("THEN")
                    whens.append((w, self.expr()))
                if not whens:
                    self.error()
                other = self.expr() if self.kw("ELSE") else ("lit", None)
                self.need_kw("END")
                return ("case", whens, other)
            if self.kw("CAST"):
                self.need_op("(")
                e = self.expr()
                self.need_kw("AS")
                ty = self.ident().upper()
                if ty not in TYPES:
                    raise DbError("unknown type: " + ty)
                self.need_op(")")
                return ("cast", e, ty)
            self.error()
        if t.kind == "id":
            self.p += 1
            if self.op("("):
                name = t.val.upper()
                if name in AGGS:
                    if name == "COUNT" and self.op("*"):
                        self.need_op(")")
                        return ("agg", name, None, False, None)
                    distinct = self.kw("DISTINCT")
                    arg = self.expr()
                    extra = None
                    if self.op(","):
                        extra = self.expr()
                        if name != "GROUP_CONCAT":
                            raise DbError("wrong number of arguments to function " + name)
                    self.need_op(")")
                    return ("agg", name, arg, distinct, extra)
                args = []
                if not self.isop(")"):
                    args.append(self.expr())
                    while self.op(","):
                        args.append(self.expr())
                self.need_op(")")
                return ("func", name, args)
            if self.op("."):
                return ("col", t.val, self.ident())
            return ("col", None, t.val)
        self.error()


# ------------------------------------------------------------------------------------------------------ storage

class Column:
    def __init__(self, name, ty):
        self.name, self.type, self.pk, self.notnull, self.default = name, ty, False, False, None

    def sql(self):
        s = self.name + " " + self.type
        if self.pk:
            s += " PRIMARY KEY"
        if self.notnull:
            s += " NOT NULL"
        if self.default is not None:
            s += " DEFAULT " + literal_text(self.default)
        return s


class Index:
    def __init__(self, name, table, cols, unique, pos):
        self.name, self.table, self.cols, self.unique, self.pos = name, table, cols, unique, pos
        self.map = {}

    def key(self, row):
        return tuple(row[p] for p in self.pos)

    def add(self, rid, row):
        self.map.setdefault(self.key(row), set()).add(rid)

    def remove(self, rid, row):
        k = self.key(row)
        s = self.map.get(k)
        if s is not None:
            s.discard(rid)
            if not s:
                del self.map[k]

    def clash(self, row):
        k = self.key(row)
        return None not in k and len(self.map.get(k, ())) > 1

    def message(self):
        return "UNIQUE constraint failed: " + ", ".join(self.table.name + "." + c for c in self.cols)

    def sql(self):
        return "CREATE %sINDEX %s ON %s (%s);" % ("UNIQUE " if self.unique else "", self.name, self.table.name,
                                                 ", ".join(self.cols))


class Table:
    def __init__(self, name, cols):
        self.name, self.cols, self.rows, self.next_id, self.unsorted = name, cols, {}, 1, False
        self.indexes = []
        for i, c in enumerate(cols):
            if c.pk:
                self.indexes.append(Index(None, self, [c.name], True, [i]))

    def names(self):
        return [c.name for c in self.cols]

    def scan(self):
        if self.unsorted:
            self.rows = dict(sorted(self.rows.items()))
            self.unsorted = False
        return self.rows

    def sql(self):
        return "CREATE TABLE %s (%s);" % (self.name, ", ".join(c.sql() for c in self.cols))


class Scope:
    __slots__ = ("sources", "outer")

    def __init__(self, sources, outer):
        self.sources, self.outer = sources, outer

    def resolve(self, q, name):
        s, d = self, 0
        while s is not None:
            hits = [(i, j) for i, (qual, cols) in enumerate(s.sources) if q is None or qual == q
                    for j, c in enumerate(cols) if c == name]
            if len(hits) > 1 and q is None:
                raise DbError("ambiguous column name: " + name)
            if hits:
                return ("ref", d, hits[0][0], hits[0][1])
            s, d = s.outer, d + 1
        raise DbError("no such column: " + (q + "." + name if q else name))


class Env:
    __slots__ = ("parts", "outer", "group", "scope")

    def __init__(self, parts, outer, group, scope):
        self.parts, self.outer, self.group, self.scope = parts, outer, group, scope


def has_agg(e):
    if not isinstance(e, tuple):
        if isinstance(e, list):
            return any(has_agg(x) for x in e)
        return False
    if e[0] == "agg":
        return True
    if e[0] in ("sub", "exists"):
        return False
    if e[0] == "insub":
        return has_agg(e[1])
    return any(has_agg(x) for x in e[1:])


# ----------------------------------------------------------------------------------------------------- database

class Database:
    def __init__(self):
        self.tables = {}
        self.indexes = {}
        self.log = []
        self.in_transaction = False
        self.columns = []
        self.changes = 0
        self._params = ()

    # public API
    def execute(self, sql, params=()):
        stmts = split_tokens(tokenize(sql), len(sql))
        if len(stmts) > 1:
            raise DbError("only one statement may be executed at a time")
        if not stmts:
            self.columns, self.changes = [], 0
            return []
        return self._run(stmts[0], sql, params)

    def executescript(self, sql):
        result = []
        for toks in split_tokens(tokenize(sql), len(sql)):
            result = self._run(toks, sql, ())
        return result

    def save(self, path):
        if self.in_transaction:
            raise DbError("cannot save inside a transaction")
        data = {"tables": [], "indexes": []}
        for t in self.tables.values():
            data["tables"].append({
                "name": t.name,
                "columns": [{"name": c.name, "type": c.type, "pk": c.pk, "notnull": c.notnull, "default": c.default}
                            for c in t.cols],
                "rows": list(t.scan().values())})
        for ix in self.indexes.values():
            data["indexes"].append({"name": ix.name, "table": ix.table.name, "columns": ix.cols, "unique": ix.unique})
        with open(path, "w") as f:
            json.dump(data, f)

    @classmethod
    def load(cls, path):
        with open(path) as f:
            data = json.load(f)
        db = cls()
        for td in data["tables"]:
            cols = []
            for cd in td["columns"]:
                c = Column(cd["name"], cd["type"])
                c.pk, c.notnull, c.default = cd["pk"], cd["notnull"], cd["default"]
                cols.append(c)
            t = Table(td["name"], cols)
            for row in td["rows"]:
                rid = t.next_id
                t.next_id += 1
                t.rows[rid] = list(row)
                for ix in t.indexes:
                    ix.add(rid, t.rows[rid])
            db.tables[t.name] = t
        for xd in data["indexes"]:
            t = db.tables[xd["table"]]
            ix = Index(xd["name"], t, xd["columns"], xd["unique"], [t.names().index(c) for c in xd["columns"]])
            for rid, row in t.rows.items():
                ix.add(rid, row)
            t.indexes.append(ix)
            db.indexes[ix.name] = ix
        return db

    def schema(self, name=None):
        """The canonical CREATE statements of one table (and its indexes) or of all, as the CLI's .schema prints."""
        if name is not None and name not in self.tables:
            raise DbError("no such table: " + name)
        out = []
        for tname in sorted(self.tables) if name is None else [name]:
            t = self.tables[tname]
            out.append(t.sql())
            out += [ix.sql() for ix in sorted((x for x in t.indexes if x.name), key=lambda x: x.name)]
        return out

    # statements
    def _run(self, toks, sql, params):
        p = Parser(toks, sql)
        st = p.statement()
        if p.nparams != len(params):
            raise DbError("wrong number of parameters: expected %d, got %d" % (p.nparams, len(params)))
        for v in params:
            if type(v) not in (int, float, str, type(None)):
                raise DbError("unsupported parameter type: " + type(v).__name__)
        kind = st[0]
        if kind == "begin":
            if self.in_transaction:
                raise DbError("cannot start a transaction within a transaction")
            self.in_transaction = True
            self.log = []
            self.columns, self.changes = [], 0
            return []
        if kind in ("commit", "rollback"):
            if not self.in_transaction:
                raise DbError("cannot %s - no transaction is active" % kind)
            if kind == "rollback":
                self._undo(0)
            self.log = []
            self.in_transaction = False
            self.columns, self.changes = [], 0
            return []
        self._params = tuple(params)
        mark = len(self.log)
        try:
            result = getattr(self, "_" + kind)(st)
        except BaseException:
            self._undo(mark)
            raise
        if not self.in_transaction:
            self.log = []
        if kind != "select":
            self.columns = []
            if kind not in ("insert", "update", "delete"):
                self.changes = 0
        return result

    def _undo(self, mark):
        while len(self.log) > mark:
            self.log.pop()()

    def table(self, name):
        t = self.tables.get(name)
        if t is None:
            raise DbError("no such table: " + name)
        return t

    # row changes, each logged
    def _ins(self, t, row):
        rid = t.next_id
        t.next_id += 1
        t.rows[rid] = row
        for ix in t.indexes:
            ix.add(rid, row)

        def undo():
            del t.rows[rid]
            for ix in t.indexes:
                ix.remove(rid, row)
        self.log.append(undo)
        for ix in t.indexes:
            if ix.unique and ix.clash(row):
                raise DbError(ix.message())

    def _del(self, t, rid):
        row = t.rows.pop(rid)
        for ix in t.indexes:
            ix.remove(rid, row)

        def undo():
            t.rows[rid] = row
            t.unsorted = True
            for ix in t.indexes:
                ix.add(rid, row)
        self.log.append(undo)

    def _upd(self, t, rid, new):
        old = t.rows[rid]
        for ix in t.indexes:
            ix.remove(rid, old)
            ix.add(rid, new)
        t.rows[rid] = new

        def undo():
            for ix in t.indexes:
                ix.remove(rid, new)
                ix.add(rid, old)
            t.rows[rid] = old
        self.log.append(undo)

    def coerce(self, t, c, v):
        if v is None:
            if c.notnull or c.pk:
                raise DbError("NOT NULL constraint failed: %s.%s" % (t.name, c.name))
            return None
        if c.type == "INTEGER" and type(v) is int:
            return v
        if c.type == "REAL" and type(v) in (int, float):
            return float(v)
        if c.type == "TEXT" and type(v) is str:
            return v
        raise DbError("type mismatch: %s.%s" % (t.name, c.name))

    # DDL
    def _create(self, st):
        _, name, cols, ifx = st
        if name in self.tables:
            if ifx:
                return []
            raise DbError("table %s already exists" % name)
        seen = set()
        for c in cols:
            if c.name in seen:
                raise DbError("duplicate column name: " + c.name)
            seen.add(c.name)
        if sum(c.pk for c in cols) > 1:
            raise DbError("table %s has more than one primary key" % name)
        t = Table(name, cols)
        self.tables[name] = t
        self.log.append(lambda: self.tables.pop(name))
        return []

    def _drop(self, st):
        _, what, name, ifx = st
        if what == "table":
            t = self.tables.get(name)
            if t is None:
                if ifx:
                    return []
                raise DbError("no such table: " + name)
            del self.tables[name]
            named = [ix for ix in t.indexes if ix.name]
            for ix in named:
                del self.indexes[ix.name]

            def undo():
                self.tables[name] = t
                for ix in named:
                    self.indexes[ix.name] = ix
            self.log.append(undo)
            return []
        ix = self.indexes.get(name)
        if ix is None:
            if ifx:
                return []
            raise DbError("no such index: " + name)
        del self.indexes[name]
        ix.table.indexes.remove(ix)

        def undo_ix():
            self.indexes[name] = ix
            ix.table.indexes.append(ix)
        self.log.append(undo_ix)
        return []

    def _index(self, st):
        _, name, tname, cols, unique, ifx = st
        if name in self.indexes:
            if ifx:
                return []
            raise DbError("index %s already exists" % name)
        t = self.table(tname)
        names = t.names()
        for c in cols:
            if c not in names:
                raise DbError("no such column: " + c)
        ix = Index(name, t, cols, unique, [names.index(c) for c in cols])
        for rid, row in t.rows.items():
            ix.add(rid, row)
            if unique and ix.clash(row):
                raise DbError(ix.message())
        t.indexes.append(ix)
        self.indexes[name] = ix

        def undo():
            t.indexes.remove(ix)
            del self.indexes[name]
        self.log.append(undo)
        return []

    def _rename(self, st):
        _, old, new = st
        t = self.table(old)
        if new in self.tables:
            raise DbError("table %s already exists" % new)
        del self.tables[old]
        t.name = new
        self.tables[new] = t

        def undo():
            del self.tables[new]
            t.name = old
            self.tables[old] = t
        self.log.append(undo)
        return []

    def _addcol(self, st):
        _, name, c = st
        t = self.table(name)
        if c.name in t.names():
            raise DbError("duplicate column name: " + c.name)
        if c.pk:
            raise DbError("cannot add a PRIMARY KEY column")
        if c.notnull and c.default is None:
            raise DbError("cannot add a NOT NULL column with default value NULL")
        v = self.coerce(t, c, c.default)
        t.cols.append(c)
        for row in t.rows.values():
            row.append(v)

        def undo():
            t.cols.pop()
            for row in t.rows.values():
                row.pop()
        self.log.append(undo)
        return []

    # DML
    def _insert(self, st):
        _, name, cols, rows, sel = st
        t = self.table(name)
        names = t.names()
        if cols is not None:
            for c in cols:
                if c not in names:
                    raise DbError("table %s has no column named %s" % (name, c))
        target = cols if cols is not None else names
        if sel is not None:
            values = self._select(("select", sel))
        else:
            scope = Scope([], None)
            env = Env((), None, None, scope)
            values = []
            for r in rows:
                if len(r) != len(target):
                    values = [r]
                    break
                values.append(tuple(self.ev(self.bind(e, scope, False), env) for e in r))
        for v in values:
            if len(v) != len(target):
                if cols is None:
                    raise DbError("table %s has %d columns but %d values were supplied" % (name, len(names), len(v)))
                raise DbError("%d values for %d columns" % (len(v), len(cols)))
        pos = [names.index(c) for c in target]
        n = 0
        for v in values:
            full = [c.default for c in t.cols]
            for p, x in zip(pos, v):
                full[p] = x
            self._ins(t, [self.coerce(t, c, x) for c, x in zip(t.cols, full)])
            n += 1
        self.changes = n
        return []

    def _matching(self, t, where):
        """(rowid, row) of the rows of t the bound WHERE keeps, using an index for `col = constant` when one fits."""
        rows = None
        if where is not None:
            for conj in conjuncts(where):
                if conj[0] == "cmp" and conj[1] == "=":
                    a, b = conj[2], conj[3]
                    if b[0] == "ref" and a[0] == "lit":
                        a, b = b, a
                    if a[0] == "ref" and a[1] == 0 and b[0] == "lit":
                        col = t.cols[a[3]].name
                        for ix in t.indexes:
                            if ix.cols == [col]:
                                rids = sorted(ix.map.get((b[1],), ()))
                                rows = [(rid, t.rows[rid]) for rid in rids]
                                break
                    if rows is not None:
                        break
        if rows is None:
            rows = list(t.scan().items())
        if where is None:
            return rows
        out = []
        for rid, row in rows:
            if truth(self.ev(where, Env((row,), None, None, None))):
                out.append((rid, row))
        return out

    def _update(self, st):
        _, name, sets, where = st
        t = self.table(name)
        names = t.names()
        scope = Scope([(name, names)], None)
        bsets = []
        for col, e in sets:
            if col not in names:
                raise DbError("no such column: " + col)
            bsets.append((names.index(col), self.bind(e, scope, False)))
        w = self.bind(where, scope, False) if where is not None else None
        matched = self._matching(t, w)
        news = []
        for rid, row in matched:
            env = Env((row,), None, None, scope)
            new = list(row)
            for p, e in bsets:
                new[p] = self.coerce(t, t.cols[p], self.ev(e, env))
            news.append((rid, new))
        for rid, new in news:
            self._upd(t, rid, new)
        for ix in t.indexes:
            if ix.unique:
                for rid, new in news:
                    if ix.clash(new):
                        raise DbError(ix.message())
        self.changes = len(news)
        return []

    def _delete(self, st):
        _, name, where = st
        t = self.table(name)
        scope = Scope([(name, t.names())], None)
        w = self.bind(where, scope, False) if where is not None else None
        matched = self._matching(t, w)
        for rid, _ in matched:
            self._del(t, rid)
        self.changes = len(matched)
        return []

    def _select(self, st):
        names, rows = self.run_select(st[1], None)
        self.columns = names
        return rows

    # binding: column references become positions, parameters become values
    def bind(self, e, scope, allow_agg, in_agg=None):
        k = e[0]
        if k == "lit":
            return e
        if k == "col":
            return scope.resolve(e[1], e[2])
        if k == "param":
            return ("lit", self._params[e[1]])
        if k == "agg":
            if not allow_agg or in_agg:
                raise DbError("misuse of aggregate: " + e[1])
            b = lambda x: None if x is None else self.bind(x, scope, False, e[1])
            return ("agg", e[1], b(e[2]), e[3], b(e[4]))
        if k == "func":
            lo, hi = FUNCS.get(e[1], (None, None))
            if lo is None:
                raise DbError("no such function: " + e[1])
            if not lo <= len(e[2]) <= hi:
                raise DbError("wrong number of arguments to function " + e[1])
            return ("func", e[1], [self.bind(a, scope, allow_agg, in_agg) for a in e[2]])
        if k in ("sub", "exists"):
            return (k, e[1], scope)
        if k == "insub":
            return ("insub", self.bind(e[1], scope, allow_agg, in_agg), e[2], e[3], scope)
        if k == "in":
            return ("in", self.bind(e[1], scope, allow_agg, in_agg),
                    [self.bind(x, scope, allow_agg, in_agg) for x in e[2]], e[3])
        if k == "case":
            return ("case", [(self.bind(w, scope, allow_agg, in_agg), self.bind(t, scope, allow_agg, in_agg))
                             for w, t in e[1]], self.bind(e[2], scope, allow_agg, in_agg))
        if k == "cast":
            return ("cast", self.bind(e[1], scope, allow_agg, in_agg), e[2])
        if k in ("cmp", "arith"):
            return (k, e[1], self.bind(e[2], scope, allow_agg, in_agg), self.bind(e[3], scope, allow_agg, in_agg))
        if k in ("isnull", "like", "between"):
            return (k,) + tuple(self.bind(x, scope, allow_agg, in_agg) if isinstance(x, tuple) else x
                                for x in e[1:])
        return (k,) + tuple(self.bind(x, scope, allow_agg, in_agg) for x in e[1:])

    def ev(self, e, env):
        k = e[0]
        if k == "lit":
            return e[1]
        if k == "ref":
            en = env
            for _ in range(e[1]):
                en = en.outer
            return en.parts[e[2]][e[3]]
        if k == "cmp":
            a, b = self.ev(e[2], env), self.ev(e[3], env)
            if a is None or b is None:
                return None
            c = compare(a, b)
            op = e[1]
            r = c == 0 if op == "=" else c != 0 if op == "!=" else c < 0 if op == "<" else c <= 0 if op == "<=" \
                else c > 0 if op == ">" else c >= 0
            return 1 if r else 0
        if k == "and":
            a = truth(self.ev(e[1], env))
            if a is False:
                return 0
            b = truth(self.ev(e[2], env))
            if b is False:
                return 0
            return None if a is None or b is None else 1
        if k == "or":
            a = truth(self.ev(e[1], env))
            if a is True:
                return 1
            b = truth(self.ev(e[2], env))
            if b is True:
                return 1
            return None if a is None or b is None else 0
        if k == "not":
            a = truth(self.ev(e[1], env))
            return None if a is None else 0 if a else 1
        if k == "arith":
            return arith(e[1], self.ev(e[2], env), self.ev(e[3], env))
        if k == "concat":
            a, b = self.ev(e[1], env), self.ev(e[2], env)
            return None if a is None or b is None else totext(a) + totext(b)
        if k == "neg":
            v = self.ev(e[1], env)
            return None if v is None else -num(v)
        if k == "isnull":
            v = self.ev(e[1], env)
            return 1 if (v is None) != e[2] else 0
        if k == "like":
            a, b = self.ev(e[1], env), self.ev(e[2], env)
            if a is None or b is None:
                return None
            r = like(totext(a), totext(b))
            return 1 if r != e[3] else 0
        if k in ("in", "insub"):
            v = self.ev(e[1], env)
            if k == "in":
                vals = [self.ev(x, env) for x in e[2]]
            else:
                vals = [r[0] for r in self.subrows(e[2], env, e[4])]
            if v is None:
                return None
            null = False
            for x in vals:
                if x is None:
                    null = True
                elif compare(v, x) == 0:
                    return 0 if e[3] else 1
            return None if null else (1 if e[3] else 0)
        if k == "between":
            v, lo, hi = self.ev(e[1], env), self.ev(e[2], env), self.ev(e[3], env)
            a = None if v is None or lo is None else compare(v, lo) >= 0
            b = None if v is None or hi is None else compare(v, hi) <= 0
            if a is False or b is False:
                r = False
            elif a is None or b is None:
                return None
            else:
                r = True
            return 1 if r != e[4] else 0
        if k == "case":
            for w, t in e[1]:
                if truth(self.ev(w, env)):
                    return self.ev(t, env)
            return self.ev(e[2], env)
        if k == "cast":
            return cast(self.ev(e[1], env), e[2])
        if k == "func":
            return self.func(e[1], [self.ev(a, env) for a in e[2]])
        if k == "agg":
            return self.agg(e, env)
        if k == "sub":
            rows = self.subrows(e[1], env, e[2])
            return rows[0][0] if rows else None
        if k == "exists":
            names, rows = self.run_select(e[1], Env(env.parts, env.outer, env.group, e[2]))
            return 1 if rows else 0
        raise DbError("cannot evaluate " + k)

    def subrows(self, sel, env, scope):
        names, rows = self.run_select(sel, Env(env.parts, env.outer, env.group, scope))
        if len(names) != 1:
            raise DbError("subquery must return one column")
        return rows

    def func(self, name, a):
        if name == "COALESCE" or name == "IFNULL":
            for v in a:
                if v is not None:
                    return v
            return None
        if any(v is None for v in a):
            return None
        if name == "UPPER":
            return totext(a[0]).upper()
        if name == "LOWER":
            return totext(a[0]).lower()
        if name == "LENGTH":
            return len(totext(a[0]))
        if name == "TRIM":
            return totext(a[0]).strip()
        if name == "REPLACE":
            s, old, new = totext(a[0]), totext(a[1]), totext(a[2])
            return s if old == "" else s.replace(old, new)
        if name == "SUBSTR":
            s, start = totext(a[0]), int(num(a[1]))
            start = max(start, 1) - 1
            if len(a) == 2:
                return s[start:]
            n = int(num(a[2]))
            return s[start:start + n] if n > 0 else ""
        if name == "ABS":
            return abs(num(a[0]))
        if name == "ROUND":
            return round_half_away(num(a[0]), int(num(a[1])) if len(a) > 1 else 0)
        raise DbError("no such function: " + name)

    def agg(self, e, env):
        _, name, arg, distinct, extra = e
        group = env.group
        if group is None:
            raise DbError("misuse of aggregate: " + name)
        if arg is None:
            return len(group)
        vals = []
        for p in group:
            v = self.ev(arg, Env(p, env.outer, None, None))
            if v is not None:
                vals.append(v)
        if distinct:
            seen, kept = set(), []
            for v in vals:
                k = (isinstance(v, str), v)
                if k not in seen:
                    seen.add(k)
                    kept.append(v)
            vals = kept
        if name == "COUNT":
            return len(vals)
        if not vals:
            return None
        if name == "SUM" or name == "AVG":
            total = 0
            for v in vals:
                total += num(v)
            if name == "AVG":
                return total / len(vals)
            return float(total) if any(isinstance(v, float) for v in vals) else total
        if name == "MIN":
            return min(vals, key=sortkey)
        if name == "MAX":
            return max(vals, key=sortkey)
        sep = "," if extra is None else totext(self.ev(extra, Env(group[0], env.outer, None, None)))
        return sep.join(totext(v) for v in vals)

    def run_select(self, s, outer):
        """(column names, rows) of a SELECT; `outer` is the Env of the query it sits in, or None."""
        oscope = outer.scope if outer is not None else None
        sources = []

        def load(ref):
            if ref[0] == "table":
                t = self.table(ref[1])
                return (ref[2] or ref[1], t.names(), t)
            names, rows = self.run_select(ref[1], outer)
            return (ref[2], names, rows)

        if s.frm is not None:
            sources.append(load(s.frm))
            joins = [(kind, load(ref), on) for kind, ref, on in s.joins]
            sources += [src for _, src, _ in joins]
        else:
            joins = []
        scope = Scope([(q, cols) for q, cols, _ in sources], oscope)
        where = self.bind(s.where, scope, False) if s.where is not None else None
        # rows
        if not sources:
            cur = [()]
        else:
            first = sources[0][2]
            if isinstance(first, Table):
                if not joins and where is not None:
                    cur = [(row,) for row in self._matching_env(first, where, outer, scope)]
                    where = None
                else:
                    cur = [(row,) for row in first.scan().values()]
            else:
                cur = [(row,) for row in first]
            for kind, (q, cols, src), on in joins:
                rows = list(src.scan().values()) if isinstance(src, Table) else src
                on = self.bind(on, scope, False) if on is not None else None
                nullrow = (None,) * len(cols)
                new = []
                for left in cur:
                    hit = False
                    for r in rows:
                        p = left + (r,)
                        if on is None or truth(self.ev(on, Env(p, outer, None, scope))):
                            new.append(p)
                            hit = True
                    if kind == "left" and not hit:
                        new.append(left + (nullrow,))
                cur = new
        if where is not None:
            cur = [p for p in cur if truth(self.ev(where, Env(p, outer, None, scope)))]
        # output columns
        items, names, alias_pos = [], [], {}
        for it in s.items:
            if it[0] == "star":
                found = False
                for i, (q, cols) in enumerate(scope.sources):
                    if it[1] is None or it[1] == q:
                        found = True
                        for j, c in enumerate(cols):
                            items.append(("ref", 0, i, j))
                            names.append(c)
                if not found:
                    raise DbError("no such table: " + it[1] if it[1] else "no tables specified")
            else:
                _, e, alias, text = it
                if alias:
                    alias_pos.setdefault(alias, len(items))
                items.append(self.bind(e, scope, True))
                names.append(alias if alias else e[2] if e[0] == "col" else text)
        def term(e, allow):
            if e[0] == "lit" and type(e[1]) is int:
                if not 1 <= e[1] <= len(items):
                    raise DbError("ORDER BY position out of range: %d" % e[1])
                return ("out", e[1] - 1)
            if e[0] == "col" and e[1] is None and e[2] in alias_pos:
                return ("out", alias_pos[e[2]])
            return self.bind(e, scope, allow)

        group = []
        for g in s.group:
            t = term(g, False)
            if t[0] == "out":
                t = items[t[1]]
                if has_agg(t):
                    raise DbError("misuse of aggregate: " + agg_name(t))
            group.append(t)
        order = [(term(e, True), desc, nf) for e, desc, nf in s.order]
        having = self.bind(s.having, scope, True) if s.having is not None else None
        is_agg = bool(group) or having is not None or any(has_agg(i) for i in items) or \
            any(o[0] != "out" and has_agg(o) for o, _, _ in order)
        results = []

        def row_out(env):
            out = tuple(self.ev(i, env) for i in items)
            keys = [out[o[1]] if o[0] == "out" else self.ev(o, env) for o, _, _ in order]
            return out, keys

        if is_agg:
            groups = {}
            if group:
                for p in cur:
                    key = tuple((isinstance(v, str), v) for v in
                                (self.ev(g, Env(p, outer, None, scope)) for g in group))
                    groups.setdefault(key, []).append(p)
            else:
                groups[()] = cur
            nullparts = tuple((None,) * len(cols) for _, cols in scope.sources)
            for gp in groups.values():
                env = Env(gp[0] if gp else nullparts, outer, gp, scope)
                if having is not None and not truth(self.ev(having, env)):
                    continue
                results.append(row_out(env))
        else:
            for p in cur:
                results.append(row_out(Env(p, outer, None, scope)))
        if s.distinct:
            seen, kept = set(), []
            for out, keys in results:
                k = tuple((isinstance(v, str), v) for v in out)
                if k not in seen:
                    seen.add(k)
                    kept.append((out, keys))
            results = kept
        for i in range(len(order) - 1, -1, -1):
            _, desc, nulls_first = order[i]
            nullkey = (-1,) if nulls_first != desc else (2,)
            results.sort(key=lambda r: nullkey if r[1][i] is None else sortkey(r[1][i]), reverse=desc)
        rows = [out for out, _ in results]
        if s.limit is not None or s.offset is not None:
            const = Env((), None, None, None)
            empty = Scope([], None)
            off = self.ev(self.bind(s.offset, empty, False), const) if s.offset is not None else 0
            lim = self.ev(self.bind(s.limit, empty, False), const) if s.limit is not None else -1
            if type(off) is not int or type(lim) is not int:
                raise DbError("LIMIT and OFFSET must be integers")
            off = max(off, 0)
            rows = rows[off:] if lim < 0 else rows[off:off + lim]
        return names, rows

    def _matching_env(self, t, where, outer, scope):
        rows = None
        for conj in conjuncts(where):
            if conj[0] == "cmp" and conj[1] == "=":
                a, b = conj[2], conj[3]
                if b[0] == "ref" and b[1] == 0 and a[0] != "ref":
                    a, b = b, a
                if a[0] == "ref" and a[1] == 0 and (b[0] == "lit" or (b[0] == "ref" and b[1] > 0)):
                    col = t.cols[a[3]].name
                    for ix in t.indexes:
                        if ix.cols == [col]:
                            v = self.ev(b, Env((), outer, None, scope))
                            rows = [t.rows[rid] for rid in sorted(ix.map.get((v,), ()))]
                            break
                if rows is not None:
                    break
        if rows is None:
            rows = t.scan().values()
        out = []
        for row in rows:
            if truth(self.ev(where, Env((row,), outer, None, scope))):
                out.append(row)
        return out


def conjuncts(e):
    if e[0] == "and":
        return conjuncts(e[1]) + conjuncts(e[2])
    return [e]


def agg_name(e):
    if isinstance(e, list):
        for x in e:
            n = agg_name(x)
            if n:
                return n
        return None
    if not isinstance(e, tuple):
        return None
    if e[0] == "agg":
        return e[1]
    if e[0] in ("sub", "exists"):
        return None
    for x in e[1:]:
        n = agg_name(x)
        if n:
            return n
    return None

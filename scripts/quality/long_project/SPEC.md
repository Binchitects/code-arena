# minidb

Build `minidb/`, a small SQL database engine: a Python 3 package using the standard library only. `python3 verify.py`
checks every requirement below (its lines name them: `ok   R12`, `FAIL R12: ...`). Examples use `db = Database()`.
"Error X" means: raise `minidb.DbError` whose `str()` is exactly X.

## A. API

- R1. `from minidb import Database, DbError` works. `DbError` subclasses `Exception`; every error below is a `DbError`.
- R2. `db.execute(sql)` runs one statement and returns a list of tuples for a SELECT (one tuple per row) and `[]` for
  any other statement. Values are Python `None` (NULL), `int`, `float` and `str`, never `bool`.
- R3. A trailing `;` is allowed. Text holding two statements: error `only one statement may be executed at a time`.
  Text with no statement (blank or only comments) returns `[]`.
- R4. `db.executescript(sql)` runs statements separated by `;` (a `;` inside a string literal does not separate) and
  returns the result of the last one. It stops at the first failing statement and raises its error; the statements
  before it stay done.
- R5. `db.execute(sql, params)`: each `?` in the statement takes the next value of the sequence `params`, as a literal
  would. Wrong count: error `wrong number of parameters: expected 2, got 1`. A value whose type is not None, int,
  float or str: error `unsupported parameter type: bool` (the type's `__name__`).
- R6. After a SELECT, `db.columns` is the list of its output column names: the alias if given; for a plain column
  reference (`a` or `t.a`) the column's name; otherwise the expression's text exactly as written (`age + 1`,
  `COUNT(*)`). `*` gives the names of the columns it expands to. After any other statement it is `[]`.
- R7. `db.changes` is the number of rows the last INSERT, UPDATE or DELETE inserted, matched or deleted; any other
  statement except SELECT sets it to 0.
- R8. minidb must not use the `sqlite3` module: the word `sqlite3` may not appear in any file under `minidb/`.

## B. Text of statements

- R9. Keywords and function names are case-insensitive; names of tables and columns are case-sensitive. A name is
  `[A-Za-z_][A-Za-z0-9_]*`, or any text in double quotes (`"first name"`). These keywords cannot be unquoted names:
  SELECT DISTINCT FROM WHERE GROUP BY HAVING ORDER ASC DESC NULLS FIRST LAST LIMIT OFFSET AS AND OR NOT NULL IS IN
  LIKE BETWEEN CASE WHEN THEN ELSE END CAST EXISTS JOIN INNER LEFT OUTER CROSS ON INSERT INTO VALUES UPDATE SET
  DELETE CREATE TABLE INDEX UNIQUE DROP ALTER ADD COLUMN RENAME TO IF PRIMARY KEY DEFAULT BEGIN COMMIT ROLLBACK
  TRANSACTION.
- R10. Number literals: `42` is an int; `4.5`, `.5`, `3.` and `1e3` are floats. A leading `-` is the unary minus.
- R11. String literals use single quotes; `''` inside one is a quote: `SELECT 'it''s'` gives `[("it's",)]`.
- R12. `-- comment` runs to the end of the line; `/* comment */` may span lines.
- R13. An unclosed string: error `unterminated string`. A character outside any token (such as `@` or `#`): error
  `unexpected character: @`.
- R14. Text that is not valid: an error whose message starts with `syntax error` (for example `SELEC 1`, `SELECT FROM`,
  `SELECT 1 2 3`).

## C. Tables

- R15. `CREATE TABLE t (a INTEGER, b TEXT, c REAL)`; types are case-insensitive. Another type: error
  `unknown type: BLOB` (the type as written).
- R16. Creating a table that exists: error `table t already exists`. `CREATE TABLE IF NOT EXISTS` does nothing then.
- R17. Two columns with one name: error `duplicate column name: a`.
- R18. `DROP TABLE t`, `DROP TABLE IF EXISTS t`. Any statement naming a missing table: error `no such table: t`.
- R19. Types are enforced on every stored value: INTEGER takes int only (`2.0` is refused); REAL takes float, and an
  int is stored as a float (`1` becomes `1.0`); TEXT takes str only. Otherwise error `type mismatch: t.a`. NULL is
  allowed in any column without a constraint against it.
- R20. `NOT NULL` refuses NULL: error `NOT NULL constraint failed: t.a`.
- R21. `PRIMARY KEY` (at most one column; two: error `table t has more than one primary key`) makes the column unique
  and NOT NULL. A duplicate: error `UNIQUE constraint failed: t.id`.
- R22. `DEFAULT v` (v a number, a negative number, a string or NULL) is the value of a column an INSERT leaves out;
  without DEFAULT it is NULL. Constraints and type rules apply to it as to any value.
- R23. `ALTER TABLE t ADD [COLUMN] coldef` appends a column; existing rows get its DEFAULT (or NULL). A PRIMARY KEY
  column: error `cannot add a PRIMARY KEY column`; NOT NULL without a non-NULL default: error
  `cannot add a NOT NULL column with default value NULL`; an existing name: error `duplicate column name: a`.
- R24. `ALTER TABLE t RENAME TO u` renames the table, its rows and indexes kept. If u exists: `table u already exists`.

## D. INSERT

- R25. `INSERT INTO t VALUES (1, 'a'), (2, 'b')` inserts rows in the order given; values are expressions (`1 + 1`,
  `UPPER('x')`, `?`).
- R26. `INSERT INTO t (b, a) VALUES ...` gives the listed columns; the others get their default. An unknown column:
  error `table t has no column named z`.
- R27. Wrong number of values: without a column list error `table t has 3 columns but 2 values were supplied`; with
  one error `2 values for 3 columns`.
- R28. Every statement is atomic: if any row of an INSERT, UPDATE or DELETE fails, the table is as before the
  statement.
- R29. `INSERT INTO t [(cols)] SELECT ...` inserts the rows of the query.

## E. Expressions

- R30. `SELECT expr, ...` without FROM gives one row: `SELECT 1 + 1, 'a'` gives `[(2, 'a')]`.
- R31. `+ - * / %`: int with int gives int; `/` truncates toward zero (`-7 / 2` is `-3`) and `%` takes the sign of the
  left side (`-7 % 2` is `-1`); if either side is a float the result is a float (`1.0 / 4` is `0.25`, `%` as
  `math.fmod`). Division or `%` by zero gives NULL. Any side NULL gives NULL. A text operand: error
  `cannot do arithmetic on text`.
- R32. Precedence, loosest first: `OR`; `AND`; `NOT`; comparisons with `IS`, `IN`, `LIKE`, `BETWEEN`; `+ -`; `* / %`;
  `||`; unary `-` and `+`. Same level groups left to right; parentheses group.
- R33. `a || b` joins text; numbers become text first (an int as `str()`, a float as `repr()`): `'a' || 1 || 2.5` is
  `'a12.5'`. NULL on either side gives NULL.
- R34. `= == != <> < <= > >=` give 1 or 0 (ints). Numbers compare by value (`1 = 1.0` is 1); texts by Python string
  order; any number is less than any text (`1 < 'a'` is 1, `1 = '1'` is 0). A NULL side gives NULL.
- R35. Truth: NULL is unknown, a number is true unless 0, a text is true unless empty. `AND`, `OR`, `NOT` use
  three-valued logic and give 1, 0 or NULL (`NULL AND 0` is 0, `NULL OR 1` is 1, `NOT NULL` is NULL). WHERE, ON,
  HAVING and CASE keep only what is true.
- R36. `x IS NULL` and `x IS NOT NULL` give 1 or 0, never NULL.
- R37. `x LIKE p`, `x NOT LIKE p`: `%` matches any run of characters, `_` one character, the rest literally; ASCII
  letters match ignoring case; numbers are matched as text. NULL on either side gives NULL.
- R38. `x IN (a, b, ...)`: 1 if x equals one of them; else NULL if x or any of them is NULL; else 0. `NOT IN` is the
  negation (NULL stays NULL): `1 NOT IN (2, NULL)` is NULL.
- R39. `x BETWEEN a AND b` is `x >= a AND x <= b`; `NOT BETWEEN` negates.
- R40. `CASE WHEN c THEN v [WHEN ...] [ELSE w] END` gives the value of the first true condition, else w, else NULL.
- R41. `CAST(x AS INTEGER|REAL|TEXT)`: NULL stays NULL. To INTEGER a float truncates toward zero and a text is read as
  an int, or as a float then truncated (spaces around it ignored), else 0 (`'12abc'` gives 0). To REAL likewise, else 0.0. To TEXT as in R33.
- R42. `UPPER(s)`, `LOWER(s)`, `LENGTH(s)` (characters), `TRIM(s)` (whitespace at both ends), `REPLACE(s, a, b)` (every
  a by b; a empty gives s), `SUBSTR(s, start[, n])` (start counts from 1; without n to the end; n <= 0 gives `''`).
  Numbers are taken as text (R33); any NULL argument gives NULL.
- R43. `ABS(x)` keeps the type. `ROUND(x[, n])` rounds to n decimals (default 0), halves away from zero, and always
  gives a float: `ROUND(2.5)` is `3.0`, `ROUND(-2.5)` is `-3.0`, `ROUND(1.234, 2)` is `1.23`. NULL gives NULL.
- R44. `COALESCE(a, b, ...)` (two or more arguments) and `IFNULL(a, b)` give the first non-NULL argument. An unknown
  function: error `no such function: FOO` (name in capitals). A wrong argument count: error
  `wrong number of arguments to function UPPER`.

## F. SELECT

- R45. `SELECT * FROM t` gives all columns in table order, rows in insertion order unless ORDER BY says otherwise
  (an UPDATE keeps a row's place). `t.*` gives the columns of t only.
- R46. Output and table aliases, with or without `AS`: `SELECT a AS x, b y FROM t AS u`, `FROM t u`. Once a table has
  an alias, `u.a` names its columns.
- R47. `WHERE cond` keeps the rows where cond is true.
- R48. `ORDER BY e [ASC|DESC], ...`: several keys, each ASC (default) or DESC; e may be an expression, an output alias
  or an output position (`ORDER BY 2`; out of range: error `ORDER BY position out of range: 5`). Equal keys keep
  their earlier order (stable).
- R49. Order of values: NULL, then numbers, then texts. ASC puts NULLs first, DESC last; `NULLS FIRST` or
  `NULLS LAST` after a key overrides that.
- R50. `LIMIT n [OFFSET m]` (ints) skips m rows then keeps at most n; a negative n means no limit.
- R51. `SELECT DISTINCT` drops repeated rows (NULL equals NULL here, `1` equals `1.0`), keeping the first.
- R52. An unknown column: error `no such column: z` (or `no such column: t.z` when qualified), even when the table is
  empty. A name found in two tables of the query: error `ambiguous column name: a`.
- R53. `COUNT(*)` counts rows; `COUNT(x)` counts non-NULL values; `COUNT(DISTINCT x)` distinct non-NULL values.
- R54. `SUM(x)`: int if every value is an int, else float; `AVG(x)`: always float; `MIN(x)`, `MAX(x)` use R49's order.
  They skip NULLs; with no value they give NULL (COUNT gives 0). `DISTINCT` works inside each.
- R55. Without GROUP BY, a query with an aggregate gives exactly one row, even over no rows. `GROUP BY e, ...` makes
  one row per group, groups in order of their first row, unless ORDER BY. A GROUP BY term may also be an output
  alias or position, as in R48. A plain column in a grouped query takes its value from the group's first row.
  Aggregates can sit in expressions: `ROUND(AVG(x), 1)`, `SUM(a) * 2`.
- R56. `HAVING cond` keeps the groups where cond, which may hold aggregates, is true.
- R57. `GROUP_CONCAT(x[, sep])` joins the non-NULL values as text (R33) in row order with sep (default `,`); NULL if
  none.
- R58. An aggregate in WHERE, ON, GROUP BY, an UPDATE or inside another aggregate: error `misuse of aggregate: COUNT`
  (the misused aggregate's name in capitals; for one inside another, the inner one).

## G. Joins and subqueries

- R59. `FROM a [INNER] JOIN b ON cond` gives each pair of rows for which cond is true, a's rows in order and for each
  b's rows in order. Joins chain: `FROM a JOIN b ON .. JOIN c ON ..`. `SELECT *` gives a's columns then b's.
- R60. `LEFT [OUTER] JOIN` also keeps each left row that matched nothing, with NULL for the right side's columns.
- R61. `FROM a, b` and `FROM a CROSS JOIN b` give every pair.
- R62. `x [NOT] IN (SELECT col ...)` uses the rows of the query as R38's list.
- R63. `(SELECT ...)` as a value gives the first column of its first row, or NULL if no row. `EXISTS (SELECT ...)`
  gives 1 if the query has a row, else 0. A subquery used as a value or in IN with more than one column: error
  `subquery must return one column`.
- R64. A subquery may use columns of the query it sits in (correlated): `SELECT name, (SELECT COUNT(*) FROM o WHERE
  o.pid = p.id) FROM p`. A name is looked up in the subquery's own tables first.
- R65. `FROM (SELECT ...) AS s` (AS optional, alias required) reads the query's rows as a table named s whose columns
  are the query's column names (R6); it can be joined like a table.

## H. UPDATE and DELETE

- R66. `UPDATE t SET a = e, b = f [WHERE cond]` changes the rows where cond is true (all without WHERE). Every e sees
  the row as it was before the statement: `SET a = b, b = a` swaps. `db.changes` is the number of rows matched.
- R67. UPDATE checks types and NOT NULL per row, and uniqueness against the table as it is after the whole statement:
  with ids 1 and 2, `UPDATE t SET id = 3 - id` succeeds. On any error nothing changes (R28).
- R68. `DELETE FROM t [WHERE cond]` removes the rows where cond is true (all without WHERE).

## I. Transactions

- R69. `BEGIN [TRANSACTION]`, `COMMIT [TRANSACTION]`, `ROLLBACK [TRANSACTION]`. ROLLBACK undoes everything since BEGIN,
  CREATE, DROP, ALTER and indexes included; rows come back in their old order. `db.in_transaction` is True between
  BEGIN and COMMIT or ROLLBACK, else False. Outside a transaction each statement is final at once.
- R70. BEGIN inside a transaction: error `cannot start a transaction within a transaction`. COMMIT or ROLLBACK
  outside one: error `cannot commit - no transaction is active` (or `cannot rollback - ...`).
- R71. A statement that fails inside a transaction undoes only itself; the transaction stays open.

## J. Indexes

- R72. `CREATE [UNIQUE] INDEX [IF NOT EXISTS] name ON t (a[, b ...])`, `DROP INDEX [IF EXISTS] name`. A name in use
  (say i1): error `index i1 already exists`; a missing one: error `no such index: i1`; an unknown column: error
  `no such column: z`. A UNIQUE index refuses a second equal key with no NULL in it: error
  `UNIQUE constraint failed: t.a` (several columns: `UNIQUE constraint failed: t.a, t.b`), also when created over
  rows that already repeat (then no index is made). DROP TABLE drops the table's indexes.
- R73. Indexes never change a result: every query gives the same rows, in the same order, with or without them,
  also after UPDATE, DELETE and ROLLBACK.
- R74. Speed: inserting 20000 rows, one `execute` each, into a table with a PRIMARY KEY, then running 20000
  lookups `SELECT ... WHERE id = ?` takes under 20 seconds; so do 20000 inserts and 10000 lookups
  `WHERE g = ? AND id > 0` on a column g with a CREATE INDEX. A WHERE whose AND-ed terms include `col = constant` on
  an indexed column must not read the whole table, and neither may a uniqueness check.

## K. Files and the command line

- R75. `db.save(path)` writes the whole database as one JSON document; `Database.load(path)` returns a Database with
  the same tables, columns, constraints, defaults, rows (order and types: `1.0` stays a float) and indexes.
- R76. `db.save` inside a transaction: error `cannot save inside a transaction`.
- R77. `python3 -m minidb [FILE]` reads stdin to its end and runs each statement there in order (a statement may span
  lines; it ends at a `;` outside string literals and comments, or at the end of input). Each row of a SELECT is
  printed as one line: values joined by a tab, NULL as `NULL`, an int with `str()`, a float with `repr()`, text as
  it is. Other statements print nothing.
- R78. A failing statement prints `Error: MESSAGE` (its DbError text) on stderr, and the next statement runs. The exit
  status is 1 if any statement or command failed, else 0.
- R79. A line starting with `.` (outside a statement) is a command: `.tables` prints the table names, sorted, one per
  line; `.schema NAME` prints the table's CREATE statement, then its named indexes' CREATE statements sorted by
  name; `.schema` alone does that for every table, by table name. Missing table: `Error: no such table: NAME`.
  Another command: `Error: unknown command: .foo`. The statements have this exact form:
  `CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT NOT NULL DEFAULT 'it''s', score REAL DEFAULT -1.5);` and
  `CREATE UNIQUE INDEX t_name ON t (name);`: types in capitals, then PRIMARY KEY, NOT NULL and DEFAULT in that
  order, each only if declared (DEFAULT NULL is not shown), numbers as in R33, texts quoted with `''` for a quote.
- R80. With FILE, the database is loaded from it if it exists (else starts empty) and saved to it (R75) once the
  input ends; a transaction still open then is rolled back first.

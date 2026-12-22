import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { type Block, Stream, definitions, grouped, inline, parse, plainText, read, sameDefinitions, targetOf, wayOf } from "./markdown.ts";

const kinds = (src: string) => parse(src).map((b) => b.k);
const item = (depth: number, marker: string, text: string, task?: boolean) => ({ k: "item", depth, marker, task, text: inline(text) });

test("a text's marks become its runs", () => {
  assert.deepEqual(inline("A **bold** and *slanted* and `let x = 1;`, ~~gone~~ ~one~."), [
    "A ",
    { k: "bold", of: ["bold"] },
    " and ",
    { k: "italic", of: ["slanted"] },
    " and ",
    { k: "code", text: "let x = 1;" },
    ", ",
    { k: "strike", of: ["gone"] },
    " ",
    { k: "strike", of: ["one"] },
    ".",
  ]);
  assert.deepEqual(inline("***both*** __bold__ _slanted_"), [
    { k: "bold", of: [{ k: "italic", of: ["both"] }] },
    " ",
    { k: "bold", of: ["bold"] },
    " ",
    { k: "italic", of: ["slanted"] },
  ]);
  assert.deepEqual(inline("*a **b** c*"), [{ k: "italic", of: ["a ", { k: "bold", of: ["b"] }, " c"] }]);
  assert.deepEqual(inline("`**a**` and ``a ` b``"), [{ k: "code", text: "**a**" }, " and ", { k: "code", text: "a ` b" }]);
});

test("what is not a mark stays as written, and so does one not closed yet", () => {
  for (const s of [
    "snake_case_name and 2 * 3 * 4",
    "a **bold beginning",
    "a `code beginning",
    "~ not ~ and ~~~three~~~ and ~~open",
    "<script>alert(1)</script> <b>x</b>",
    "a http:// and https://",
  ])
    assert.deepEqual(inline(s), [s]);
  assert.equal(plainText(inline("a [link](https:/x")), "a [link](https:/x");
  assert.deepEqual(inline(String.raw`\*not slanted\* C:\temp`), [String.raw`*not slanted* C:\temp`]);
});

test("links, bare addresses and pictures are links with their words", () => {
  const links = (s: string) => inline(s).flatMap((x) => (typeof x !== "string" && x.k === "link" ? [[plainText(x.of), x.to]] : []));
  assert.deepEqual(links('See [the docs](https://x.dev/a "Docs"), [app](<src/app.ts#L3>), <https://y.io> and https://z.org/b_c?d=1.'), [
    ["the docs", "https://x.dev/a"],
    ["app", "src/app.ts#L3"],
    ["https://y.io", "https://y.io"],
    ["https://z.org/b_c?d=1", "https://z.org/b_c?d=1"],
  ]);
  assert.deepEqual(links("![a picture](https://x.dev/p.png) ![](a.svg) [w](https://en.org/A_(b))"), [
    ["a picture", "https://x.dev/p.png"],
    ["a.svg", "a.svg"],
    ["w", "https://en.org/A_(b)"],
  ]);
  // A link holds no other link.
  assert.deepEqual(inline("[see https://a.b](https://c.d)"), [{ k: "link", to: "https://c.d", of: ["see https://a.b"] }]);
});

test("only pages and files of the folder are opened", () => {
  assert.deepEqual(targetOf("https://x.dev/a?b#c"), { web: "https://x.dev/a?b#c" });
  assert.deepEqual(targetOf("mailto:a@b.c"), { web: "mailto:a@b.c" });
  assert.deepEqual(targetOf("src/app.ts#L12"), { file: "src/app.ts", line: 12 });
  assert.deepEqual(targetOf("src/app.ts#L12-L20"), { file: "src/app.ts", line: 12 });
  assert.deepEqual(targetOf("./src/app.ts:7:3"), { file: "src/app.ts", line: 7 });
  assert.deepEqual(targetOf("src\\a%20b.rs"), { file: "src/a b.rs" });
  assert.deepEqual(targetOf("/w/shop/src/a.rs:2", "/w/shop"), { file: "src/a.rs", line: 2 });
  assert.deepEqual(targetOf("C:\\w\\src\\a.rs", "C:\\w"), { file: "src/a.rs" });
  assert.deepEqual(targetOf("C:\\Work\\src\\A.rs:4", "c:\\work"), { file: "src/A.rs", line: 4 }, "Windows paths in any case");
  assert.equal(targetOf("/W/shop/a.rs", "/w/shop"), undefined, "elsewhere the case counts");
  for (const bad of [
    "javascript:alert(1)",
    "JaVaScRiPt:alert(1)",
    "java\nscript:alert(1)",
    "data:text/html,x",
    "file:///etc/passwd",
    "vscode://x/y",
    "command:x",
    "//evil.example/x",
    "/etc/passwd",
    "../up.txt",
    "a/../../b",
    "a/%2e%2e/%2e%2e/b",
    "C:/other/a.rs",
    "#section",
    "https://",
    "",
  ])
    assert.equal(targetOf(bad, "/w/shop"), undefined, bad);
});

test("lines become blocks", () => {
  assert.deepEqual(parse("# Title\n\nOne line\nand its next.\n\n## Second ##\nText\n===\n---\n> quoted\n> more\n"), [
    { k: "heading", level: 1, text: ["Title"] },
    { k: "paragraph", text: ["One line and its next."] },
    { k: "heading", level: 2, text: ["Second"] },
    { k: "heading", level: 1, text: ["Text"] },
    { k: "rule" },
    { k: "quote", title: [], body: "quoted\nmore" },
  ]);
  assert.deepEqual(parse("a  \nb\\\nc\n| x |\n| y |"), [{ k: "paragraph", text: ["a\nb\nc\n| x |\n| y |"] }]);
  assert.deepEqual(parse("#not a heading"), [{ k: "paragraph", text: ["#not a heading"] }]);
  assert.deepEqual(parse("<div>\n<img src=x onerror=alert(1)>"), [{ k: "paragraph", text: ["<div> <img src=x onerror=alert(1)>"] }]);
});

test("lists keep their depth, their numbers and their boxes", () => {
  assert.deepEqual(parse("- one\n  continued\n- two\n  - inner\n    1. first\n    2. second\n- three\n\n  More of three.\n\nAfter."), [
    item(0, "•", "one continued"),
    item(0, "•", "two"),
    item(1, "•", "inner"),
    item(2, "1.", "first"),
    item(2, "2.", "second"),
    item(0, "•", "three"),
    item(0, "", "More of three."),
    { k: "paragraph", text: ["After."] },
  ]);
  assert.deepEqual(parse("- [ ] todo\n- [x] done\n- [X]\n- [ ]not\n1. [x] n"), [
    item(0, "•", "todo", false),
    item(0, "•", "done", true),
    item(0, "•", "", true),
    item(0, "•", "[ ]not"),
    item(0, "1.", "n", true),
  ]);
  assert.deepEqual(kinds("It was\n1984. Then"), ["paragraph"]);
  assert.deepEqual(kinds("* * *"), ["rule"]);
});

test("code is fenced, closed or not, or indented", () => {
  const code = (lang: string, text: string, file = "", under = 0) => ({ k: "code", lang, file, text, under });
  assert.deepEqual(parse("Run:\n```Rust title\nfn main() {\n    \"**x**\";\n}\n```\nDone.")[1], code("rust", 'fn main() {\n    "**x**";\n}'));
  assert.deepEqual(parse("```ts:src/App.ts\nlet a = 1\n```"), [code("ts", "let a = 1", "src/App.ts")]);
  assert.deepEqual(parse("```sh\nls -la\n# not a heading"), [code("sh", "ls -la\n# not a heading")]);
  assert.deepEqual(parse("~~~\n```\n~~~"), [code("", "```")]);
  assert.deepEqual(parse("- so:\n  ```py\n  if x:\n      y()\n  ```")[1], code("py", "if x:\n    y()", "", 1));
  assert.deepEqual(parse("So:\n\n    a\n\n\tb\n      c\n\nafter"), [{ k: "paragraph", text: ["So:"] }, code("", "a\n\nb\n  c"), { k: "paragraph", text: ["after"] }]);
  assert.deepEqual(kinds("words\n    still words"), ["paragraph"]);
});

test("a table has its alignments and rows of as many cells", () => {
  const t = parse("Before\n\n| Name | `Size` | Kind |\n|:--|--:|:-:|\n| a.rs | 12 | file \\| link |\n| b | 3\nafter |\n\nlast")[1]!;
  assert.ok(t.k === "table");
  assert.deepEqual(t.align, ["left", "right", "center"]);
  assert.deepEqual(t.head[1], [{ k: "code", text: "Size" }]);
  assert.deepEqual(t.rows.map((r) => r.map(plainText)), [["a.rs", "12", "file | link"], ["b", "3", ""], ["after", "", ""]]);
  assert.deepEqual(kinds("| a | b |"), ["paragraph"]);
  assert.deepEqual(kinds("| a | b |\n| --- |"), ["paragraph"]);
  assert.deepEqual(kinds("a | b\n--|--\n1 | 2"), ["table"]);
});

test("a quote is a text of its own, and a callout has its kind and title", () => {
  assert.deepEqual(parse("> [!NOTE] Mind **it**\n> Read.\n>\n> - one\nlazy\n\nAfter."), [
    { k: "quote", callout: "note", title: inline("Mind **it**"), body: "Read.\n\n- one\nlazy" },
    { k: "paragraph", text: ["After."] },
  ]);
});

test("references lead where their labels are defined, wherever that is, and a log's lines are words", () => {
  const blocks = parse("See [the docs][d], [Docs] and [^1], a[i].\n\n[d]: https://x.dev/a \"T\"\n[docs]: <b.md>\n[^1]: A note\ngoing on.\n\n[INFO]: server started");
  assert.deepEqual(blocks.map((b) => b.k), ["paragraph", "definition", "definition", "note", "paragraph"]);
  const d = definitions(blocks);
  assert.deepEqual([...d.links], [["d", "https://x.dev/a"], ["docs", "b.md"]]);
  assert.deepEqual([...d.notes], [["^1", 1]]);
  assert.equal(plainText((blocks[0] as { text: ReturnType<typeof inline> }).text), "See [the docs][d], [Docs] and [^1], a[i].");
  assert.ok(sameDefinitions(d, definitions(blocks)) && !sameDefinitions(d, definitions([])));
});

/** Texts that make every kind of block, and the turns a later line takes with an earlier one. */
const STREAMED = [
  "# Plan\n\nFirst we **read** the `tokens`.\nThen we parse\nthem.\n\nTitle\n=====\n\nSub\n--\n\n---\n\nend",
  "- one\n- two\n  - deep\n    more of it\n\n  still two\n- three\n\n1. a\n2. b\n\n10. c\nafter",
  "a | b\n|---|:-:|\n| 1 | 2 |\n| 3 | 4 |\n\nnot | a table\nreally\n\n| x |\n| - |\nrow | here\n",
  "```rust\nfn main() {}\n\n# not a heading\n```\n\n~~~\nopen fence to the end\n\n- not a list",
  "> quoted\n> more\n>\n> after a break\n\nplain\r\nwith CRLF\r\n\r\n* star\r\n\r\n  ```\r\n  code\r\n  ```\r\n",
  "Ünïcødé **größer** 太字 `héllo`\n\n\t- tabbed item\n\n  - in\n\n|a|b|\n|-|-|",
  "So:\n\n    code\n    more\n\n\n    after a gap\n\n   not code\n\n\tb\n  ",
  "- [ ] todo ~~old~~\n- [x] done\n  | k | v |\n  |---|---|\n  | a | b |\n\n  ```\n  in item\n  ```\n- after",
  "See [the docs][d] and [Docs] and [^1], a[i][j].\n\n[d]: https://x.dev/a \"T\"\n[docs]: <b.md>\n[^1]: A note\ngoing on.\n[^2]: Two\n\nend",
  "> [!CAUTION] Title **here**\n> - a\n> - b\n>   more\nlazy\n>\n> ```\n> code\n> ```\nout\n- item\n> again\n> > deep",
];

test("a text read as it streams reads as the whole text does at every point", () => {
  for (const src of STREAMED) {
    const s = new Stream();
    for (let end = 0; end <= src.length; end++) assert.deepEqual(s.read(src.slice(0, end)), parse(src.slice(0, end)), JSON.stringify(src.slice(0, end)));
  }
});

test("a streamed answer reads only what is after its settled blocks, and what is finished stays the same object", () => {
  const part = (n: number) => `## Part ${n}\n\nSome **words** about \`it\`.\n\n- one\n- two\n\n\`\`\`rs\nfn f${n}() {}\n\`\`\`\n\n`;
  const s = new Stream();
  let src = "";
  for (let n = 0; n < 200; n++) src += part(n);
  const first = s.read(src);
  const groups = grouped(first);
  [read.lines, read.words] = [0, 0];
  for (let n = 0; n < 100; n++) {
    src += "word ";
    s.read(src);
  }
  assert.ok(read.lines < 60_000, `${read.lines} characters of lines for 500 written after ${src.length}`);
  const last = s.read(src);
  assert.ok(first.every((b, i) => last[i] === b));
  const now = grouped(last, groups);
  assert.ok(groups.every((g, i) => now[i] === g));
});

test("a long list or table still going on reads each item's words once", () => {
  const written = (line: (n: number) => string, head = "") => {
    const s = new Stream();
    let src = head;
    let blocks: Block[] = [];
    read.words = 0;
    for (let n = 0; n < 400; n++)
      for (const piece of line(n).match(/[^ ]* ?/g)!) {
        src += piece;
        blocks = s.read(src);
      }
    return { blocks, before: blocks, s, src, words: read.words };
  };
  const list = written((n) => `- item **${n}** of it\n`);
  assert.equal(list.blocks.length, 400);
  assert.ok(list.words < 6 * list.src.length, `${list.words} for ${list.src.length}`);
  const more = list.s.read(`${list.src}- more`);
  assert.ok(list.blocks.every((b, i) => more[i] === b), "the items before are the same objects");
  const table = written((n) => `| ${n} | value | more |\n`, "| a | b | c |\n|---|---|---|\n");
  assert.ok(table.words < 8 * table.src.length, `${table.words} for ${table.src.length}`);
  const [a, b] = [table.blocks[0]!, table.s.read(`${table.src}| x |`)[0]!];
  assert.ok(a.k === "table" && b.k === "table" && a.rows.every((r, i) => b.rows[i] === r), "the rows before are the same objects");
});

test("text full of open marks is looked through in steps that grow as it does", () => {
  const n = 5_000;
  const texts = [
    "*a ", "**a ", "_a ", "*a _b ", "~~a ", "~a ~~b ", "`a ``b ", "[", "![", "[a](", "[a](b ", "[a][", "[^a", "<", "<https://a ", "(*a [b `c ", "https://", "***a **b *c ",
    "\\", "> ", ">", "- ", "|", "| a ", "#", "a|b\n", "a\n", "- - ", "**a*", "\n    a\n",
  ].map((mark) => mark.repeat(n));
  texts.push("*(a ".repeat(n) + " b)*".repeat(n), " *a _b".repeat(n) + "b_ a*".repeat(n), `${"[".repeat(n)}${"]".repeat(n)}(x)`);
  for (const src of texts) {
    [read.words, read.looked] = [0, 0];
    parse(src);
    assert.ok(read.words + read.looked <= 40 * src.length, `${read.words + read.looked} steps for ${src.length} of ${src.slice(0, 12)}`);
  }
});

test("a definition's title is told by its ends, and a line of nothing but quotes is no work", () => {
  const to = (s: string) => parse(s).map((b) => (b.k === "definition" ? b.to : b.k));
  assert.deepEqual(["[a]: b 'T'", "[a]: b (T)", "[a]: <b c> \"T\"", "[a]: b \"", "[a]: b \"T\" more", "[a]: b T"].map((s) => to(s)[0]), ["b", "b", "b c", "paragraph", "paragraph", "paragraph"]);
  // As a pattern tried from every quote this took minutes.
  assert.deepEqual(kinds(`[a]: ${'"'.repeat(1_000_000)} x`), ["paragraph"]);
});

test("words that look like a row's own key are not taken for the row", () => {
  const t = parse("2\n| a | b |\n\n| a | b |\n|---|---|\n| a | b |\n");
  assert.deepEqual(t, [
    { k: "paragraph", text: ["2\n| a | b |"] },
    { k: "table", head: [["a"], ["b"]], align: [undefined, undefined], rows: [[["a"], ["b"]]], under: 0 },
  ]);
});

test("odd sizes are read: thousands of blank lines in indented code, a table of thousands of columns", () => {
  const code = parse(`    a\n${"\n".repeat(300_000)}    b`);
  assert.ok(code.length === 1 && code[0]!.k === "code" && code[0]!.text.length === 300_003);
  const wide = (n: number) => parse(`${"|a".repeat(n)}|\n${"|-".repeat(n)}|\n|1|`)[0]!.k;
  assert.deepEqual([wide(100), wide(3000)], ["table", "paragraph"]);
});

test("a quote and a table read the way their first letter does", () => {
  assert.deepEqual(["1. سلام", "Hi سلام", "- שלום x", "12 | -", "", "ключ"].map(wayOf), ["rtl", "ltr", "rtl", "ltr", "ltr", "ltr"]);
});

test("what is read is built as elements, never handed to the page as HTML, and no picture is fetched", () => {
  const view = readFileSync(new URL("./markdown-view.tsx", import.meta.url), "utf8");
  assert.doesNotMatch(view, /innerHTML|insertAdjacentHTML|outerHTML|<img|<iframe/i);
});

test("groups are lists with what is under them, and blocks on their own", () => {
  const g = grouped(parse("Words\n\n- a\n  ```\n  x\n  ```\n- b\n\n[d]: https://x.dev\n\n```\ny\n```"));
  assert.deepEqual(g.map((x) => [x.list, x.blocks.length]), [[false, 1], [true, 3], [false, 1]]);
});

import assert from "node:assert/strict";
import { test } from "node:test";
import { aside, chosen, entriesOf, filterEntries, moved, slashContext, slashKey } from "./slash.ts";

const lib = {
  type: "library",
  builtins: [
    { name: "compact", description: "Summarize the older part of the conversation now" },
    { name: "help", description: "List the commands" },
    { name: "review", description: "Review the changes" },
  ],
  commands: [
    { name: "deploy", description: "Ship it", hint: "[env]", source: "project" },
    { name: "help", description: "A command of the project's own", hint: "", source: "user" },
  ],
  skills: [{ name: "pdf", description: "Work with PDF files", source: "user", path: "/x" }],
};

test("the library becomes entries: the chat's own first, a name once", () => {
  const e = entriesOf(lib);
  assert.deepEqual(e.map((x) => x.name), ["compact", "help", "review", "deploy", "pdf"]);
  assert.equal(e.find((x) => x.name === "help")!.kind, "builtin");
  assert.equal(e.find((x) => x.name === "deploy")!.hint, "[env]");
  assert.equal(e.find((x) => x.name === "pdf")!.kind, "skill");
  assert.deepEqual(entriesOf(undefined), []);
  assert.deepEqual(entriesOf({ builtins: [{ name: "/slashed", description: "d" }, { name: "has space" }, {}] }).map((x) => x.name), ["slashed"]);
});

test("a name is being typed only at the start of the box", () => {
  assert.deepEqual(slashContext("/", 1), { start: 0, query: "", chosen: [] });
  assert.deepEqual(slashContext("/com", 4), { start: 0, query: "com", chosen: [] });
  assert.deepEqual(slashContext("/pdf /dep", 9), { start: 5, query: "dep", chosen: ["pdf"] });
  assert.equal(slashContext("/usr/bin", 8), null);
  assert.equal(slashContext("run /com", 8), null);
  assert.equal(slashContext("/compact now", 12), null);
  assert.equal(slashContext("first\n/co", 9), null);
  assert.equal(slashContext("", 0), null);
  // The caret in the middle: only what is before it counts.
  assert.deepEqual(slashContext("/comp rest", 3), { start: 0, query: "co", chosen: [] });
});

test("matches: names that begin with it, then hold it, then descriptions", () => {
  const e = entriesOf(lib);
  assert.deepEqual(filterEntries(e, "").map((x) => x.name), ["compact", "help", "review", "deploy", "pdf"]);
  assert.equal(filterEntries(e, "re")[0].name, "review");
  // "pdf" is also in a description ("PDF files") but its name comes first.
  assert.equal(filterEntries(e, "PDF")[0].name, "pdf");
  // A description alone finds an entry.
  assert.deepEqual(filterEntries(e, "ship").map((x) => x.name), ["deploy"]);
  assert.deepEqual(filterEntries(e, "zzz"), []);
  // Names already chosen are not offered again.
  assert.equal(filterEntries(e, "", ["pdf"]).some((x) => x.name === "pdf"), false);
  assert.equal(filterEntries(e, "", [], 2).length, 2);
});

test("moving goes round the list", () => {
  assert.equal(moved(0, 3, "down"), 1);
  assert.equal(moved(2, 3, "down"), 0);
  assert.equal(moved(0, 3, "up"), 2);
  assert.equal(moved(1, 3, "home"), 0);
  assert.equal(moved(0, 3, "end"), 2);
  assert.equal(moved(1, 30, "pagedown"), 9);
  assert.equal(moved(25, 30, "pagedown"), 29);
  assert.equal(moved(3, 30, "pageup"), 0);
  assert.equal(moved(0, 0, "down"), 0);
});

test("keys: arrows move, Tab chooses, Enter chooses unless the name is whole, Escape closes", () => {
  assert.deepEqual(slashKey({ key: "ArrowDown" }, false), { act: "move", how: "down" });
  assert.deepEqual(slashKey({ key: "ArrowUp" }, false), { act: "move", how: "up" });
  assert.deepEqual(slashKey({ key: "Tab" }, true), { act: "choose" });
  assert.equal(slashKey({ key: "Tab", shiftKey: true }, false), null);
  assert.deepEqual(slashKey({ key: "Enter" }, false), { act: "choose" });
  assert.equal(slashKey({ key: "Enter" }, true), null);
  assert.equal(slashKey({ key: "Enter", shiftKey: true }, false), null);
  assert.deepEqual(slashKey({ key: "Escape" }, false), { act: "close" });
  // An input method composing, or a shortcut: the menu leaves the key alone.
  assert.equal(slashKey({ key: "Enter", isComposing: true }, false), null);
  assert.equal(slashKey({ key: "ArrowDown", ctrlKey: true }, false), null);
  assert.equal(slashKey({ key: "a" }, false), null);
});

test("choosing writes the name and a space, and keeps what follows the caret", () => {
  const c = slashContext("/co", 3)!;
  assert.deepEqual(chosen("/co", 3, c, "compact"), { value: "/compact ", caret: 9 });
  const d = slashContext("/pdf /de", 8)!;
  assert.deepEqual(chosen("/pdf /de", 8, d, "deploy"), { value: "/pdf /deploy ", caret: 13 });
  // Words after the caret stay, behind one space.
  const e = slashContext("/co later", 3)!;
  assert.deepEqual(chosen("/co later", 3, e, "compact"), { value: "/compact later", caret: 9 });
});

test("the words after a name", () => {
  const e = entriesOf(lib);
  assert.equal(aside(e.find((x) => x.name === "deploy")!), "[env] · project");
  assert.equal(aside(e.find((x) => x.name === "compact")!), "");
});

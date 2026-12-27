import assert from "node:assert/strict";
import { test } from "node:test";
import { build, clip, found, levelsOf, modelsOf, NAME_MOST, remember, type Info, type Levels, type Row } from "./model-menu.ts";

const ms = (n: number) => modelsOf(Array.from({ length: n }, (_, i) => `m${i + 1}`), "", []);

const said = (rows: Row[]) =>
  rows.map((r) => {
    switch (r.kind) {
      case "search": return "[search]";
      case "model": return `${r.checked ? "✓ " : ""}${r.name}`;
      case "more": return `> More models (${r.count})`;
      case "line": return "---";
      case "heading": return `#${r.text}`;
      case "level": return `${r.checked ? "✓ " : ""}${r.name}`;
      case "empty": return r.text;
    }
  });

const levels = (now: string): Levels => ({
  rows: [{ value: "default", name: "Default", note: "" }, { value: "low", name: "Low", note: "" }, { value: "high", name: "High", note: "" }],
  now,
});

test("three models are three rows, the one in force first and checked", () => {
  assert.deepEqual(said(build(ms(3), "m2", []).top), ["✓ m2", "m1", "m3"]);
});

test("eight models are five rows, a divider and More models holding the other three", () => {
  const m = build(ms(8), "m1", []);
  assert.deepEqual(said(m.top), ["✓ m1", "m2", "m3", "m4", "m5", "---", "> More models (3)"]);
  assert.deepEqual(said(m.more), ["m6", "m7", "m8"]);
  assert.equal(build(ms(5), "m1", []).top.length, 5);
});

test("the first five are the ones used last, then the gateway's order", () => {
  const m = build(ms(8), "m1", ["m7", "m3", "gone"]);
  assert.deepEqual(said(m.top).slice(0, 5), ["✓ m1", "m7", "m3", "m2", "m4"]);
  assert.deepEqual(said(m.more), ["m5", "m6", "m8"]);
  assert.deepEqual(remember(["a", "b"], "b"), ["b", "a"]);
  assert.deepEqual(remember(["a", "b"], "c"), ["c", "a", "b"]);
});

test("a model that does not think has no thinking section; one with levels has one, under a divider", () => {
  const infos: Info[] = [{ id: "small", thinking: false }, { id: "qwen", levels: [{ level: "xhigh", label: "Deep think" }, { level: "off", label: "No thinking" }], default_thinking: "xhigh" }];
  assert.equal(levelsOf("small", infos, [], "default"), undefined);
  const lv = levelsOf("qwen", infos, [], "off");
  assert.deepEqual(said(build(modelsOf(["qwen", "small"], "qwen", infos), "qwen", [], lv).top), ["✓ qwen", "small", "---", "#Thinking", "Default", "Deep think", "✓ No thinking"]);
  assert.equal(lv?.rows[0].note, "Arena's default: Deep think");
  assert.deepEqual(said(build(ms(2), "m1", [], levels("")).top).slice(2), ["---", "#Thinking", "✓ Default", "Low", "High"]);
  assert.deepEqual(said(build(ms(2), "m1", [], { rows: levels("").rows.slice(0, 1), now: "" }).top), ["✓ m1", "m2"]);
});

test("an empty list is one muted row", () => {
  assert.deepEqual(said(build([], "", []).top), ["No models"]);
  assert.deepEqual(said(build([], "", [], levels("")).top), ["No models"]);
});

test("a very long model name is cut with an ellipsis in the row and whole as its tooltip", () => {
  const long = "x".repeat(60);
  const m = build(modelsOf([long], "", []), "", []);
  const row = m.top[0];
  assert.ok(row.kind === "model");
  assert.equal([...row.name].length, NAME_MOST);
  assert.ok(row.name.endsWith("…"));
  assert.equal(row.tip, long);
  assert.equal(clip("m1"), "m1");
  const short = build(ms(1), "", []).top[0];
  assert.ok(short.kind === "model" && short.tip === "");
});

test("a list of more than twelve has a search field, which looks in every model", () => {
  assert.equal(build(ms(12), "m1", []).top[0].kind, "model");
  assert.equal(build(ms(13), "m1", []).top[0].kind, "search");
  assert.deepEqual(said(found(ms(20), "m1", [], "M2 0")), ["m20"]);
  assert.deepEqual(said(found(ms(20), "m1", [], "zzz")), ["No match"]);
});

test("a model's one line is its description, or why it cannot be chosen", () => {
  const infos: Info[] = [{ id: "a", description: "Fast and cheap\nmore" }, { id: "b", loaded: false }, { id: "c", loaded: false, on_request: true }];
  const got = modelsOf(["a", "b", "c", "d"], "a", infos);
  assert.deepEqual(got.map((m) => [m.note, m.enabled]), [["Fast and cheap", true], ["Not loaded now", false], ["Loads when asked", true], ["", true]]);
  const learned: Info[] = [{ id: "a", vision_learned: true }, { id: "b", description: "Fast", vision_learned: false }];
  assert.deepEqual(modelsOf(["a", "b"], "a", learned).map((m) => m.note), ["Sees images", "Fast · Cannot see images"]);
});

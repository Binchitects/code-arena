import assert from "node:assert/strict";
import { test } from "node:test";
import { Nav, type Past, type Screen, hashOf, screenOf } from "./nav.ts";

/** A browser's history: its entries, and which of them is shown. */
function browser(hash = "") {
  const entries: { state: unknown; hash: string }[] = [{ state: null, hash }];
  let at = 0;
  let nav: Nav | undefined;
  const past: Past = {
    get state() {
      return entries[at]!.state;
    },
    pushState: (state, _t, hash) => {
      entries.splice(at + 1);
      entries.push({ state: structuredClone(state), hash });
      at++;
    },
    replaceState: (state, _t, hash) => void (entries[at] = { state: structuredClone(state), hash }),
    go: (by) => {
      at += by;
      nav!.moved(entries[at]!.hash);
    },
  };
  const shown: Screen[] = [];
  const load = () => (nav = new Nav(past, entries[at]!.hash, (s) => shown.push(s)));
  load();
  return { get nav() { return nav!; }, load, back: () => past.go(-1), now: () => shown[shown.length - 1]!, at: () => at, entries };
}

test("every screen has an address, and is read back from it", () => {
  const screens: Screen[] = [
    { at: "work" }, { at: "history" }, { at: "new" }, { at: "search" }, { at: "schedules" }, { at: "folders" }, { at: "models", of: "new" },
    { at: "chat", row: "s:7f3a9c1e" }, { at: "chat", row: "c:a/b", before: "5" }, { at: "about", row: "s:1" }, { at: "task", row: "s:1", id: "task:x/2" },
    { at: "changes", row: "j:schedule:nightly:1" }, { at: "change", row: "s:1", path: "src/سبد خرید #1.ts" }, { at: "log", id: "schedule:nightly", run: "20261225-0300" },
  ];
  for (const s of screens) assert.deepEqual(screenOf(hashOf(s)), s);
  for (const hash of ["", "#", "#nothing", "#chat", "#task/s:1", "#%E0%A4%A"]) assert.deepEqual(screenOf(hash), { at: "work" }, hash);
});

test("each screen that is opened is one step, and Back goes one step back to the first", () => {
  const b = browser();
  b.nav.tab("history");
  b.nav.open({ at: "chat", row: "s:1" });
  b.nav.open({ at: "changes", row: "s:1" });
  b.nav.open({ at: "change", row: "s:1", path: "a.ts" });
  const seen = [];
  while (b.at() > 0) {
    b.back();
    seen.push(b.now().at);
  }
  assert.deepEqual(seen, ["changes", "chat", "history", "work"]);
});

test("on the plain list there is nothing to go back to: Android's Back there puts the app behind", () => {
  const b = browser();
  // Asked for once more, and gone away from and back: still the one entry the page began with.
  b.nav.tab("work");
  assert.equal(b.entries.length, 1);
  b.nav.tab("history");
  b.nav.tab("work");
  assert.equal(b.at(), 0);
});

test("the bar's screens never grow the way in circles", () => {
  const b = browser();
  for (let i = 0; i < 5; i++) for (const t of ["history", "new", "work"] as const) b.nav.tab(t);
  assert.deepEqual(b.now(), { at: "work" });
  assert.equal(b.at(), 0);
  b.nav.tab("work");
  assert.equal(b.entries[0]!.hash, "#work");
});

test("a page that was loaded again knows its way, and the arrow on a screen with nothing below goes to Work", () => {
  const b = browser();
  b.nav.open({ at: "chat", row: "s:1" });
  b.load();
  assert.deepEqual(b.now(), { at: "chat", row: "s:1" });
  b.nav.back();
  assert.deepEqual(b.now(), { at: "work" });
  const alone = browser("#chat/s%3A9");
  alone.nav.back();
  assert.deepEqual(alone.now(), { at: "work" });
});

test("a chat that was begun stands where New stood, and a row that has another name keeps its screen", () => {
  const b = browser();
  b.nav.tab("new");
  b.nav.instead({ at: "chat", row: "c:1" });
  b.nav.renamed("c:1", "s:1");
  assert.deepEqual(b.now(), { at: "chat", row: "s:1" });
  b.back();
  assert.deepEqual(b.now(), { at: "work" });
});

test("a chat's faces are one step over it however often they change, and Back leads to the chat and to the list", () => {
  const b = browser();
  b.nav.tab("history");
  b.nav.open({ at: "chat", row: "s:1", before: "5" });
  for (const at of ["changes", "about", "changes", "about"] as const) b.nav.face(at, "s:1");
  assert.deepEqual([b.now(), b.at()], [{ at: "about", row: "s:1" }, 3]);
  b.nav.face("about", "s:1");
  assert.equal(b.at(), 3);
  // By its own tab too, to the very place the chat was opened at.
  b.nav.face("chat", "s:1");
  assert.deepEqual([b.now(), b.at()], [{ at: "chat", row: "s:1", before: "5" }, 2]);
  b.nav.face("changes", "s:1");
  b.back();
  b.back();
  assert.deepEqual(b.now(), { at: "history" });
  // One that was opened with no chat below it gives its place to the chat.
  const alone = browser("#about/s%3A9");
  alone.nav.face("chat", "s:9");
  assert.deepEqual([alone.now(), alone.at()], [{ at: "chat", row: "s:9" }, 0]);
});

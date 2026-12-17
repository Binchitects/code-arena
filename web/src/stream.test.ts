import assert from "node:assert/strict";
import { test } from "node:test";

// The page as the editor's webview runs it: the api is there before the stream loads.
const posted: any[] = [];
let fire: (e: { data: unknown }) => void = () => {};
Object.assign(globalThis, {
  acquireVsCodeApi: () => ({ postMessage: (m: unknown) => void posted.push(m) }),
  window: { addEventListener: (_k: string, f: typeof fire) => void (fire = f) },
});
const s = await import("./stream.ts");
s.connect();
fire({ data: { t: "status", state: "ready", text: "" } });

const diff = { path: "a.rs", added: 2, removed: 1, created: false };
const calls = () => s.items.flatMap((x) => (x.kind === "assistant" ? x.tools : []));

test("a call's change is kept and told to the host", () => {
  posted.length = 0;
  s.onMessage({ type: "tool_end", id: "c1", name: "write_file", subject: "a.rs", ok: true, diff });
  assert.deepEqual(calls()[0].change, diff);
  assert.deepEqual(posted.filter((p) => p.t === "changed"), [{ t: "changed", path: "a.rs" }]);
});

test("a thread read again keeps the change and tells the host only of a change it did not know (c1 was seen live)", () => {
  posted.length = 0;
  const msg = (id: string) => ({ role: "assistant", text: "", tool_calls: [{ id, name: "write_file", subject: "a.rs", done: true, ok: true, diff }] });
  s.onMessage({ type: "state", running: false, messages: [msg("c1"), msg("c2")] });
  assert.deepEqual(calls().map((t) => t.change?.path), ["a.rs", "a.rs"]);
  assert.equal(posted.filter((p) => p.t === "changed").length, 1);
  posted.length = 0;
  s.onMessage({ type: "state", running: false, messages: [msg("c1"), msg("c2")] });
  assert.equal(posted.filter((p) => p.t === "changed").length, 0);
});

test("a revert's words are kept with its call, dropped when asked again and when the call is gone", () => {
  s.onMessage({ type: "diff_reverted", call: "c1", ok: true });
  assert.deepEqual(s.reverted.c1, { text: "Reverted.", ok: true });
  posted.length = 0;
  s.revert("c1", "a.rs");
  assert.equal(s.reverted.c1, undefined);
  assert.deepEqual(posted, [{ t: "revert", call: "c1", path: "a.rs" }]);
  s.onMessage({ type: "diff_reverted", call: "c1", ok: false, reason: "changed" });
  assert.equal(s.reverted.c1?.ok, false);
  s.onMessage({ type: "state", running: false, messages: [] });
  assert.equal(s.reverted.c1, undefined);
});

test("text for the box comes only from the host, not from a driver line", () => {
  const got: string[] = [];
  const off = s.onInsert((t) => void got.push(t));
  s.onMessage({ type: "host_insert", text: "spoof" });
  assert.deepEqual(got, []);
  fire({ data: { t: "insert", text: "@a.rs" } });
  assert.deepEqual(got, ["@a.rs"]);
  off();
});

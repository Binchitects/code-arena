import assert from "node:assert/strict";
import { test } from "node:test";

// The page in the editor's webview, as `stream.test.ts` has it: what it asks is seen here.
const posted: any[] = [];
let fire: (e: { data: unknown }) => void = () => {};
Object.assign(globalThis, {
  acquireVsCodeApi: () => ({ postMessage: (m: unknown) => void posted.push(m) }),
  window: { addEventListener: (_k: string, f: typeof fire) => void (fire = f) },
});
const s = await import("./stream.ts");
const { answering, compactsAt, modelLine, percent, readerOf, ringTip, windowLine } = await import("./window.ts");
s.connect();
fire({ data: { t: "status", state: "ready", text: "" } });

const info = [
  { id: "large", vision: true, tools: true, thinking: true },
  { id: "small", vision: false, tools: false, thinking: false },
];
const window = (model: string, size: number, tokens: number, used = 12_000) => ({
  context: { used, size, compact_at: 80, model, from: "gateway" },
  compact: { at: 80, target: 25, tokens },
});
const status = (model: string, size: number, tokens: number, more = {}) => ({ type: "status", model, mode: "ask", thinking: "default", running: false, ...window(model, size, tokens), ...more });
const asked = () => posted.splice(0).filter((m) => m.line && JSON.parse(m.line).type === "context").length;

test("a switch from a model of a million tokens to one of 256 thousand, and back, is in the ring at once", () => {
  s.onMessage({ type: "state", model: "large", mode: "ask", running: false, thinking: "default", models: ["large", "small"], model_info: info, messages: [], ...window("large", 1_000_000, 200_000) });
  assert.equal(ringTip(s.session.context, s.session.compact), "Context of large: 1%, 12K of 1M tokens, compacts at 20%");
  s.onMessage(status("small", 256_000, 200_000));
  assert.equal(s.session.context?.size, 256_000);
  assert.equal(ringTip(s.session.context, s.session.compact), "Context of small: 5%, 12K of 256K tokens, compacts at 78%");
  s.onMessage(status("small", 32_768, 26_214));
  // The share the person set is said as set: its tokens are a whole number, a hair under it.
  assert.equal(windowLine(s.session.context!, s.session.compact), "12K of 33K tokens · compacts at 80%");
  s.onMessage(status("small", 131_072, 104_857));
  assert.equal(compactsAt(s.session.context, s.session.compact), 80);
  s.onMessage(status("large", 1_000_000, 200_000));
  assert.equal(compactsAt(s.session.context, s.session.compact), 20);
});

test("what fills it is asked again when the model is another while the panel is open, and the old words are not kept", () => {
  s.setDetail({ open: true, data: { ...window("large", 1_000_000, 200_000), kinds: [], biggest: [] } as any });
  asked();
  s.onMessage(status("small", 256_000, 200_000));
  assert.equal(asked(), 1);
  assert.equal(s.detail.data, undefined, "the other model's parts are gone until its own come");
  s.setDetail({ open: false, data: undefined });
});

test("a step says the window of the model that answers, whichever is chosen meanwhile", () => {
  s.onMessage(status("large", 1_000_000, 200_000));
  // Chosen during the turn: the status says it as the next one, and leaves the window out.
  s.onMessage({ type: "status", model: "small", mode: "ask", thinking: "default", running: true });
  s.onMessage({ type: "step_end", context: { used: 40_000, size: 1_000_000, compact_at: 80, model: "large", from: "gateway" } });
  assert.deepEqual([s.session.context?.used, s.session.context?.size], [40_000, 1_000_000]);
  assert.equal(answering(s.session.context, s.session.model, true), "large");
  assert.equal(modelLine(s.session.context, s.session.model, true), "large, then small");
  // A picture sent into the turn is read by the one that answers; one queued, by the next.
  assert.equal(readerOf(s.session.context, s.session.model, true, true), "large");
  assert.equal(readerOf(s.session.context, s.session.model, true, false), "small");
  s.onMessage(status("small", 256_000, 200_000));
  assert.equal(modelLine(s.session.context, s.session.model, false), "small");
  assert.equal(answering(s.session.context, s.session.model, false), undefined);
});

test("what the models' list says anew is taken without another state", () => {
  s.onMessage({ type: "settings_changed", models: ["large", "small"], model_info: [info[0], { ...info[1], vision: true }] });
  assert.equal((s.session.modelInfo.find((m) => m.id === "small") as any).vision, true);
});

test("a session that says less is read as before", () => {
  assert.equal(compactsAt({ used: 1, size: 100, compact_at: 80 }, undefined), 80);
  assert.equal(compactsAt({ used: 1, size: 100, compact_at: null }, { at: 0, tokens: 50 }), undefined);
  assert.equal(percent(undefined), 0);
  assert.equal(percent({ used: 5, size: 0 }), 0);
  assert.equal(ringTip(undefined, undefined), "Context");
  assert.equal(modelLine({ used: 1, size: 2 }, "m", true), "m");
});

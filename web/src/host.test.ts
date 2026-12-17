import assert from "node:assert/strict";
import { test } from "node:test";
import { type Status, VsCodeTransport, inVsCode, loaderShown, onStatus } from "./host.ts";

function setup() {
  const posted: any[] = [];
  const got: unknown[] = [];
  const statuses: Status[] = [];
  let fire: (e: { data: unknown }) => void = () => {};
  const t = new VsCodeTransport(
    { postMessage: (m) => void posted.push(m) },
    { addEventListener: (_k, f) => void (fire = f) },
    { message: (m) => void got.push(m), status: (s) => void statuses.push(s) },
  );
  return { t, posted, got, statuses, fire: (data: unknown) => fire({ data }) };
}

test("the host is told by acquireVsCodeApi being a function", () => {
  assert.equal(inVsCode({}), false);
  assert.equal(inVsCode({ acquireVsCodeApi: 1 }), false);
  assert.equal(inVsCode({ acquireVsCodeApi: () => ({}) }), true);
});

test("ready is posted to the host", () => {
  const s = setup();
  s.t.ready();
  assert.deepEqual(s.posted, [{ t: "ready" }]);
});

test("nothing is sent until the driver is ready, and false says so", () => {
  const s = setup();
  assert.equal(s.t.send({ type: "state" }), false);
  s.fire({ t: "status", state: "starting", text: "" });
  assert.equal(s.t.send({ type: "state" }), false);
  assert.deepEqual(s.posted, []);
  s.fire({ t: "status", state: "ready", text: "" });
  assert.equal(s.t.send({ type: "state", n: 1 }), true);
  assert.deepEqual(s.posted, [{ t: "out", line: '{"type":"state","n":1}' }]);
  s.fire({ t: "status", state: "dropped", text: "gone" });
  assert.equal(s.t.send({ type: "x" }), false);
  assert.equal(s.posted.length, 1);
  assert.deepEqual(s.statuses.map((x) => x.state), ["starting", "ready", "dropped"]);
  assert.equal(s.statuses[2].text, "gone");
});

test("a line from the driver is parsed and handed on", () => {
  const s = setup();
  s.fire({ t: "in", line: '{"type":"text","delta":"hi"}' });
  assert.deepEqual(s.got, [{ type: "text", delta: "hi" }]);
});

test("unknown or broken messages are left out", () => {
  const s = setup();
  for (const d of [null, 3, "x", {}, { t: "in" }, { t: "in", line: "{not json" }, { t: "status" }, { t: "other" }]) s.fire(d);
  assert.deepEqual(s.got, []);
  assert.deepEqual(s.statuses, []);
  assert.equal(s.t.state, "starting");
});

test("a status that turns ready from not-ready sends hello and settings, again after a restart", () => {
  assert.deepEqual(onStatus("starting", "ready"), { connected: true, send: ["hello", "settings"] });
  assert.deepEqual(onStatus("dropped", "ready"), { connected: true, send: ["hello", "settings"] });
  assert.deepEqual(onStatus("ready", "ready"), { connected: true, send: [] });
  assert.deepEqual(onStatus("ready", "dropped"), { connected: false, send: [] });
  assert.deepEqual(onStatus("starting", "refused"), { connected: false, send: [] });
});

test("the connecting loader is hidden for the states that are a banner only", () => {
  for (const s of ["nofolder", "nocli", "refused"]) assert.equal(loaderShown(s), false);
  for (const s of ["starting", "ready", "dropped"]) assert.equal(loaderShown(s), true);
});

import assert from "node:assert/strict";
import { test } from "node:test";
import { PhoneTransport, type Status, VsCodeTransport, toHost, changeOf, inVsCode, inserted, loaderShown, onStatus, panelOf, revertedNote } from "./host.ts";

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
  for (const s of ["nofolder", "nocli", "refused", "silent", "crashed"]) assert.equal(loaderShown(s), false);
  for (const s of ["starting", "ready", "dropped"]) assert.equal(loaderShown(s), true);
});

test("the host's insert reaches the page, and only text does", () => {
  const posted: any[] = [];
  const got: string[] = [];
  let fire: (e: { data: unknown }) => void = () => {};
  new VsCodeTransport(
    { postMessage: (m) => void posted.push(m) },
    { addEventListener: (_k, f) => void (fire = f) },
    { message: () => {}, status: () => {}, insert: (t) => void got.push(t) },
  );
  fire({ data: { t: "insert", text: "@a.rs" } });
  fire({ data: { t: "insert", text: 5 } });
  assert.deepEqual(got, ["@a.rs"]);
});

test("a request to the host is posted as it is, driver ready or not", () => {
  const s = setup();
  s.t.post(toHost.diff("c1", "a.rs"));
  assert.deepEqual(s.posted, [{ t: "diff", call: "c1", path: "a.rs" }]);
});

test("the requests have the contract's shapes", () => {
  assert.deepEqual(toHost.revert("c", "p"), { t: "revert", call: "c", path: "p" });
  assert.deepEqual(toHost.changed("p"), { t: "changed", path: "p" });
  assert.deepEqual(toHost.open("p"), { t: "open", path: "p" });
  assert.deepEqual(toHost.open("p", 3), { t: "open", path: "p", line: 3 });
  assert.deepEqual(toHost.openFromTop("p"), { t: "open", path: "p", top: true });
});

test("a tool_end's diff is read, and what is not one is none", () => {
  assert.deepEqual(changeOf({ diff: { path: "a.rs", added: 2, removed: 1, created: true, lines: [] } }), {
    path: "a.rs", added: 2, removed: 1, created: true,
  });
  assert.deepEqual(changeOf({ diff: { path: "a.rs" } }), { path: "a.rs", added: 0, removed: 0, created: false });
  assert.equal(changeOf({}), undefined);
  assert.equal(changeOf({ diff: { path: "" } }), undefined);
  assert.equal(changeOf({ diff: 3 }), undefined);
  assert.equal(changeOf(null), undefined);
});

test("a revert's result says what happened", () => {
  assert.deepEqual(revertedNote({ type: "diff_reverted", call: "c", path: "p", ok: true }), { call: "c", text: "Reverted." });
  assert.match(revertedNote({ type: "diff_reverted", call: "c", ok: false, reason: "changed" })!.text, /changed since/);
  assert.match(revertedNote({ type: "diff_reverted", call: "c", ok: false, reason: "dirty" })!.text, /unsaved/);
  assert.match(revertedNote({ type: "diff_reverted", call: "c", ok: false, reason: "several" })!.text, /Rewind/);
  assert.equal(revertedNote({ type: "diff_reverted", call: "c", ok: false, reason: "zzz" })!.text, "Not reverted.");
  assert.equal(revertedNote({ type: "other", call: "c" }), undefined);
  assert.equal(revertedNote({ type: "diff_reverted" }), undefined);
});

test("inserted puts text at the end on its own line", () => {
  assert.equal(inserted("", "@a"), "@a");
  assert.equal(inserted("look", "@a"), "look\n@a");
  assert.equal(inserted("look\n", "@a"), "look\n@a");
  assert.equal(inserted("look", ""), "look");
});

test("each failed state has a message panel with the buttons that fit; the others have none", () => {
  const ids = (state: string, text = "x") => panelOf({ state, text })?.actions.map((a) => a.id);
  assert.deepEqual(ids("nofolder"), ["openFolder"]);
  assert.deepEqual(ids("nocli"), ["copyInstall", "installTerminal", "installPage", "chooseProgram", "checkAgain", "showLog"]);
  assert.deepEqual(ids("silent"), ["restart", "showLog"]);
  assert.deepEqual(ids("crashed"), ["restart", "showLog"]);
  assert.deepEqual(ids("refused"), ["restart", "showLog"]);
  for (const s of ["starting", "ready", "dropped", "whatever"]) assert.equal(panelOf({ state: s, text: "" }), null);
  assert.equal(panelOf({ state: "crashed", text: "it stopped (exit 3)" })?.text, "it stopped (exit 3)");
  for (const s of ["nofolder", "nocli", "silent", "crashed", "refused"]) assert.equal(panelOf({ state: s, text: "" })!.actions.filter((a) => a.primary).length, 1);
});

test("the host's gate (no Arena project chosen) reaches the page, and only a real one does", () => {
  const got: unknown[] = [];
  let fire: (e: { data: unknown }) => void = () => {};
  new VsCodeTransport(
    { postMessage: () => {} },
    { addEventListener: (_k, f) => void (fire = f) },
    { message: () => {}, status: () => {}, gate: (g) => void got.push(g) },
  );
  fire({ data: { t: "gate", held: true, text: "Choose an Arena project first." } });
  fire({ data: { t: "gate", held: false } });
  fire({ data: { t: "gate", held: "yes", text: "x" } });
  fire({ data: { t: "gate", text: "x" } });
  assert.deepEqual(got, [{ held: true, text: "Choose an Arena project first." }, { held: false, text: "" }]);
  // The button asks the host for the command by name, not by id.
  assert.deepEqual(toHost.command("chooseProject"), { t: "command", id: "chooseProject" });
});

test("the host's panel command reaches the page, and only a name does", () => {
  const got: string[] = [];
  let fire: (e: { data: unknown }) => void = () => {};
  new VsCodeTransport(
    { postMessage: () => {} },
    { addEventListener: (_k, f) => void (fire = f) },
    { message: () => {}, status: () => {}, panel: (s) => void got.push(s) },
  );
  fire({ data: { t: "panel", section: "skills" } });
  fire({ data: { t: "panel", section: 5 } });
  fire({ data: { t: "panel" } });
  assert.deepEqual(got, ["skills"]);
});

test("the Android app's page takes the first channel it is given, and each line of what comes over it", () => {
  let fire: (e: { data: unknown; ports: readonly unknown[] }) => void = () => {};
  const got: string[] = [];
  let opened = 0;
  const t = new PhoneTransport<string>(
    { addEventListener: (_k, f) => void (fire = f) },
    { heard: (l) => (l.startsWith("{") ? l : null), message: (m) => void got.push(m), open: () => void opened++ },
  );
  assert.equal(t.send({ type: "page_ready" }), false);
  const channel = () => ({ sent: [] as string[], onmessage: null as ((e: { data: unknown }) => void) | null, postMessage(m: string) { this.sent.push(m); } });
  const [port, other] = [channel(), channel()];
  fire({ data: "hello", ports: [other] });
  fire({ data: "port", ports: [] });
  assert.equal(opened, 0);
  fire({ data: "port", ports: [port] });
  fire({ data: "port", ports: [other] });
  assert.equal(opened, 1);
  assert.equal(t.send({ type: "page_ready" }), true);
  assert.deepEqual([port.sent, other.sent], [['{"type":"page_ready"}'], []]);
  port.onmessage!({ data: '{"a":1}\nnonsense\n{"b":2}\n' });
  port.onmessage!({ data: 5 });
  assert.deepEqual(got, ['{"a":1}', '{"b":2}']);
  assert.equal(other.onmessage, null);
});

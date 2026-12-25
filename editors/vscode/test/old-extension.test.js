"use strict";
// The extension under its first name (binchitects.code-arena) beside this one: this one starts nothing while the old one
// is there, says so once, takes it out only by the person's button, and starts when it is out.
const test = require("node:test");
const assert = require("node:assert/strict");
const { OLD_ID, REMOVE_COMMAND, besideOld } = require("../out/old-extension.js");

const ID = "binchitects.binchitects-code-arena";
const turn = () => new Promise((r) => setImmediate(r));

/** An editor with these extensions. `out`: what the editor does when it is told to take one out. */
function editor({ there = [], self = ID, out = "gone", answers = [] } = {}) {
  const e = { there: new Set(there), said: [], ran: [], bars: [], cmds: {}, started: 0, stopped: [], changed: () => undefined };
  const say = (kind) => (m, ...items) => { e.said.push([kind, m, items]); return Promise.resolve(answers.shift()); };
  const vs = {
    StatusBarAlignment: { Left: 1 },
    extensions: {
      getExtension: (id) => (e.there.has(id) ? { id, packageJSON: { version: "2.12.0" } } : undefined),
      onDidChange: (f) => { e.changed = f; return { dispose() {} }; },
    },
    window: {
      showWarningMessage: say("warning"), showInformationMessage: say("info"), showErrorMessage: say("error"),
      createStatusBarItem: () => { const b = { shown: false, show() { b.shown = true; }, dispose() { b.shown = false; } }; e.bars.push(b); return b; },
    },
    commands: {
      registerCommand: (id, f) => { e.cmds[id] = f; return { dispose() {} }; },
      executeCommand: async (id, ...a) => {
        e.ran.push([id, ...a]);
        if (id !== "workbench.extensions.uninstallExtension") return;
        if (out === "refused") throw new Error("it is not allowed here");
        if (out === "gone") { e.there.delete(a[0]); e.changed(); }
      },
    },
  };
  e.vs = vs;
  e.ctx = { extension: { id: self }, subscriptions: [] };
  e.start = () => besideOld(vs, e.ctx, () => ++e.started, (x) => { e.made = x; });
  return e;
}

test("with no old extension it starts at once, and says nothing", () => {
  const e = editor();
  e.start();
  assert.deepEqual([e.started, e.made, e.said, e.bars], [1, 1, [], []]);
  e.changed();
  assert.equal(e.started, 1, "another extension that comes or goes starts it no second time");
});

test("the old one itself, should it be this very code under the old name, is not in its own way", () => {
  const e = editor({ there: [OLD_ID], self: OLD_ID });
  e.start();
  assert.deepEqual([e.started, e.said, e.cmds], [1, [], {}], "nor does it take the new one's command");
});

test("beside the old one it starts nothing, says why once, and removes nothing by itself", async () => {
  const e = editor({ there: [OLD_ID] });
  e.start();
  await turn();
  e.changed();
  assert.equal(e.started, 0);
  assert.equal(e.said.length, 1);
  const [kind, words, items] = e.said[0];
  assert.equal(kind, "warning");
  assert.match(words, /old Code Arena extension \(binchitects\.code-arena 2\.12\.0\) is still installed.*the new one waits and the old one goes on.*your sessions and settings stay/);
  assert.deepEqual(items, ["Remove the Old Extension"]);
  assert.deepEqual(e.ran, []);
  assert.deepEqual([e.bars[0].shown, e.bars[0].command], [true, REMOVE_COMMAND], "the button stays where the message has gone");
});

test("the button takes the old one out; one that was not running is gone at once, and this one starts", async () => {
  const e = editor({ there: [OLD_ID], answers: ["Remove the Old Extension"] });
  e.start();
  await turn();
  assert.deepEqual(e.ran, [["workbench.extensions.uninstallExtension", OLD_ID]]);
  assert.deepEqual([e.started, e.bars[0].shown, e.said.length], [1, false, 1]);
});

test("one that has run stays until the window is loaded anew: that is offered, and nothing starts before", async () => {
  const e = editor({ there: [OLD_ID], out: "at the next load", answers: [undefined, "Reload Window"] });
  e.start();
  await e.cmds[REMOVE_COMMAND]();
  await turn();
  assert.equal(e.started, 0);
  assert.match(e.said[1][1], /is removed\. Reload the window/);
  assert.deepEqual(e.ran.map((x) => x[0]), ["workbench.extensions.uninstallExtension", "workbench.action.reloadWindow"]);
});

test("asked again where the window was not loaded anew, it offers that and does not ask VS Code a second time", async () => {
  const e = editor({ there: [OLD_ID], out: "at the next load", answers: [undefined, undefined, "Reload Window"] });
  e.start();
  await e.cmds[REMOVE_COMMAND]();
  await turn();
  assert.match(e.bars[0].text, /reload the window/);
  assert.match(e.bars[0].tooltip, /is removed\. Click to reload/);
  await e.cmds[REMOVE_COMMAND]();
  await turn();
  assert.deepEqual(e.said.map((x) => x[0]), ["warning", "info", "info"], "no error is shown");
  assert.match(e.said[2][1], /is removed\. Reload the window/);
  assert.deepEqual(e.ran.map((x) => x[0]), ["workbench.extensions.uninstallExtension", "workbench.action.reloadWindow"]);
  assert.equal(e.started, 0);
});

test("one that was removed in another window is refused by VS Code: loading this one anew is offered too", async () => {
  const e = editor({ there: [OLD_ID], out: "refused", answers: [undefined, "Reload Window"] });
  e.start();
  await e.cmds[REMOVE_COMMAND]();
  await turn();
  assert.match(e.said[1][1], /If it was removed in another window, reload this one\. If not, uninstall it in the Extensions view/);
  assert.deepEqual(e.said[1][2], ["Reload Window", "Show Extensions"]);
  assert.deepEqual(e.ran.at(-1), ["workbench.action.reloadWindow"]);
  assert.match(e.bars[0].text, /two extensions/, "it is not known to be out");
});

test("where VS Code does not remove it, it is said how to do it by hand", async () => {
  const e = editor({ there: [OLD_ID], out: "refused", answers: [undefined, "Show Extensions"] });
  e.start();
  await e.cmds[REMOVE_COMMAND]();
  assert.equal(e.started, 0);
  assert.match(e.said[1][1], /did not remove .*it is not allowed here.*identifier binchitects\.code-arena/);
  assert.deepEqual(e.ran.at(-1), ["workbench.extensions.search", `@installed ${OLD_ID}`]);
});

test("an old one that is installed later is told of too, and this one goes on", async () => {
  const e = editor();
  e.start();
  e.there.add(OLD_ID);
  e.changed();
  await turn();
  assert.equal(e.started, 1);
  assert.match(e.said[0][1], /Only one of the two can work in a window\. Remove/);
  assert.equal(e.bars[0].shown, true);
});

test("an editor that does not answer about its extensions keeps it from nothing", () => {
  const e = editor();
  e.vs.extensions.getExtension = () => { throw new Error("no answer"); };
  e.start();
  assert.equal(e.started, 1);
});

import assert from "node:assert/strict";
import { test } from "node:test";
import {
  FOLDER_QUESTION,
  folderTrustOf,
  hooksKey,
  hooksPendingOf,
  hooksTrustMessage,
  nextAsk,
  parentName,
  pluginKey,
  pluginTrustMessage,
  pluginsPendingOf,
  refusalOf,
  restricted,
  shouldAskFolder,
  splitHooks,
  trustSet,
} from "./trust.ts";

test("the folder is asked about once: never answered for and not asked here", () => {
  const t = folderTrustOf({ type: "trust", folder: "/w/repo", trusted: false, asked: false });
  assert.deepEqual(t, { folder: "/w/repo", trusted: false, asked: false });
  assert.equal(shouldAskFolder(t, ""), true);
  assert.equal(shouldAskFolder(t, "/w/repo"), false);
  assert.equal(shouldAskFolder(folderTrustOf({ folder: "/w/repo", trusted: false, asked: true }), ""), false);
  assert.equal(shouldAskFolder(folderTrustOf({ folder: "/w/repo", trusted: true, asked: true }), ""), false);
  assert.equal(shouldAskFolder(null, ""), false);
  assert.equal(folderTrustOf({ trusted: true }), null);
});

test("Restricted Mode is an answered no or none yet, never a yes", () => {
  assert.equal(restricted(folderTrustOf({ folder: "/a", trusted: false, asked: true })), true);
  assert.equal(restricted(folderTrustOf({ folder: "/a", trusted: true, asked: true })), false);
  assert.equal(restricted(null), false);
});

test("answers are exactly the driver's", () => {
  assert.deepEqual(trustSet(true), { type: "trust_set", trusted: true });
  assert.deepEqual(trustSet(false), { type: "trust_set", trusted: false });
  assert.deepEqual(trustSet(true, true), { type: "trust_set", trusted: true, parent: true });
  assert.equal(parentName("/home/me/work/repo"), "work");
  assert.equal(parentName("C:\\src\\app\\"), "src");
  assert.equal(parentName("/repo"), "");
});

test("a refusal for want of trust is told apart", () => {
  assert.deepEqual(refusalOf({ type: "format_done", ok: false, kind: "not_trusted", error: "The folder is not trusted." }), { text: "The folder is not trusted." });
  assert.match(refusalOf({ kind: "not_trusted" })!.text, /not trusted/);
  assert.equal(refusalOf({ kind: "failed" }), null);
  assert.equal(refusalOf(null), null);
});

const hooks = {
  type: "hooks",
  items: [],
  trusted: false,
  waiting: [
    { event: "PreToolUse", command: "./hooks/check", from: "the project's settings.json" },
    { event: "script", command: "hooks/check sha256 ab12", from: "a script the hooks run" },
  ],
  digest: "d1",
};

test("the hooks that wait are shown with their scripts and trusted by the digest they were listed with", () => {
  const p = hooksPendingOf(hooks)!;
  assert.equal(p.digest, "d1");
  const s = splitHooks(p);
  assert.equal(s.hooks.length, 1);
  assert.equal(s.scripts.length, 1);
  assert.deepEqual(hooksTrustMessage(p), { type: "hooks_trust", digest: "d1" });
  // Hooks that run, none at all, or waiting with no digest: nothing to ask.
  assert.equal(hooksPendingOf({ ...hooks, waiting: [] }), null);
  assert.equal(hooksPendingOf({ ...hooks, digest: undefined }), null);
  assert.equal(hooksPendingOf({ ...hooks, digest: "" }), null);
  assert.equal(hooksPendingOf({ type: "plugins" }), null);
});

const plugins = {
  type: "plugins",
  items: [
    { name: "kit", version: "2.0", on: true, trust: "never", hash: "h1", hooks: true, servers: [{ name: "kit-db", run: "/p/kit/db --x" }] },
    { name: "texts", version: "1", on: true, trust: "changed", hash: "h2", hooks: false, servers: [] },
    { name: "off", version: "1", on: false, trust: "never", hash: "h3", hooks: true, servers: [] },
    { name: "fine", version: "1", on: true, trust: "trusted", hash: "h4", hooks: true, servers: [] },
    { name: "old", version: "1", on: true, hooks: true, servers: [] },
  ],
};

test("a plugin asks only when it is on, runs something, and is not as it was trusted", () => {
  const p = pluginsPendingOf(plugins);
  assert.deepEqual(p.map((x) => x.name), ["kit"]);
  assert.equal(p[0].trust, "never");
  assert.equal(p[0].hash, "h1");
  assert.deepEqual(p[0].servers, [{ name: "kit-db", run: "/p/kit/db --x" }]);
  assert.deepEqual(pluginTrustMessage("kit"), { type: "plugin_set", name: "kit", on: true });
  assert.deepEqual(pluginsPendingOf({ type: "hooks" }), []);
});

test("one question at a time, and what was put off is not asked again until it changes", () => {
  const h = hooksPendingOf(hooks)!;
  const pl = pluginsPendingOf(plugins);
  const none = new Set<string>();
  assert.equal(nextAsk({ folder: "x", hooks: h, plugins: pl, put_off: none })!.kind, "folder");
  assert.equal(nextAsk({ folder: null, hooks: h, plugins: pl, put_off: none })!.kind, "hooks");
  const off = new Set([hooksKey(h)]);
  assert.equal(nextAsk({ folder: null, hooks: h, plugins: pl, put_off: off })!.kind, "plugins");
  off.add(pluginKey(pl[0]));
  assert.equal(nextAsk({ folder: null, hooks: h, plugins: pl, put_off: off }), null);
  // The hooks changed (another digest): asked again.
  assert.equal(nextAsk({ folder: null, hooks: { ...h, digest: "d2" }, plugins: [], put_off: off })!.kind, "hooks");
  assert.match(FOLDER_QUESTION, /trust/);
});

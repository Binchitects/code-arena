import assert from "node:assert/strict";
import { test } from "node:test";

// The page as the editor's webview runs it, connected to a driver that is ready.
const posted: any[] = [];
let fire: (e: { data: unknown }) => void = () => {};
Object.assign(globalThis, {
  acquireVsCodeApi: () => ({ postMessage: (m: unknown) => void posted.push(m) }),
  window: { addEventListener: (_k: string, f: typeof fire) => void (fire = f) },
});
const s = await import("../stream.ts");
const p = await import("./store.ts");
s.connect();
fire({ data: { t: "status", state: "ready", text: "" } });

const lines = () => posted.filter((m) => m.t === "out").map((m) => JSON.parse(m.line));
const driver = (m: unknown) => fire({ data: { t: "in", line: JSON.stringify(m) } });

test("opening on a section asks the driver for its data with the panels' key, and the replies fill it", () => {
  p.resetPanels();
  p.wirePanelCommands();
  posted.length = 0;
  fire({ data: { t: "panel", section: "servers" } });
  assert.equal(p.panel.open, true);
  assert.equal(p.panel.section, "servers");
  assert.deepEqual(lines(), [{ type: "servers", key: "panel:servers" }]);
  driver({ type: "servers", key: "panel:servers", items: [{ name: "fs", title: "Files", url: "", state: "connected", tools: 3, error: null, next_try: null, protocol: "1" }] });
  assert.equal(p.data.servers.items[0]!.name, "fs");
  // The native view's own push (no key) is as fresh.
  driver({ type: "servers", key: null, items: [] });
  assert.equal(p.data.servers.items.length, 0);
  assert.equal(p.data.servers.known, true);
});

test("a name that is not a section opens the panel where it was; closing ends it", () => {
  p.resetPanels();
  fire({ data: { t: "panel", section: "skills" } });
  fire({ data: { t: "panel", section: "bogus" } });
  assert.equal(p.panel.section, "skills");
  p.closePanel();
  assert.equal(p.panel.open, false);
});

test("a settings push while the settings are shown asks for the schema again, and not while another section is", () => {
  p.resetPanels();
  p.openPanel("settings");
  posted.length = 0;
  driver({ type: "settings" });
  assert.deepEqual(lines().map((l) => l.type), ["settings_schema"]);
  p.chooseSection("hooks");
  posted.length = 0;
  driver({ type: "settings" });
  assert.deepEqual(lines(), []);
  p.closePanel();
  posted.length = 0;
  driver({ type: "settings" });
  assert.deepEqual(lines(), []);
});

test("a memory edit sends the new words first and forgets the old ones after the list", () => {
  p.resetPanels();
  p.openPanel("memory");
  posted.length = 0;
  assert.equal(p.editMemory("old words", "new words", true), null);
  assert.deepEqual(lines(), [{ key: "panel:memory", type: "memory_remember", text: "new words", project: true }]);
  posted.length = 0;
  driver({ type: "notice", of: "memory_remember", text: "Remembered for this project, in Arena." });
  assert.deepEqual(lines(), []);
  driver({ type: "memory", online: true, items: [{ n: 4, text: "old words", own: true }, { n: 5, text: "new words", own: true }] });
  assert.deepEqual(lines(), [{ type: "memory_forget", n: 4, text: "old words", key: "panel:memory" }]);
  assert.equal(p.editing(), false);
  assert.equal(p.editMemory("a", "  ", false), "Nothing to remember.");
});

test("a file is opened and saved only by a name the panels edit, and a save is asked as save_user", () => {
  p.resetPanels();
  p.openPanel("hooks");
  posted.length = 0;
  assert.equal(p.openFile("keybindings.json"), false);
  assert.equal(p.openFile("settings.json"), true);
  assert.deepEqual(lines(), [{ key: "panel:hooks", type: "user_file", name: "settings.json" }]);
  driver({ type: "user_file", name: "settings.json", text: "{}", modified: 2 });
  assert.equal(p.data.file?.text, "{}");
  posted.length = 0;
  assert.equal(p.saveFile("settings.json", '{"a":1}'), true);
  assert.deepEqual(lines(), [{ key: "panel:hooks", type: "save_user", name: "settings.json", text: '{"a":1}' }]);
  driver({ type: "saved_user", name: "settings.json", modified: 3 });
  assert.equal(p.data.file?.saved, true);
  assert.equal(p.saveFile("../x.json", "x"), false);
  p.closePanel();
  assert.equal(p.data.file, null);
});

test("a provider's key goes under api_key and the panels keep no copy of it", () => {
  p.resetPanels();
  p.openPanel("providers");
  posted.length = 0;
  p.ask({ type: "provider_add", name: "groq", api_key: "sk-test-not-a-secret" }, "providers");
  assert.deepEqual(lines(), [{ key: "panel:providers", type: "provider_add", name: "groq", api_key: "sk-test-not-a-secret" }]);
  driver({ type: "provider_added", name: "groq", ok: true });
  driver({ type: "providers", allowed: true, items: [{ name: "groq", kind: "openai", url: "u", key: "here", models: [], more: 0 }], known: [] });
  assert.doesNotMatch(JSON.stringify(p.data), /sk-test/);
  assert.equal(p.data.provider?.ok, true);
});

test("the panels send nothing while the driver is not ready", () => {
  p.resetPanels();
  fire({ data: { t: "status", state: "dropped", text: "" } });
  posted.length = 0;
  assert.equal(p.refresh("skills"), false);
  assert.deepEqual(lines(), []);
  fire({ data: { t: "status", state: "ready", text: "" } });
});

test("leaving the panel with words not saved is held back, and says so; leaving after they are saved is not", () => {
  p.resetPanels();
  p.openPanel("hooks");
  p.setFileDirty(true);
  p.closePanel();
  assert.equal(p.panel.open, true);
  assert.equal(p.leaveBlocked(), true);
  p.chooseSection("plugins");
  assert.equal(p.panel.section, "hooks");
  p.setFileDirty(false);
  p.chooseSection("plugins");
  assert.equal(p.panel.section, "plugins");
  p.closePanel();
  assert.equal(p.panel.open, false);
});

test("the built-in skills switch is shown as the driver kept it: the skills are asked for again", () => {
  p.resetPanels();
  p.openPanel("skills");
  posted.length = 0;
  driver({ type: "setting_kept", key: "skills.builtIn" });
  assert.ok(lines().some((l) => l.type === "skills"), JSON.stringify(lines()));
  // Another setting, or another section, asks for nothing.
  posted.length = 0;
  driver({ type: "setting_kept", key: "agent.mode" });
  assert.deepEqual(lines(), []);
  p.chooseSection("hooks");
  posted.length = 0;
  driver({ type: "setting_kept", key: "skills.builtIn" });
  assert.deepEqual(lines(), []);
  p.closePanel();
});

test("the editor's open commands are heard by the page as a whole, not by views that a state panel hides", async () => {
  const { readFileSync } = await import("node:fs");
  const src = (f: string) => readFileSync(new URL(f, import.meta.url), "utf8").replace(/\/\/.*$/gm, "");
  const app = src("../app.tsx");
  assert.match(app.slice(app.indexOf("export function App()")), /^[^]{0,200}wirePanelCommands\(\);/, "App listens from its first line");
  assert.doesNotMatch(src("./view.tsx"), /wirePanelCommands\(/, "no view registers the listener when it mounts");
  // With no view mounted at all, a command is kept: the panel is open in the store for when the views come.
  p.resetPanels();
  p.wirePanelCommands();
  fire({ data: { t: "panel", section: "memory" } });
  assert.deepEqual([p.panel.open, p.panel.section], [true, "memory"]);
  p.closePanel();
});

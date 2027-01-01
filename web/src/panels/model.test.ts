import assert from "node:assert/strict";
import { test } from "node:test";
import {
  type Data,
  type Entry,
  SECTIONS,
  decide,
  editStep,
  editable,
  editableFile,
  empty,
  groupSettings,
  installWarning,
  keyWords,
  layerAllowed,
  memoryCheck,
  parseInput,
  partsOf,
  patchOf,
  providerProblem,
  providerRequest,
  requestsFor,
  sectionOf,
  serverState,
  setRequest,
  shown,
  skillNameProblem,
  sourceWords,
  switchMessages,
  titleOf,
  waitingLines,
} from "./model.ts";

const entry = (o: Partial<Entry>): Entry => ({
  key: "x.y",
  kind: "string",
  enum: null,
  min: null,
  max: null,
  default: "",
  description: "",
  section: "General",
  scope: "language",
  env: null,
  value: "",
  source: "default",
  written: {},
  in: [],
  locked: null,
  ...o,
});

test("every section has a request that asks the driver for its data, and a name the editor can use", () => {
  for (const s of SECTIONS) {
    assert.equal(sectionOf(s.id), s.id);
    const reqs = requestsFor(s.id);
    assert.ok(reqs.length > 0, s.id);
    for (const r of reqs) assert.match(String(r.key), /^panel:/, s.id);
  }
  assert.equal(sectionOf("nothing"), null);
  assert.deepEqual(requestsFor("settings").map((r) => r.type), ["settings_schema"]);
  assert.deepEqual(requestsFor("providers").map((r) => r.type), ["account", "providers"]);
});

test("the settings are searched by every word and grouped by section", () => {
  const list = [
    entry({ key: "agent.mode", description: "How tools ask", section: "Agent" }),
    entry({ key: "editor.fontSize", description: "Size of the font", section: "Editor" }),
    entry({ key: "editor.tabSize", description: "Tab width", section: "Editor" }),
    entry({ key: "git.autofetch", description: "", section: "" }),
  ];
  assert.deepEqual(groupSettings(list, "").map((g) => [g.section, g.entries.length]), [["Agent", 1], ["Editor", 2], ["Other", 1]]);
  assert.deepEqual(groupSettings(list, "FONT size").flatMap((g) => g.entries.map((e) => e.key)), ["editor.fontSize"]);
  assert.deepEqual(groupSettings(list, "editor nothing"), []);
  assert.deepEqual(groupSettings(list, "agent")[0]!.entries.map((e) => e.key), ["agent.mode"]);
});

test("a setting is titled as the window titles it", () => {
  assert.deepEqual(titleOf("workbench.editor.enablePreview"), ["Workbench › Editor", "Enable Preview"]);
  assert.deepEqual(titleOf("codeArena.pet"), ["Code Arena", "Pet"]);
  assert.deepEqual(titleOf("hooks"), ["", "Hooks"]);
  assert.deepEqual(titleOf("editor.unicodeHighlight.ambiguousCharacters2D"), ["Editor › Unicode Highlight", "Ambiguous Characters2 D"]);
});

test("a locked setting and an object cannot be changed in the form; a project cannot hold a setting that is yours alone", () => {
  assert.equal(editable(entry({})), true);
  assert.equal(editable(entry({ locked: "Your organization sets it." })), false);
  assert.equal(editable(entry({ kind: "object" })), false);
  assert.equal(layerAllowed(entry({ scope: "user" }), "project"), false);
  assert.equal(layerAllowed(entry({ scope: "project" }), "project"), true);
  assert.equal(layerAllowed(entry({ scope: "user" }), "user"), true);
});

test("the value shown is what the layer's file holds, else the value in force", () => {
  const e = entry({ value: 3, written: { project: 5 } });
  assert.equal(shown(e, "project"), 5);
  assert.equal(shown(e, "user"), 3);
  assert.equal(shown(entry({ value: 1, written: { user: 0 } }), "user"), 0);
});

test("a setting's input is checked as its kind needs, with the bounds", () => {
  const n = entry({ kind: "integer", min: 1, max: 10 });
  assert.deepEqual(parseInput(n, " 4 "), { ok: true, value: 4 });
  assert.equal(parseInput(n, "0").ok, false);
  assert.equal(parseInput(n, "11").ok, false);
  assert.equal(parseInput(n, "2.5").ok, false);
  assert.equal(parseInput(n, "").ok, false);
  assert.equal(parseInput(n, "abc").ok, false);
  assert.deepEqual(parseInput(entry({ kind: "number" }), "2.5"), { ok: true, value: 2.5 });
  assert.deepEqual(parseInput(entry({ kind: "string" }), " keep spaces "), { ok: true, value: " keep spaces " });
  assert.deepEqual(parseInput(entry({ kind: "string_list" }), "a\n\n b \n"), { ok: true, value: ["a", "b"] });
  assert.deepEqual(parseInput(entry({ kind: "number_list" }), "1, 2 3"), { ok: true, value: [1, 2, 3] });
  assert.equal(parseInput(entry({ kind: "number_list" }), "1, x").ok, false);
  const en = entry({ kind: "enum", enum: ["a", "b"] });
  assert.deepEqual(parseInput(en, "b"), { ok: true, value: "b" });
  assert.equal(parseInput(en, "c").ok, false);
  const bo = entry({ kind: "bool_or", enum: ["auto"] });
  assert.deepEqual(parseInput(bo, "true"), { ok: true, value: true });
  assert.deepEqual(parseInput(bo, "false"), { ok: true, value: false });
  assert.deepEqual(parseInput(bo, "auto"), { ok: true, value: "auto" });
  assert.equal(parseInput(bo, "maybe").ok, false);
  assert.equal(parseInput(entry({ kind: "object" }), "{}").ok, false);
});

test("a change is a set_setting for a layer, and a null forgets it", () => {
  assert.deepEqual(setRequest("a.b", 3, "project"), { type: "set_setting", key: "a.b", value: 3, where: "project" });
  assert.deepEqual(setRequest("a.b", null, "user"), { type: "set_setting", key: "a.b", value: null, where: "user" });
});

test("where a setting's value comes from is said in words", () => {
  assert.equal(sourceWords("default"), "default");
  assert.equal(sourceWords("user"), "your settings");
  assert.equal(sourceWords("env:CA_X"), "the variable CA_X");
  assert.equal(sourceWords("managed"), "your organization");
});

test("the driver's lists become the panels' data, whatever key they carry", () => {
  const was = empty();
  const skills = patchOf({ type: "skills", key: 7, groups: [{ id: "yours", title: "Yours", skills: [] }], can_arena: true }, was) as Partial<Data>;
  assert.deepEqual(skills.skills, { known: true, groups: [{ id: "yours", title: "Yours", skills: [] }], can_arena: true, builtin: true });
  assert.equal((patchOf({ type: "skills", groups: [], builtin: false }, was) as Partial<Data>).skills?.builtin, false);
  const mem = patchOf({ type: "memory", online: true, items: [{ n: 1, text: "a", kind: "k", where: "person", pinned: false, own: true }] }, was) as Partial<Data>;
  assert.equal(mem.memory?.items.length, 1);
  assert.equal(mem.memory?.known, true);
  const hooks = patchOf({ type: "hooks", items: [], trusted: false, waiting: [{ event: "e", command: "c", from: "f" }], digest: "d" }, was) as Partial<Data>;
  assert.equal(hooks.hooks?.trusted, false);
  assert.equal(hooks.hooks?.digest, "d");
  assert.equal((patchOf({ type: "hooks", items: [], trusted: null, waiting: [] }, was) as Partial<Data>).hooks?.trusted, null);
  const srv = patchOf({ type: "servers", items: [{ name: "n", state: "connected", tools: 2 }] }, was) as Partial<Data>;
  assert.equal(srv.servers?.items[0]!.name, "n");
  const perms = patchOf({ type: "permissions", rules: [{ rule: "Bash(ls)", allow: true }] }, was) as Partial<Data>;
  assert.equal(perms.permissions?.rules.length, 1);
  const sty = patchOf({ type: "output_styles", items: [{ name: "a", description: "", from: "" }], current: "a" }, was) as Partial<Data>;
  assert.equal(sty.permissions?.current, "a");
  assert.equal(patchOf({ type: "tool_start" }, was), null);
  assert.equal(patchOf(null, was), null);
  assert.equal(patchOf("text", was), null);
});

test("the answer to a setting is kept or refused with the driver's words", () => {
  const was = empty();
  assert.deepEqual((patchOf({ type: "setting_kept", key: "a" }, was) as Partial<Data>).setting, { key: "a", ok: true, error: "" });
  assert.deepEqual((patchOf({ type: "setting_refused", key: "a", error: "not so" }, was) as Partial<Data>).setting, { key: "a", ok: false, error: "not so" });
});

test("only the panels' own notices are taken, and a kept message says it waits for the turn's end", () => {
  const was = empty();
  assert.equal(patchOf({ type: "notice", text: "hi" }, was), null);
  assert.equal(patchOf({ type: "notice", text: "hi", of: "schedule_save" }, was), null);
  const said = patchOf({ type: "notice", text: "Removed x.", of: "plugin_remove" }, was) as Partial<Data>;
  assert.deepEqual(said.said, { of: "plugin_remove", text: "Removed x.", error: false });
  const waiting = patchOf({ type: "deferred", of: "hooks_trust" }, was) as Partial<Data>;
  assert.deepEqual(waiting.waiting, ["hooks_trust"]);
  const later = patchOf({ type: "notice", text: "ok", of: "hooks_trust" }, { ...was, waiting: ["hooks_trust"] }) as Partial<Data>;
  assert.deepEqual(later.waiting, []);
  const refused = patchOf({ type: "refused", of: "plugin_set", reason: "Wait." }, was) as Partial<Data>;
  assert.equal(refused.said?.error, true);
});

test("a provider's reply never carries anything but its name and words", () => {
  const was = empty();
  const added = patchOf({ type: "provider_added", name: "groq", ok: false, error: "key refused", key: "sk-should-not-be-here" }, was) as Partial<Data>;
  assert.deepEqual(added.provider, { name: "groq", ok: false, error: "key refused", removed: false });
  assert.doesNotMatch(JSON.stringify(added), /sk-should/);
  const wait = patchOf({ type: "provider_added", name: "g", ok: true }, { ...was, waiting: ["provider_add", "hooks_trust"] }) as Partial<Data>;
  assert.deepEqual(wait.waiting, ["hooks_trust"]);
  const list = patchOf({ type: "providers", allowed: true, items: [{ name: "groq", kind: "openai", url: "u", key: "here", models: [], more: 0 }], known: [] }, was) as Partial<Data>;
  assert.equal(list.providers?.items[0]!.key, "here");
});

test("a provider is added with the key under api_key and only the fields given", () => {
  assert.deepEqual(providerRequest(" groq ", "", "", "sk-1"), { type: "provider_add", name: "groq", api_key: "sk-1" });
  assert.deepEqual(providerRequest("mine", " https://x/v1 ", "openai", ""), { type: "provider_add", name: "mine", url: "https://x/v1", kind: "openai" });
  assert.ok(!("key" in providerRequest("a", "", "", "k")));
  const known = [{ name: "groq", kind: "openai", url: "u", key_env: "GROQ_API_KEY", about: "" }];
  assert.equal(providerProblem("", "", known), "A name is needed.");
  assert.match(providerProblem("a b", "", known)!, /letters/);
  assert.match(providerProblem("mine", "", known)!, /address/);
  assert.equal(providerProblem("groq", "", known), null);
  assert.equal(providerProblem("mine", "https://x", known), null);
});

test("the words for a key say where it comes from and never what it is", () => {
  assert.equal(keyWords({ name: "a", kind: "openai", url: "", key: "here", models: [], more: 0 }), "Key kept on this computer");
  assert.equal(keyWords({ name: "a", kind: "openai", url: "", key: "env", key_env: "A_KEY", models: [], more: 0 }), "Key read from A_KEY");
  assert.match(keyWords({ name: "a", kind: "openai", url: "", key: "none", key_env: "A_KEY", models: [], more: 0 }), /A_KEY/);
});

test("a memory is edited by remembering the new words, then forgetting the old ones where the list now has them", () => {
  const start = { old: "old words", text: "new words", project: true, stage: "remembering" as const };
  let r = editStep(start, { type: "notice", of: "memory_remember", text: "Remembered for this project, in Arena." });
  assert.equal(r.send, null);
  assert.equal(r.edit?.stage, "listing");
  r = editStep(r.edit, { type: "memory", items: [{ n: 1, text: "new words", own: true }, { n: 2, text: "old words", own: true }] });
  assert.deepEqual(r.send, { type: "memory_forget", n: 2, text: "old words", key: "panel:memory" });
  assert.equal(r.edit, null);
});

test("a memory edit stops, with the old one kept, when the remember is refused or the old one is gone or not the person's", () => {
  const start = { old: "o", text: "n", project: false, stage: "remembering" as const };
  assert.deepEqual(editStep(start, { type: "notice", of: "memory_remember", error: true, text: "no" }), { send: null, edit: null });
  assert.deepEqual(editStep(start, { type: "refused", of: "memory_remember" }), { send: null, edit: null });
  const listing = { ...start, stage: "listing" as const };
  assert.deepEqual(editStep(listing, { type: "memory", items: [{ n: 1, text: "n", own: true }] }), { send: null, edit: null });
  assert.deepEqual(editStep(listing, { type: "memory", items: [{ n: 1, text: "o", own: false }] }), { send: null, edit: null });
  assert.deepEqual(editStep({ ...listing, old: "same", text: "same" }, { type: "memory", items: [{ n: 1, text: "same", own: true }] }), { send: null, edit: null });
  assert.deepEqual(editStep(start, { type: "memory", items: [] }), { send: null, edit: start });
  assert.deepEqual(editStep(null, { type: "memory", items: [] }), { send: null, edit: null });
});

test("a memory is at most 500 characters and not empty", () => {
  assert.equal(memoryCheck("   "), "Nothing to remember.");
  assert.equal(memoryCheck("a".repeat(500)), null);
  assert.match(memoryCheck("a".repeat(501))!, /500/);
  assert.equal(memoryCheck("é".repeat(500)), null);
});

test("the skill name, the editable files and the plugin words", () => {
  assert.equal(skillNameProblem("code-review"), null);
  assert.equal(skillNameProblem("a_b"), null);
  assert.ok(skillNameProblem("Code"));
  assert.ok(skillNameProblem("-x"));
  assert.ok(skillNameProblem(""));
  assert.equal(editableFile("settings.json"), true);
  assert.equal(editableFile("skills/my-skill/SKILL.md"), true);
  assert.equal(editableFile("skills/../x/SKILL.md"), false);
  assert.equal(editableFile("keybindings.json"), false);
  assert.equal(editableFile("../settings.json"), false);
  assert.match(installWarning("https://example.com/p.git"), /downloaded/);
  assert.match(installWarning("/home/me/p"), /folder/);
  assert.equal(partsOf({ name: "p", version: "1", description: "", on: true, yours: true, project: false, servers: [{ name: "s", run: "x" }], skills: ["a", "b"], commands: [], agents: 0, hooks: 1 }), "2 skills, 1 hook, 1 MCP server");
  assert.equal(partsOf({ name: "p", version: "1", description: "", parts: "3 commands", on: true, yours: true, project: false, servers: [], skills: [], commands: [], agents: [], hooks: [] }), "3 commands");
  assert.equal(serverState({ name: "n", title: "", url: "", state: "connected", tools: 1, error: null, next_try: null, protocol: null }), "Connected, 1 tool");
  assert.equal(serverState({ name: "n", title: "", url: "", state: "failed", tools: 0, error: "x", next_try: null, protocol: null }), "Failed");
  assert.equal(serverState({ name: "n", title: "", url: "", state: "failed", tools: 0, error: "needs sign-in: run it", next_try: null, protocol: null, needs_sign_in: true }), "Needs sign-in");
  assert.deepEqual(waitingLines([{ event: "PostToolUse", command: "cargo fmt", from: "p" }]), ["PostToolUse: cargo fmt"]);
});

test("a user file's reply is taken only for the file an editor was opened on", () => {
  const was: Data = { ...empty(), file: { name: "settings.json", text: "", modified: 0, error: "", saved: false, loading: true } };
  const got = patchOf({ type: "user_file", name: "settings.json", text: "{}", modified: 5 }, was) as Partial<Data>;
  assert.deepEqual(got.file, { name: "settings.json", text: "{}", modified: 5, error: "", saved: false, loading: false });
  assert.equal(patchOf({ type: "user_file", name: "keybindings.json", text: "{}" }, was), null);
  assert.equal(patchOf({ type: "user_file", name: "settings.json", text: "{}" }, empty()), null);
  const saved = patchOf({ type: "saved_user", name: "settings.json", modified: 9 }, { ...was, file: { ...was.file!, loading: false } }) as Partial<Data>;
  assert.equal(saved.file?.saved, true);
  const bad = patchOf({ type: "saved_user", name: "settings.json", error: "not JSON" }, was) as Partial<Data>;
  assert.equal(bad.file?.saved, false);
  assert.equal(bad.file?.error, "not JSON");
});

test("a field that was only passed through writes nothing, and one that was changed is checked then sent once", () => {
  // An unset string or list shows as empty: leaving it as it is is not a change.
  assert.deepEqual(decide(entry({ kind: "string" }), null, ""), { do: "none" });
  assert.deepEqual(decide(entry({ kind: "string_list" }), null, ""), { do: "none" });
  assert.deepEqual(decide(entry({ kind: "string_list" }), [], ""), { do: "none" });
  assert.deepEqual(decide(entry({ kind: "integer" }), 4, "4"), { do: "none" });
  assert.deepEqual(decide(entry({ kind: "integer" }), null, ""), { do: "none" });
  assert.deepEqual(decide(entry({ kind: "integer", min: 1 }), 4, "9"), { do: "send", value: 9 });
  assert.deepEqual(decide(entry({ kind: "integer", min: 1 }), 4, "0"), { do: "error", error: "At least 1." });
  assert.deepEqual(decide(entry({ kind: "integer" }), 4, ""), { do: "error", error: "A number is needed." });
  assert.deepEqual(decide(entry({ kind: "string_list" }), ["a"], "a\nb"), { do: "send", value: ["a", "b"] });
  assert.deepEqual(decide(entry({ kind: "string_list" }), ["a", "b"], "a\n\nb\n"), { do: "none" });
  assert.deepEqual(decide(entry({ kind: "enum", enum: ["a", "b"] }), "a", "b"), { do: "send", value: "b" });
  assert.deepEqual(decide(entry({ kind: "number" }), 2, "2.0"), { do: "none" });
});

test("a message kept or refused is the panels' only when it is one the panels sent", () => {
  const was = empty();
  assert.equal(patchOf({ type: "deferred", of: "schedule_save" }, was), null);
  assert.equal(patchOf({ type: "refused", of: "send", reason: "x" }, was), null);
  assert.deepEqual((patchOf({ type: "deferred", of: "set_setting" }, was) as Partial<Data>).waiting, ["set_setting"]);
  const kept = patchOf({ type: "setting_kept", key: "a" }, { ...was, waiting: ["set_setting"] }) as Partial<Data>;
  assert.deepEqual(kept.waiting, []);
});

test("a skill's switch turns it off where it lives, and on where it is off", () => {
  const s = { name: "tagger", description: "", origin: "", open: null, off: true, off_project: true, off_yours: true };
  assert.deepEqual(switchMessages({ ...s, off: false }, "project", false), [{ type: "skill_off", name: "tagger", scope: "project", off: true }]);
  assert.deepEqual(switchMessages({ ...s, off: false }, "builtin", false), [{ type: "skill_off", name: "tagger", scope: "yours", off: true }]);
  assert.deepEqual(switchMessages(s, "project", true).map((m) => m.scope), ["project", "yours"]);
  assert.deepEqual(switchMessages({ ...s, off_project: false }, "project", true).map((m) => m.scope), ["yours"]);
  assert.deepEqual(switchMessages({ ...s, off_project: false, off_yours: false }, "yours", true).map((m) => m.scope), ["yours"]);
});

test("the skills list keeps what marks a skill off, and a refused switch is said", () => {
  const was = empty();
  const listed = patchOf({ type: "skills", groups: [{ id: "project", title: "This project", skills: [{ name: "a", description: "", origin: "", open: null, off: true, off_project: true }] }] }, was) as Partial<Data>;
  assert.equal(listed.skills?.groups[0]?.skills[0]?.off, true);
  const refused = patchOf({ type: "skill_off", name: "a", scope: "world", error: "A skill is turned off for project or yours." }, was) as Partial<Data>;
  assert.deepEqual(refused.said, { of: "skill_off", text: "A skill is turned off for project or yours.", error: true });
  assert.equal((patchOf({ type: "skill_off", name: "a", scope: "project", off: true, changed: true }, was) as Partial<Data>).said, null);
});

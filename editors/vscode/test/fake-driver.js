// A stand-in for `code-arena ide --stdio --client vscode`, shaped like the real driver:
//  - lines addressed to a face are prefixed {"to_face":N,"type":...}, so "type" is not the first key;
//  - its own remote_hello is written BEFORE it refuses a client (remote_refused), then it exits;
//  - it sends no `state` until it is sent {"type":"hello"} (the server injects that over the WebSocket).
// FAKE_MODE: normal | refuse | refuse-late | silent | mute | crash | crash-always | exit-early | deaf  (silent: says hello,
// then nothing; mute: never says hello; crash: exits 3 after the first hello only; crash-always: every start; exit-early:
// exits before any hello; deaf ignores quit; refuse-late refuses 150 ms
// after the hello). FAKE_ALIVE_MS sets the alive period. FAKE_ALIVE_PREFIX=1 prefixes alive lines too.
// editor_* / diff_* : with --client vscode, editor_state / editor_diagnostics are accepted silently (appended to the file
// FAKE_LOG names, when set), diff_get is answered with a to_face-prefixed diff_content (before = "before of PATH",
// after = "after of PATH"; path "gone.txt" -> error "gone", "big.txt" -> "big"), diff_revert with diff_reverted; for
// another client every such message is answered with a notice "Only an editor client can ...".
// editor_mcp / editor_mcp_resolve: answered (to_face-prefixed) only when the hello's can has "mcp", else a notice;
// editor_mcp -> items arena + coreIntel (scope "scope-1"), FAKE_MCP=off -> items [] with a reason; resolve{id} ->
// headers carrying the fake key sk-fakekey0000test (FAKE_MCP=nope lists an item "nope" whose resolve is answered by an error line; id "mute" -> no answer).
// FAKE_MCP_LOG names a file that gets one line {type,id,can} per such message (never FAKE_LOG).
// FAKE_PROTOCOL / FAKE_VERSION set the protocol and version of its own hello (default 2 and 9.9.9).
// FAKE_START_MS holds the program for that long before it does anything (a slow start, as node is on a loaded Windows machine).
// FAKE_END_MS holds a crashing program for that long before it is gone (an end that a loaded Windows machine tells late).
// FAKE_COUNT names a file that counts starts. FAKE_LOUD_STDERR=1 writes a long line to stderr in two parts.
"use strict";
const fs = require("node:fs");
const mode = process.env.FAKE_MODE || "normal";
const hold = (ms) => { if (ms) Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, Number(ms)); };
hold(process.env.FAKE_START_MS);
const aliveMs = Number(process.env.FAKE_ALIVE_MS || 50);
if (process.argv.includes("--version")) {
  console.log("code-arena 9.9.9");
  process.exit(0);
}
if (mode === "exit-early") process.exit(4);
let starts = 1;
if (process.env.FAKE_COUNT) {
  try { starts = Number(fs.readFileSync(process.env.FAKE_COUNT, "utf8")) + 1; } catch { /* first start */ }
  fs.writeFileSync(process.env.FAKE_COUNT, String(starts));
}
const client = process.env.FAKE_CLIENT || process.argv[process.argv.indexOf("--client") + 1];
const out = (o) => process.stdout.write(JSON.stringify(o) + "\n");
const face = (o) => out({ to_face: 1, ...o });
process.stderr.write(`args=${process.argv.slice(2).join(" ")} cwd=${process.cwd()}\n`);
// FAKE_VIEWS=1: answers the editor's list requests (sessions, tools, servers, plugins, hooks, projects) as the real driver
// shapes them. FAKE_PROJECT: held | chosen | none | silent (refuses a send for want of a project but says nothing of it in
// state) | (unset: an older driver that says nothing of a project).
// FAKE_REQ_LOG names a file that gets every request line. FAKE_VIEWS=old: none of that (unknown types are echoed).
let session = "s1";
let chosen = process.env.FAKE_PROJECT === "chosen" ? { id: "p1", name: "Payments" } : null;
let permMode = "ask";
const off = new Set(["Arena's project"]);
const projectField = () => {
  const p = process.env.FAKE_PROJECT;
  if (!p || p === "silent") return {};
  if (p === "own") return { project: { needed: true, held: false, current: chosen } };
  return { project: { needed: p !== "none", held: p !== "none" && !chosen, current: chosen } };
};
const stateFields = () => ({ session, root: "proj", mode: permMode, running: false, ...projectField(), ...(process.env.FAKE_LEGACY === "offer" ? { legacy_chats: { count: 2, said: "Found 2 chats from the older Code Arena (.NET). Bring them over?" } } : {}) });
const toolGroups = () => [
  { id: "Code Arena's own", title: "Code Arena's own", description: "Always on.", on: true, locked: true, ask_first: false, functions: ["read_file", "run_shell"], loaded: true },
  { id: "github", title: "GitHub", description: "Issues.", on: !off.has("github"), locked: false, ask_first: true, functions: ["issues"], loaded: true },
  { id: "Arena's project", title: "Arena's project", description: "The plan.", on: !off.has("Arena's project"), locked: false, ask_first: true, functions: ["project_plan"], loaded: true },
];
function views(m) {
  switch (m.type) {
    case "sessions": return [{ type: "sessions", items: [
      { id: "s1", title: "Fix the build", days: 0, messages: 4, chat: false, unsent: false, current: session === "s1" },
      { id: "s2", title: "Add tests", days: 1, messages: 2, chat: true, unsent: false, current: session === "s2", imported: true },
      { id: "s3", title: "", days: 40, messages: 0, chat: false, unsent: false, current: false },
    ] }];
    case "legacy_scan": return [{ type: "legacy_found", count: process.env.FAKE_LEGACY === "none" ? 0 : 2, said: "Found 2 chats from the older Code Arena (.NET). Bring them over?" }];
    case "legacy_import": return [{ type: "legacy_done", dry_run: false, imported: 2, messages: 9, said: "Brought over 2 chats (9 messages)." }];
    case "legacy_dismiss": return [{ type: "legacy_found", count: 0 }];
    case "session_new": session = "s9"; return [{ type: "state", n: 2, ...stateFields() }];
    case "session_resume": session = m.id; return [{ type: "state", n: 2, ...stateFields() }];
    case "session_search": return [{ type: "session_found", words: m.words, items: [{ id: "s2", seq: 3, text: `we ${m.words} here` }] }];
    case "tools": return [{ type: "tools", key: m.key ?? null, groups: toolGroups() }];
    case "tools_set": if (m.on) off.delete(m.group); else off.add(m.group); return [{ type: "tools", key: m.group, group: m.group, groups: toolGroups() }];
    case "servers": return [{ type: "servers", key: null, items: [
      { name: "github", title: "GitHub", url: "https://gh.test/mcp", state: "connected", tools: 1, error: null, next_try: null, protocol: "2025-06-18" },
      { name: "docs", title: "Docs", url: "https://docs.test/mcp", state: "failed", tools: 0, error: "refused", next_try: null, protocol: null },
    ] }];
    case "servers_retry": return [{ type: "servers", key: null, items: [] }];
    case "tool_settings": return [{ type: "tool_settings", key: null, tools: [
      { name: "read_file", group: "Code Arena's own", enabled: true, asks: "never" },
      { name: "run_shell", group: "Code Arena's own", enabled: true, asks: "mode" },
      { name: "issues", group: "github", enabled: false, asks: "ask" },
    ] }];
    case "plugins": return [{ type: "plugins", items: [{ name: "lint", version: "1.0", description: "Lints.", on: true, yours: true, project: false }] }];
    case "plugin_set": return [{ type: "plugins", items: [{ name: m.name, version: "1.0", description: "Lints.", on: m.on }] }];
    case "hooks": return [{ type: "hooks", items: [{ event: "PreToolUse", command: "echo hi", from: "yours" }, { event: "PreToolUse", command: "echo hi", from: "yours" }], trusted: null, waiting: [{ event: "Stop", command: "make", from: "project" }] }];
    // The page's feature panels (FAKE_VIEWS): the replies carry the request's key back, as the real driver's do.
    case "skills": return [{ type: "skills", key: m.key ?? null, groups: [{ id: "yours", title: "Yours", skills: [{ name: "tests", description: "Run the tests.", origin: "~/skills", open: { user: "skills/tests/SKILL.md" } }] }], can_arena: false }];
    case "settings_schema": return [{ type: "settings_schema", key: m.key ?? null, entries: [{ key: "agent.mode", kind: "enum", enum: ["ask", "plan"], min: null, max: null, default: "ask", description: "How tools ask.", section: "Agent", scope: "user", env: null, value: "ask", source: "default", written: {}, in: [], locked: null }], problems: [], unknown: {}, files: {} }];
    case "provider_add": return [{ type: "provider_added", name: m.name, ok: false, error: "The key was refused." }];
    // What the test says is said as it is (a question that waits, a review as it goes).
    case "fake_say": return m.lines;
    case "review_get": return [{ type: "review", run: 0, status: "idle", base: null, focus: null, model: null, default_base: "main", branch: "work", verdict: null, summary: null, open: 0, total: 0, findings: [], error: null, steps: [] }];
    case "fake_turn": return [{ type: m.on ? "turn_start" : "turn_end" }];
    case "mode": permMode = m.mode; return [{ type: "status", mode: permMode, running: false, ...projectField() }];
    case "projects": return [projectsReply()];
    case "project_set": chosen = m.id === "none" ? null : { id: m.id, name: m.id === "p1" ? "Payments" : "Handbook" };
      return [{ type: "notice", of: "project_set", text: "ok", error: false }, { ...projectsReply(), held: process.env.FAKE_PROJECT !== "none" && !chosen }];
    case "project_new": chosen = { id: "p7", name: m.name }; return [{ type: "notice", of: "project_new", text: "made", error: false }, { ...projectsReply(), held: false }];
    case "send": case "again":
      if (["held", "silent"].includes(process.env.FAKE_PROJECT) && !chosen) {
        return [{ type: "refused", of: "send", reason: "Pick a Farzan project for this session first" }, { type: "project_needed", text: "Pick a Farzan project for this session first" }];
      }
      return null;
    default: return null;
  }
}
const projectsReply = () => ({ type: "projects", scope: "all", query: "", items: [
  { id: "p1", name: "Payments", description: "The API", global: false, archived: false, role: "owner", mine: true },
  { id: "p2", name: "Handbook", description: "", global: true, archived: false, role: "member", mine: false },
  { id: "p3", name: "Old", description: "", global: false, archived: true, role: "owner", mine: true },
], current: chosen, suggested: "p2", problem: null, can_create: true, can_global: false });
let buf = "";
let got = false;
let can = [];
process.stdin.setEncoding("utf8");
process.stdin.on("data", (d) => {
  buf += d;
  let i;
  while ((i = buf.indexOf("\n")) >= 0) {
    const line = buf.slice(0, i);
    buf = buf.slice(i + 1);
    const m = JSON.parse(line);
    if (!got) {
      got = true;
      if (mode === "mute") continue;
      can = m.can || [];
      out({ type: "remote_hello", protocol: Number(process.env.FAKE_PROTOCOL || 2), version: process.env.FAKE_VERSION || "9.9.9", home: "/home/x", seen: m });
      if (mode === "refuse" || m.version !== "9.9.9") {
        out({ type: "remote_refused", error: `version ${m.version} does not match` });
        process.exit(0);
      }
      if (mode === "refuse-late") {
        setTimeout(() => { out({ type: "remote_refused", error: "refused late" }); process.exit(0); }, 150);
      }
      if ((mode === "crash" && starts === 1) || mode === "crash-always") setTimeout(() => { hold(process.env.FAKE_END_MS); process.exit(3); }, 30);
      if (mode !== "silent") setInterval(() => (process.env.FAKE_ALIVE_PREFIX ? face : out)({ type: "alive" }), aliveMs);
      continue;
    }
    if (m.type === "quit" && mode !== "deaf") process.exit(0);
    if (m.type === "hello" && process.env.FAKE_VIEWS && process.env.FAKE_REQ_LOG) fs.appendFileSync(process.env.FAKE_REQ_LOG, line + "\n");
    if (m.type === "hello") { face({ type: "state", n: 1, ...(process.env.FAKE_VIEWS ? stateFields() : {}) }); continue; }
    if (process.env.FAKE_VIEWS) {
      if (process.env.FAKE_REQ_LOG) fs.appendFileSync(process.env.FAKE_REQ_LOG, line + "\n");
      if (m.type === "projects" && process.env.FAKE_SLOW) { setTimeout(() => face(projectsReply()), Number(process.env.FAKE_SLOW)); continue; }
      const said = views(m);
      if (said) { said.forEach(face); continue; }
    }
    if (m.type === "editor_mcp" || m.type === "editor_mcp_resolve") {
      if (process.env.FAKE_MCP_LOG) fs.appendFileSync(process.env.FAKE_MCP_LOG, JSON.stringify({ type: m.type, id: m.id, can }) + "\n");
      if (client !== "vscode" || !can.includes("mcp")) { face({ type: "notice", text: `Only an editor client can send ${m.type}` }); continue; }
      if (m.type === "editor_mcp") {
        if (process.env.FAKE_MCP === "off") face({ type: "editor_mcp", items: [], reason: "Not signed in" });
        else if (process.env.FAKE_MCP === "nope") face({ type: "editor_mcp", items: [{ id: "nope", label: "Nope", url: "https://nope.test/mcp", scope: null }], reason: null });
        else face({ type: "editor_mcp", items: [
          { id: "arena", label: "Arena tools", url: "https://arena.test/mcp", scope: null },
          { id: "coreIntel", label: "Core Intel tools", url: "https://core.test/mcp", scope: "scope-1" },
        ], reason: null });
      } else if (m.id === "nope") face({ type: "error", of: "editor_mcp_resolve", id: m.id, text: "No Arena key" });
      else if (m.id !== "mute") face({ type: "editor_mcp_resolve", id: m.id, headers: { Authorization: "Bearer sk-fakekey0000test", ...(m.id === "coreIntel" ? { "Core-Intel-Scope": "scope-1" } : {}) } });
      continue;
    }
    if (/^(editor|diff)_/.test(m.type)) {
      if (client !== "vscode") { face({ type: "notice", text: `Only an editor client can send ${m.type}` }); continue; }
      if (process.env.FAKE_LOG) fs.appendFileSync(process.env.FAKE_LOG, line + "\n");
      if (m.type === "diff_get") {
        if (m.path === "gone.txt") face({ type: "diff_content", call: m.call, path: m.path, error: "gone" });
        else if (m.path === "big.txt") face({ type: "diff_content", call: m.call, path: m.path, error: "big" });
        else face({ type: "diff_content", call: m.call, path: m.path, before: "before of " + m.path, after: "after of " + m.path, created: false, key: m.call });
      } else if (m.type === "diff_revert") face({ type: "diff_reverted", call: m.call, path: m.path, ok: true, reason: "" });
      continue;
    }
    face({ type: "echo", line });
    process.stderr.write('leak "key":"sk-supersecret1234"\n');
    if (process.env.FAKE_LOUD_STDERR) { process.stderr.write("part-one "); setTimeout(() => process.stderr.write("part-two sk-abcdefghijkl\n"), 30); }
  }
});
process.stdin.on("end", () => { if (mode !== "deaf") process.exit(0); });
if (mode === "deaf") setInterval(() => out({ type: "alive" }), aliveMs);

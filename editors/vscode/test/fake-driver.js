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
// FAKE_COUNT names a file that counts starts. FAKE_LOUD_STDERR=1 writes a long line to stderr in two parts.
"use strict";
const fs = require("node:fs");
const mode = process.env.FAKE_MODE || "normal";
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
      if ((mode === "crash" && starts === 1) || mode === "crash-always") setTimeout(() => process.exit(3), 30);
      if (mode !== "silent") setInterval(() => (process.env.FAKE_ALIVE_PREFIX ? face : out)({ type: "alive" }), aliveMs);
      continue;
    }
    if (m.type === "quit" && mode !== "deaf") process.exit(0);
    if (m.type === "hello") { face({ type: "state", n: 1 }); continue; }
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

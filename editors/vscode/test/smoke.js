// Runs a real code-arena program through the extension's host core (out/host.js) and checks the editor protocol.
//   node test/smoke.js <path to the code-arena program>     (run `tsc -p .` first so out/ exists; on Windows the .exe)
//   node test/smoke.js --inside <an unpacked package's extension folder>     (the program inside, found as the extension finds it)
// Runs on Linux, macOS and Windows (the program's stdio guard on Windows is proven only by this test in CI there).
// Uses a throwaway HOME (USERPROFILE, APPDATA, LOCALAPPDATA and CODE_ARENA_HOME too) and folder; needs no network and no sign-in. Exit 0: all passed; 1: a check failed; 2: error.
"use strict";
const path = require("node:path");
const fs = require("node:fs");
const os = require("node:os");
const { spawn } = require("node:child_process");
const { HostCore } = require("../out/host.js");
const { nodeFindProgram, nodeSpawn, nodeVersion } = require("../out/node-host.js");

const inside = process.argv[2] === "--inside" && process.argv[3] ? path.resolve(process.argv[3], "bin") : "";
const found = inside ? nodeFindProgram("", process.platform, process.env, inside) : null;
if (inside && found?.how !== "inside") {
  console.log(`SMOKE FAILED: there is no program in ${inside}`);
  process.exit(1);
}
let bin = found?.path ?? (process.argv[2] ? path.resolve(process.argv[2]) : "");
if (bin && !fs.existsSync(bin) && process.platform === "win32" && fs.existsSync(bin + ".exe")) bin += ".exe";
if (!bin || !fs.existsSync(bin)) {
  console.log("smoke: usage: node test/smoke.js <path to the code-arena program>");
  console.log("SMOKE FAILED: no program given");
  process.exit(2);
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const until = async (f, ms = 15000) => {
  const t = Date.now();
  while (!f()) { if (Date.now() - t > ms) throw new Error("timeout"); await sleep(20); }
};
const results = [];
const ok = (name, cond, detail = "") => {
  results.push([name, !!cond]);
  console.log((cond ? "PASS " : "FAIL ") + name + (detail && !cond ? " :: " + detail : ""));
};
const parse = (l) => { try { return JSON.parse(l); } catch { return null; } };

const ws = fs.mkdtempSync(path.join(os.tmpdir(), "smoke-ws-"));
const home = fs.mkdtempSync(path.join(os.tmpdir(), "smoke-home-"));
// Best effort: on Windows a file the program still holds cannot be removed, and that is not a failure of the test.
process.on("exit", () => { for (const d of [ws, home]) { try { fs.rmSync(d, { recursive: true, force: true }); } catch { /* left behind */ } } });
const sub = (n) => path.join(home, n);
Object.assign(process.env, {
  HOME: home, USERPROFILE: home, APPDATA: sub("appdata"), LOCALAPPDATA: sub("localappdata"), CODE_ARENA_HOME: sub("ca"),
  XDG_CONFIG_HOME: sub("c"), XDG_DATA_HOME: sub("d"), XDG_STATE_HOME: sub("s"), XDG_CACHE_HOME: sub("k"),
});
for (const k of ["ARENA_URL", "ARENA_API_KEY", "ARENA_CORE_INTEL_URL"]) delete process.env[k];
fs.writeFileSync(path.join(ws, "a.txt"), "one\ntwo\n");

/** Starts a host over the real program; `version` is what the host says in its hello. */
function open(version) {
  const rec = { lines: [], statuses: [], spawns: 0, alive: 0 };
  rec.host = new HostCore({
    cli: bin, cwd: ws, quitMs: 3000,
    spawn: (c, a, d) => {
      rec.spawns++;
      const ch = nodeSpawn(c, a, d);
      const on = ch.onStdout.bind(ch);
      ch.onStdout = (f) => on((s) => { rec.alive += (s.match(/"type":"alive"/g) || []).length; f(s); });
      return ch;
    },
    getVersion: version ? async () => version : nodeVersion,
    onLine: (l) => rec.lines.push(l), onStatus: (s) => rec.statuses.push(s), log: () => {}, logDriverOutput: () => false,
  });
  return rec;
}

/** A bare driver process, to speak the protocol by hand. */
async function raw(args, hello, msgs) {
  const p = spawn(bin, args, { cwd: ws, stdio: ["pipe", "pipe", "pipe"], env: process.env, windowsHide: true });
  p.stdin.on("error", () => {}); // a write after the program ended (EPIPE) must not end the test
  const out = [];
  let buf = "";
  p.stdout.on("data", (d) => { buf += d; let i; while ((i = buf.indexOf("\n")) >= 0) { out.push(buf.slice(0, i)); buf = buf.slice(i + 1); } });
  p.stderr.on("data", () => {});
  await until(() => out.some((l) => parse(l)?.type === "remote_hello"));
  const dh = parse(out.find((l) => parse(l)?.type === "remote_hello"));
  p.stdin.write(JSON.stringify({ type: "remote_hello", protocol: dh.protocol, version: dh.version, ...hello }) + "\n");
  await sleep(500);
  p.stdin.write(JSON.stringify({ type: "hello" }) + "\n");
  await sleep(1500);
  const n = out.length;
  for (const m of msgs) p.stdin.write(JSON.stringify(m) + "\n");
  await sleep(1500);
  const got = out.slice(n).map(parse).filter((m) => m && m.type !== "alive");
  p.stdin.write(JSON.stringify({ type: "quit" }) + "\n");
  // The program ends on quit; if it does not, it is killed by its handle (no POSIX signal is needed).
  await new Promise((r) => { p.on("close", r); setTimeout(() => { p.kill(); r(); }, 5000).unref(); });
  return got;
}

(async () => {
  const a = open();
  a.host.start();
  await until(() => a.statuses.some((s) => s.state === "ready"));
  ok("hello exchange: ready", true);
  a.host.fromPage(JSON.stringify({ type: "hello" }));
  await until(() => a.lines.some((l) => parse(l)?.type === "state"), 20000);
  ok("page hello -> state", true);

  // What the program says by itself after the state (its tasks among it) comes later on a slow machine: only once it has
  // been quiet for a second is what follows an answer to what is sent next.
  const said = () => a.lines.filter((l) => parse(l)?.type !== "alive").length;
  for (let last = -1, tries = 0; last !== said() && tries < 20; tries++) { last = said(); await sleep(1000); }
  const n0 = a.lines.length;
  a.host.fromPage(JSON.stringify({ type: "editor_state", file: "a.txt", language: "plaintext", selection: { start: { line: 1, col: 1 }, end: { line: 2, col: 4 } }, text: "one\ntwo", dirty: [], open: ["a.txt"] }));
  a.host.fromPage(JSON.stringify({ type: "editor_diagnostics", file: "a.txt", items: [{ line: 1, col: 1, severity: "error", message: "boom", source: "t" }] }));
  await sleep(1500);
  const extra = a.lines.slice(n0).map(parse).filter((m) => m && m.type !== "alive");
  ok("editor_state and editor_diagnostics accepted without a reply", extra.length === 0, JSON.stringify(extra.map((m) => m.type)));
  ok("still ready after them", a.host.status.state === "ready");

  a.host.fromPage(JSON.stringify({ type: "diff_get", call: "nope-1", path: "a.txt" }));
  try {
    await until(() => a.lines.some((l) => parse(l)?.type === "diff_content"), 8000);
    const m = parse(a.lines.find((l) => parse(l)?.type === "diff_content"));
    ok("diff_get for an unknown call -> diff_content error gone", m.error === "gone" && m.call === "nope-1", JSON.stringify(m));
  } catch (e) {
    ok("diff_get for an unknown call -> diff_content error gone", false, e.message);
  }

  // The driver says alive every 5 seconds; the host must keep those from the page.
  await sleep(6000);
  ok("the driver sent alive and the host swallowed it", a.alive >= 1 && !a.lines.some((l) => parse(l)?.type === "alive"), "alive seen " + a.alive);
  await a.host.quit();
  ok("quit ends the program (one start, no restart)", a.spawns === 1);

  // Non-editor client: the same messages are answered with a notice.
  const es = { type: "editor_state", file: "a.txt", language: "plaintext", selection: null, text: null, dirty: [], open: [] };
  const got = await raw(["ide", "--stdio"], {}, [es]);
  const notice = got.find((m) => m.type === "notice");
  ok("a client that is not an editor gets a notice for editor_state", notice && /editor client/i.test(JSON.stringify(notice)), JSON.stringify(got).slice(0, 300));

  // A refusal (the host claims another version) is shown and the program is not started again by itself.
  const r = open("0.0.0-smoke");
  r.host.start();
  try {
    await until(() => r.statuses.some((s) => s.state === "refused"), 10000);
    await sleep(2500);
    const s = r.statuses.find((x) => x.state === "refused");
    ok("a refusal is shown in words", s && s.text && s.text.length > 5, JSON.stringify(s));
    ok("after a refusal nothing restarts by itself", r.spawns === 1 && r.host.status.state === "refused", `spawns ${r.spawns}, state ${r.host.status.state}`);
  } catch (e) {
    ok("a refusal is shown in words", false, e.message);
  }
  await r.host.quit();

  const bad = results.filter((x) => !x[1]);
  if (bad.length) { console.log("SMOKE FAILED: " + bad.map((x) => x[0]).join("; ")); process.exit(1); }
  console.log("SMOKE PASSED: " + results.length + " checks");
  process.exit(0);
})().catch((e) => { console.log("SMOKE ERROR: " + (e && e.stack ? e.stack : e)); process.exit(2); });

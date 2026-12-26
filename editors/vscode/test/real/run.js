// The packaged extension in the VS Code that is installed on this machine, with the real program and a stand-in model.
//   node test/real/run.js --vsix FILE [--cli FILE] [--old FILE] [--pictures DIR] [--keep]
// (from the repository's root: make vscode-real builds the package first.) Exit 0: all passed, or SKIPPED where it cannot
// run; 1: a check failed; 2: it could not be run.
//
// The package is one with the program inside, and that is the program that must run: none is set, and none is on the PATH
// or in the home of the run. --cli is for the universal package: the program to use with it. --old is a package of the
// extension under its first name (a release's, up to 2.12); without it this one's own copy under that name stands in.
//
// Nothing of the person's is touched, and no window is on their screen:
// - The editor draws on no display (Ozone's headless platform), and its environment holds none to draw on: it is made of
//   the few variables below, none of them the person's. That needs Linux; elsewhere the test is skipped.
// - Its home, data, extensions and shared data are all in one new folder, checked before anything is started, since a
//   folder left out would be the person's own (~/.vscode/argv.json and ~/.vscode-shared follow HOME, not the flags).
// - Updates, telemetry and the editor's own AI features are off, and the model is a server of this script on 127.0.0.1.
// - Only the process started here is stopped, by its own process group.
"use strict";
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const http = require("node:http");
const net = require("node:net");
const { spawn, spawnSync } = require("node:child_process");

const args = process.argv.slice(2);
const flag = (n) => { const i = args.indexOf(n); return i < 0 ? null : args[i + 1]; };
const skip = (why) => { console.log(`REAL EDITOR TEST SKIPPED: ${why}`); process.exit(0); };
const fail = (why) => { console.log(`REAL EDITOR TEST ERROR: ${why}`); process.exit(2); };

if (process.platform !== "linux") skip("it runs on Linux alone, where the editor can be started without a window");
/** The editor's own binary: the `code` command is a script that starts it. */
const editor = [process.env.VSCODE_BINARY, "/usr/share/code/code", "/opt/visual-studio-code/code"].find((p) => p && fs.existsSync(p));
if (!editor) skip("no VS Code is installed here (VSCODE_BINARY names another place)");
const cliJs = path.join(path.dirname(editor), "resources/app/out/cli.js");
if (!fs.existsSync(cliJs)) skip(`${editor} is not laid out as VS Code is`);
const need = (n) => { const v = flag(n); if (!v || !fs.existsSync(v)) fail(`${n} FILE is needed${v ? ` (${v} is not there)` : ""}`); return path.resolve(v); };
const vsix = need("--vsix");
const cli = flag("--cli") ? need("--cli") : null;
const pictures = flag("--pictures") ? path.resolve(flag("--pictures")) : null;

// A short path: a socket in it may not be longer than some 100 characters.
const T = fs.realpathSync(fs.mkdtempSync("/tmp/cavs-"));
const at = (...p) => path.join(T, ...p);
const dirs = { home: at("home"), config: at("cfg"), data: at("dat"), state: at("st"), cache: at("ca"), run: at("run"), tmp: at("tmp"), user: at("u"), exts: at("x پ"), shared: at("sh"), suite: at("suite"), arena: at("arena"), pics: at("pics") };
for (const d of Object.values(dirs)) fs.mkdirSync(d, { recursive: true, mode: 0o700 });

/** The system's commands but for any code-arena: a folder of links, first come first served as on a PATH. */
const commands = at("bin");
fs.mkdirSync(commands);
for (const d of ["/usr/local/bin", "/usr/bin", "/bin"]) {
  for (const f of fs.readdirSync(d)) if (!f.startsWith("code-arena")) try { fs.symlinkSync(path.join(d, f), path.join(commands, f)); } catch { /* one of that name is there */ }
}

const env = {
  PATH: commands, LANG: "C.UTF-8", TZ: "UTC", NO_PROXY: "127.0.0.1,localhost",
  HOME: dirs.home, XDG_CONFIG_HOME: dirs.config, XDG_DATA_HOME: dirs.data, XDG_STATE_HOME: dirs.state, XDG_CACHE_HOME: dirs.cache, XDG_RUNTIME_DIR: dirs.run, TMPDIR: dirs.tmp,
  CODE_ARENA_HOME: dirs.arena,
};
const places = [`--user-data-dir=${dirs.user}`, `--extensions-dir=${dirs.exts}`, `--shared-data-dir=${dirs.shared}`, `--agent-plugins-dir=${at("ap")}`, `--agents-user-data-dir=${at("ad")}`, `--agents-extensions-dir=${at("ae")}`];
for (const p of [...Object.entries(env).filter(([k]) => /HOME|XDG|TMPDIR/.test(k)).map(([, v]) => v), ...places.map((p) => p.split("=")[1])]) {
  const real = fs.existsSync(p) ? fs.realpathSync(p) : p;
  if (real !== path.normalize(real) || !real.startsWith(T + path.sep)) fail(`${p} is not in the test's own folder`);
}

/** When the person's own folders of the editor were last changed, by name and time alone: nothing in them is opened. */
const own = ["", "argv.json", "extensions"].map((n) => path.join(os.homedir(), ".vscode", n)).concat([path.join(os.homedir(), ".vscode-shared")]);
const times = () => own.map((p) => { try { return `${p} ${fs.statSync(p).mtimeMs}`; } catch { return `${p} -`; } });

// ---- the model ----

const requests = [];
const textOf = (m) => (typeof m?.content === "string" ? m.content : Array.isArray(m?.content) ? m.content.map((p) => p.text ?? "").join(" ") : "");
const FINDINGS = { verdict: "changes", summary: "One fault.", findings: [{ path: "src/sum.js", line: 2, severity: "error", title: "The sum subtracts", why: "a - b is no sum.", fix: "Use a + b." }] };
/** What it says by the last message: words, or one call. */
function answer(body) {
  const messages = body.messages ?? [];
  const last = messages[messages.length - 1] ?? {};
  const system = textOf(messages[0]);
  // An edit in place: the lines it was given, with one word another.
  if (body.tools?.some((t) => t.function?.name === "replace_selection")) return { call: ["replace_selection", { text: /<selection>\n([\s\S]*)<\/selection>/.exec(textOf(last))[1].replace("two", "deux") }] };
  if (/# You (review code changes|check a code review)/.test(system)) return { text: "```json\n" + JSON.stringify(FINDINGS) + "\n```" };
  if (last.role === "tool") return { text: "Done." };
  const said = textOf(last);
  if (/^(Fix|Check this finding|Find what is wrong)/.test(said)) return { call: ["edit_file", { path: "src/sum.js", old_string: "a - b", new_string: "a + b" }] };
  if (/^Change the note/.test(said)) return { call: ["edit_file", { path: "note.txt", old_string: "one", new_string: "uno" }] };
  if (/^Take your time/.test(said)) return { text: "It took its time.", waits: at("go") };
  return { text: "## The answer\n\nIt is **forty-two**, as `src/sum.js` says." };
}
const model = http.createServer((q, r) => {
  let raw = "";
  q.on("data", (d) => { raw += d; });
  q.on("end", async () => {
    if (q.method === "GET") { r.setHeader("content-type", "application/json"); r.end(JSON.stringify({ data: [{ id: "stand-in" }] })); return; }
    let body = {};
    try { body = JSON.parse(raw); } catch { /* answered as nothing */ }
    requests.push(body);
    fs.appendFileSync(at("requests.jsonl"), JSON.stringify(body.messages ?? []) + "\n");
    const a = answer(body);
    r.setHeader("content-type", "text/event-stream");
    // An answer that is under way until the suite says so.
    if (a.waits) { r.flushHeaders(); while (!fs.existsSync(a.waits) && !r.destroyed) await new Promise((ok) => setTimeout(ok, 50)); }
    const ev = (delta, finish = null) => r.write(`data: ${JSON.stringify({ choices: [{ delta, finish_reason: finish }] })}\n\n`);
    if (a.call) {
      ev({ content: "I will change it." });
      ev({ tool_calls: [{ index: 0, id: `call-${requests.length}`, function: { name: a.call[0], arguments: JSON.stringify(a.call[1]) } }] }, "tool_calls");
    } else {
      for (const w of a.text.split(/(?<= )/)) ev({ content: w });
      ev({}, "stop");
    }
    r.end("data: [DONE]\n\n");
  });
});

const freePort = () => new Promise((ok, no) => { const s = net.createServer(); s.on("error", no); s.listen(0, "127.0.0.1", () => { const { port } = s.address(); s.close(() => ok(port)); }); });

// ---- the folder: a repository, of which a folder is opened ----

const repo = at("work", "repo");
const pkg = path.join(repo, "pkg");
fs.mkdirSync(path.join(pkg, "src"), { recursive: true });
fs.writeFileSync(path.join(pkg, "note.txt"), "one\ntwo\n");
// The project's own settings name a program: a project must not choose the one that runs.
fs.mkdirSync(path.join(pkg, ".vscode"));
fs.writeFileSync(path.join(pkg, ".vscode/settings.json"), JSON.stringify({ "codeArena.cliPath": at("the-projects-own-program") }));
fs.writeFileSync(path.join(pkg, "src/sum.js"), "export function sum(a, b) {\n  return a + b;\n}\n");
const git = (...a) => { const r = spawnSync("git", ["-c", "user.name=Test", "-c", "user.email=test@example.invalid", ...a], { cwd: repo, env, encoding: "utf8" }); if (r.status !== 0) fail(`git ${a[0]}: ${r.stderr}`); };
if (spawnSync("git", ["--version"], { env }).status !== 0) skip("git is not installed");
git("init", "-q", "-b", "main");
git("add", "-A");
git("commit", "-qm", "start");
fs.writeFileSync(path.join(pkg, "src/sum.js"), "export function sum(a, b) {\n  return a - b;\n}\n");

const write = (p, v) => { fs.mkdirSync(path.dirname(p), { recursive: true }); fs.writeFileSync(p, JSON.stringify(v)); };
write(path.join(dirs.arena, "config/settings.json"), { "mcp.arenaTools": false, "mcp.coreIntelTools": false, "arena.syncChats": false, "tools.sandbox": "off" });
write(path.join(dirs.arena, "config/credentials.json"), {});
write(path.join(dirs.arena, "data/trust.json"), { folders: { [repo]: true, [pkg]: true } });

const settings = (more = {}) => write(path.join(dirs.user, "User/settings.json"), {
  "telemetry.telemetryLevel": "off", "update.mode": "none", "extensions.autoCheckUpdates": false, "extensions.autoUpdate": false, "extensions.ignoreRecommendations": true,
  "security.workspace.trust.enabled": false, "workbench.startupEditor": "none", "workbench.enableExperiments": false, "workbench.tips.enabled": false, "chat.disableAIFeatures": true,
  "git.autofetch": false, "git.openRepositoryInParentFolders": "always", "npm.fetchOnlinePackageInfo": false, "json.schemaDownload.enable": false, "typescript.disableAutomaticTypeAcquisition": true,
  "window.dialogStyle": "custom", "window.restoreWindows": "none", "window.newWindowDimensions": "maximized", "workbench.secondarySideBar.defaultVisibility": "hidden", ...(cli ? { "codeArena.cliPath": cli } : {}), ...more,
});

// ---- the editor ----

let running = null;
const stop = () => {
  if (!running) return;
  try { process.kill(-running.pid, "SIGKILL"); } catch { /* gone */ }
  running = null;
};
process.on("exit", () => {
  stop();
  if (args.includes("--keep")) console.log(`kept: ${T}`);
  else try { fs.rmSync(T, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }); } catch { /* a process that ends still writes: left in /tmp */ }
});
for (const s of ["SIGINT", "SIGTERM"]) process.on(s, () => process.exit(2));

const checks = [];
const check = (group, name, ok, detail = "") => { checks.push({ name, ok }); console.log(`${ok ? "PASS" : "FAIL"} [${group}] ${name}${ok ? "" : ` :: ${detail}`}`); };
/** The processes that run a program out of the test's extensions folder. */
const inside = () => fs.readdirSync("/proc").filter((p) => { try { return /^\d+$/.test(p) && fs.readlinkSync(`/proc/${p}/exe`).startsWith(dirs.exts + path.sep); } catch { return false; } });
const waited = async (f, ms = 30_000) => { for (const end = Date.now() + ms; !f(); await new Promise((r) => setTimeout(r, 100))) if (Date.now() > end) return false; return true; };
async function launch(name, open, more, limit = 180_000) {
  settings(more);
  const result = at(`result-${name}.json`);
  const port = await freePort();
  const log = fs.openSync(at(`${name}.log`), "w");
  const p = spawn(editor, [
    "--ozone-platform=headless", "--disable-gpu", ...places, `--extensionDevelopmentPath=${dirs.suite}`, `--remote-debugging-port=${port}`, "--ozone-override-screen-size=1280,860",
    "--disable-updates", "--disable-telemetry", "--disable-crash-reporter", "--disable-experiments", "--skip-welcome", "--skip-release-notes", "--use-inmemory-secretstorage", "--password-store=basic", ...open,
  ], { cwd: T, detached: true, stdio: ["ignore", log, log], env: { ...env, ARENA_URL: "https://arena.invalid", ARENA_API_KEY: "sk-test-only", ARENA_GATEWAY_URL: `http://127.0.0.1:${model.address().port}`, ARENA_MODEL: "stand-in", ARENA_PROJECT: "p-test", REAL_CASE: name, REAL_RESULT: result, REAL_CDP: String(port), REAL_REQUESTS: at("requests.jsonl"), REAL_PICTURES: dirs.pics, REAL_INSIDE: cli ? "" : dirs.exts, REAL_LOG: at(`${name}.log`) } });
  running = p;
  const ended = new Promise((r) => p.on("close", r));
  const until = Date.now() + limit;
  while (!fs.existsSync(result) && Date.now() < until && p.exitCode === null) await new Promise((r) => setTimeout(r, 100));
  const got = fs.existsSync(result) ? JSON.parse(fs.readFileSync(result, "utf8")) : [{ name: "the suite ran to its end", ok: false, detail: p.exitCode === null ? "time is up" : `the editor ended (${p.exitCode})` }];
  for (const c of got) { checks.push(c); console.log(`${c.ok ? "PASS" : "FAIL"} [${name}] ${c.name}${c.ok ? "" : ` :: ${c.detail}`}`); }
  if (!got.every((c) => c.ok)) console.log(fs.readFileSync(at(`${name}.log`), "utf8").split("\n").filter((l) => /error|code.arena/i.test(l)).slice(-15).join("\n"));
  // The suite closes the editor as a person does: what the extension started must end with it.
  let gone = false;
  void ended.then(() => { gone = true; });
  if (fs.existsSync(result)) check(name, "the editor closes, and no program of the extension's folder runs on", (await waited(() => gone)) && (await waited(() => inside().length === 0)), `closed: ${gone}; running: ${inside().join(" ")}`);
  stop();
  await ended;
  fs.closeSync(log);
}

(async () => {
  const before = times();
  await new Promise((r) => model.listen(0, "127.0.0.1", r));
  const node = (...a) => spawnSync(editor, [cliJs, ...places, ...a], { cwd: T, env: { ...env, ELECTRON_RUN_AS_NODE: "1" }, encoding: "utf8", timeout: 60_000 });
  settings();
  const ID = "binchitects.binchitects-code-arena";
  const version = JSON.parse(fs.readFileSync(path.join(__dirname, "../../package.json"), "utf8")).version;
  const listed = () => node("--list-extensions", "--show-versions").stdout.split("\n");
  const put = node("--install-extension", vsix);
  const list = listed();
  check("install", `the package is installed, and listed as ${ID}@${version}`, list.includes(`${ID}@${version}`), `${put.stdout}${put.stderr}${list}`);
  const own = fs.readdirSync(dirs.exts).find((n) => n.startsWith(`${ID}-`)) ?? "none";
  const program = path.join(dirs.exts, own, "bin", "code-arena");
  if (!cli) {
    const mode = fs.existsSync(program) ? fs.statSync(program).mode & 0o777 : 0;
    check("install", "the program inside is executable as VS Code unpacked it", mode === 0o755, `${program}: ${mode.toString(8)}`);
    const on = spawnSync("sh", ["-c", "command -v code-arena"], { env, encoding: "utf8" });
    check("install", "no code-arena is on the run's PATH", on.status !== 0, on.stdout);
    // An unpacker that drops the mode: the first start puts it right.
    fs.chmodSync(program, 0o644);
  }

  fs.copyFileSync(path.join(__dirname, "suite.js"), path.join(dirs.suite, "suite.js"));
  write(path.join(dirs.suite, "package.json"), { name: "real-suite", publisher: "test", version: "0.0.1", engines: { vscode: "^1.96.0" }, main: "./suite.js", activationEvents: ["onStartupFinished"] });
  await launch("folder", [pkg]);
  if (!cli) {
    const bin = fs.readdirSync(path.dirname(program)).sort().join(" ");
    check("folder", "the program wrote nothing into the extension's folder", bin === "code-arena installed-by", bin);
    const files = (d) => fs.readdirSync(d, { withFileTypes: true, recursive: true }).filter((e) => e.isFile()).map((e) => path.join(e.parentPath, e.name));
    const pointing = [dirs.home, dirs.config, dirs.data, dirs.state, dirs.arena].flatMap(files).filter((f) => fs.readFileSync(f).includes(program));
    check("folder", "and nothing that stays points into it (a menu's entry, a start at login, a timer)", pointing.length === 0, pointing.join(" "));
  }
  await launch("nofolder", ["--new-window"]);
  await launch("noprogram", [pkg], { "codeArena.cliPath": at("nothing-here") });

  // The extension under its first name beside this one. As it comes about: the old one was there first.
  const sh = (script) => { const r = spawnSync("sh", ["-ec", script], { cwd: T, env, encoding: "utf8" }); if (r.status !== 0) fail(`a stand-in package: ${r.stderr}`); };
  let old = flag("--old") ? need("--old") : null;
  if (!old) {
    old = at("old.vsix");
    const d = at("old");
    sh(`unzip -q '${vsix}' -d old`);
    for (const f of ["extension.vsixmanifest", "extension/package.json"]) fs.writeFileSync(path.join(d, f), fs.readFileSync(path.join(d, f), "utf8").replace("binchitects-code-arena", "code-arena"));
    sh(`cd old && zip -q -r '${old}' .`);
  }
  node("--uninstall-extension", ID);
  node("--install-extension", old);
  node("--install-extension", vsix);
  const both = listed();
  check("two", "the old extension is installed beside the new", both.some((l) => l.startsWith("binchitects.code-arena@")) && both.includes(`${ID}@${version}`), String(both));
  await launch("two", [pkg], cli || flag("--old") ? { "codeArena.cliPath": cli ?? program } : {});
  const left = listed();
  check("two", "in the end the new one alone is installed", !left.some((l) => l.startsWith("binchitects.code-arena@")) && left.includes(`${ID}@${version}`), String(left));

  // A package of another system, which VS Code installs from its file all the same: Windows' here, with no Code Arena
  // on the machine. The view says what it is, and nothing of it is started.
  if (!cli) {
    const d = at("foreign");
    sh(`unzip -q '${vsix}' -d foreign`);
    fs.rmSync(path.join(d, "extension/bin/code-arena"));
    fs.writeFileSync(path.join(d, "extension/bin/code-arena.exe"), "MZ");
    const manifest = path.join(d, "extension.vsixmanifest");
    fs.writeFileSync(manifest, fs.readFileSync(manifest, "utf8").replace(/TargetPlatform="[^"]*"/, 'TargetPlatform="win32-x64"'));
    sh(`cd foreign && zip -q -r '${at("foreign.vsix")}' .`);
    node("--uninstall-extension", ID);
    const put = node("--install-extension", at("foreign.vsix"));
    check("foreign", "VS Code installs a package made for Windows on this system", listed().includes(`${ID}@${version}`), `${put.stdout}${put.stderr}`);
    await launch("foreign", [pkg]);
  }

  const after = times();
  // The person's own editor, when it is open, writes there by itself: a change is told, and is no failure by itself.
  if (after.join() !== before.join()) console.log("NOTE: the person's own ~/.vscode changed meanwhile (their editor may be open). This test's paths are all in its folder.");
  if (pictures) { fs.mkdirSync(pictures, { recursive: true }); for (const f of fs.readdirSync(dirs.pics)) fs.copyFileSync(path.join(dirs.pics, f), path.join(pictures, f)); console.log(`pictures: ${pictures}`); }
  const bad = checks.filter((c) => !c.ok);
  console.log(bad.length ? `REAL EDITOR TEST FAILED: ${bad.map((c) => c.name).join("; ")}` : `REAL EDITOR TEST PASSED: ${checks.length} checks`);
  process.exit(bad.length ? 1 : 0);
})().catch((e) => fail(e?.stack ?? String(e)));

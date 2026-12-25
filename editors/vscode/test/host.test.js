"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { HostCore, backoffMs } = require("../out/host.js");
const { nodeSpawn, nodeVersion } = require("../out/node-host.js");
const P = require("../out/protocol.js");

const FAKE = path.join(__dirname, "fake-driver.js");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const until = async (f, ms = 5000) => {
  const t = Date.now();
  while (!f()) {
    if (Date.now() - t > ms) throw new Error("timeout");
    await sleep(10);
  }
};

const hosts = [];
test.afterEach(async () => { await Promise.all(hosts.splice(0).map((h) => h.quit().catch(() => undefined))); });

function make(env = {}, extra = {}) {
  const lines = [], statuses = [], logs = [];
  const spawnArgs = [];
  const h = new HostCore({
    cli: "fake-cli",
    cwd: os.tmpdir(),
    spawn: (cli, args, cwd) => {
      spawnArgs.push({ cli, args, cwd });
      const prev = {};
      for (const k of Object.keys(env)) { prev[k] = process.env[k]; process.env[k] = env[k]; }
      try { return nodeSpawn(process.execPath, [FAKE, ...args], cwd); }
      finally { for (const k of Object.keys(env)) { if (prev[k] === undefined) delete process.env[k]; else process.env[k] = prev[k]; } }
    },
    getVersion: async () => "9.9.9",
    onLine: (l) => lines.push(l),
    onStatus: (s) => statuses.push(s),
    log: (t) => logs.push(t),
    // helloMs is far longer than silenceMs: starting node takes more than 150 ms on a loaded Windows machine, and a program
    // that is only slow to start must not be taken for a silent one (the tests of silence set their own helloMs).
    // The same holds for silenceMs where the program is to crash: its end can be told late.
    checkMs: 20, silenceMs: (env.FAKE_MODE || "").startsWith("crash") ? 5000 : 150, helloMs: 5000, quitMs: 300,
    ...extra,
  });
  hosts.push(h);
  return { h, lines, statuses, logs, spawnArgs };
}
const states = (r) => r.statuses.map((s) => s.state);

test("hello exchange, relay, alive swallowed, state replay", async () => {
  const r = make();
  r.h.start();
  await until(() => states(r).includes("ready"));
  assert.deepEqual(r.spawnArgs[0].args, ["ide", "--stdio", "--client", "vscode"]);
  assert.equal(r.spawnArgs[0].cwd, os.tmpdir());
  assert.equal(r.h.fromPage('{"type":"hello"}'), null);
  await until(() => r.lines.some((l) => l.includes('"state"')));
  assert.equal(r.h.fromPage('{"type":"ping","a":1}'), null);
  await until(() => r.lines.some((l) => l.includes('"echo"')));
  await sleep(150);
  assert.ok(!r.lines.some((l) => l.includes('"alive"')), "alive is not relayed");
  assert.ok(r.lines.includes('{"to_face":1,"type":"state","n":1}'), "state arrives (prefixed) once hello was sent");
  const echo = JSON.parse(r.lines.find((l) => l.includes('"echo"')));
  assert.equal(echo.line, '{"type":"ping","a":1}');
  const n = r.lines.length;
  r.h.replay();
  assert.equal(r.lines.length, n + 1);
  assert.equal(r.lines[r.lines.length - 1], '{"to_face":1,"type":"state","n":1}');
  assert.equal(r.statuses[r.statuses.length - 1].state, "ready");
  await r.h.quit();
});

test("the Metrics view's request passes to the program like any other line and what the program says of it comes back", async () => {
  const r = make();
  r.h.start();
  await until(() => states(r).includes("ready"));
  assert.equal(r.h.fromPage('{"type":"hello"}'), null);
  await until(() => r.lines.some((l) => l.includes('"state"')));
  const ask = '{"type":"metrics","key":"web:session","scope":"session"}';
  assert.equal(r.h.fromPage(ask), null);
  await until(() => r.lines.some((l) => l.includes('"echo"') && l.includes("metrics")));
  assert.equal(JSON.parse(r.lines.find((l) => l.includes("metrics"))).line, ask);
  await r.h.quit();
});

test("the hello carries the CLI's version, protocol 2, client vscode, can context, diff, open", async () => {
  assert.deepEqual(JSON.parse(P.helloLine("1.2.3")), { type: "remote_hello", protocol: 2, version: "1.2.3", client: "vscode", can: ["context", "diff", "open"] });
  assert.equal(P.parseVersion("code-arena 1.8.0\n"), "1.8.0");
  assert.equal(P.parseVersion("junk\ncode-arena v1.8.0-rc.1"), "1.8.0-rc.1");
  assert.equal(P.parseVersion("code-arena 2.1.0\ninstalled by apt; update it with: sudo apt update && sudo apt install --only-upgrade code-arena\n"), "2.1.0");
  assert.equal(P.parseVersion("code-arena 2.1.0\ninstalled by the install script; update it with: code-arena update"), "2.1.0");
  assert.equal(P.parseVersion("nothing here"), null);
  assert.equal(P.parseVersion(""), null);
});

test("nodeVersion asks the program --version (any system: node itself answers)", async () => {
  assert.equal(await nodeVersion(process.execPath), process.version.replace(/^v/, ""));
  await assert.rejects(nodeVersion(process.execPath + "-missing"));
});

// A script file is executed directly, which Windows does not do for a script (only a program).
test("nodeVersion reads the last word of a script's answer", { skip: process.platform === "win32" }, async () => {
  const sh = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "cav-")), "cli");
  fs.writeFileSync(sh, '#!/bin/sh\necho "code-arena 4.5.6"\n', { mode: 0o755 });
  assert.equal(await nodeVersion(sh), "4.5.6");
  await assert.rejects(nodeVersion(sh + "-missing"));
});

test("a refusal is shown as is and not retried", async () => {
  const r = make({ FAKE_MODE: "refuse" });
  r.h.start();
  await until(() => states(r).includes("refused"));
  const s = r.statuses.find((x) => x.state === "refused");
  assert.match(s.text, /does not match/);
  await sleep(1300);
  assert.equal(r.spawnArgs.length, 1);
  await r.h.quit();
});

test("a program slow to start is not taken for a silent one", async () => {
  const r = make({ FAKE_MODE: "refuse", FAKE_START_MS: "400" });
  r.h.start();
  await until(() => states(r).includes("refused"));
  await sleep(1300);
  assert.equal(r.spawnArgs.length, 1);
  assert.ok(!states(r).includes("silent") && !states(r).includes("dropped"));
  await r.h.quit();
});

test("version mismatch from the CLI is refused with the driver's words", async () => {
  const r = make({}, { getVersion: async () => "0.0.1" });
  r.h.start();
  await until(() => states(r).includes("refused"));
  assert.match(r.statuses.find((x) => x.state === "refused").text, /0\.0\.1/);
  await r.h.quit();
});

test("a program that says hello and then goes silent is killed and started once more, then the state is silent", async () => {
  const r = make({ FAKE_MODE: "silent" }, { backoff: () => 10 });
  r.h.start();
  await until(() => states(r).includes("silent"), 4000);
  assert.deepEqual(states(r).filter((s) => s === "ready" || s === "dropped" || s === "silent"), ["ready", "dropped", "ready", "silent"]);
  assert.equal(r.spawnArgs.length, 2, "one restart only");
  assert.match(r.statuses[r.statuses.length - 1].text, /does not answer/);
  await sleep(300);
  assert.equal(r.spawnArgs.length, 2, "nothing starts by itself afterwards");
  r.h.restart(); // the user's Restart
  await until(() => r.spawnArgs.length === 3);
  await r.h.quit();
});

test("a program that never says hello is silent after helloMs (15 s by default), not after the alive limit", async () => {
  const r = make({ FAKE_MODE: "mute" }, { backoff: () => 10, helloMs: 100, silenceMs: 60000 });
  r.h.start();
  await until(() => states(r).includes("silent"), 4000);
  assert.ok(!states(r).includes("ready"));
  assert.equal(r.spawnArgs.length, 2);
  await r.h.quit();
});

test("defaults: 15 s for the hello, 30 s of silence while ready (fake clock)", async () => {
  const timers = [];
  let t = 0;
  const clock = { now: () => t, setTimeout: (fn, ms) => { const h = { fn, ms }; timers.push(h); return h; }, clearTimeout: (h) => { h.dead = true; } };
  const r = make({ FAKE_MODE: "mute" }, { clock, checkMs: 5000, silenceMs: undefined, helloMs: undefined, backoff: () => 1 });
  r.h.start();
  const tick = async (ms) => {
    t += ms;
    await until(() => timers.some((x) => !x.dead && !x.ran));
    const x = timers.find((y) => !y.dead && !y.ran);
    x.ran = true; x.fn();
  };
  await until(() => r.spawnArgs.length === 1);
  await sleep(50);
  await tick(5000); await tick(5000);
  assert.ok(!states(r).includes("dropped"), "10 s in: still waiting");
  await tick(5000);
  assert.ok(states(r).includes("dropped"), "15 s in: no hello");
  await r.h.quit();
});

test("a crash restarts and the second run is ready", async () => {
  const cnt = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "cav-")), "n");
  const r = make({ FAKE_MODE: "crash", FAKE_COUNT: cnt }, { backoff: () => 10 });
  r.h.start();
  await until(() => states(r).includes("dropped"));
  await until(() => states(r).filter((s) => s === "ready").length >= 2, 6000);
  await r.h.quit();
});

test("a program that crashes on every start is restarted three times, then the state is crashed, once", async () => {
  for (const mode of ["crash-always", "exit-early"]) {
    const waits = [];
    const r = make({ FAKE_MODE: mode }, { backoff: (n) => { waits.push(n); return 10; } });
    r.h.start();
    await until(() => states(r).includes("crashed"), 8000);
    assert.equal(r.spawnArgs.length, 4, `${mode}: first start plus three restarts`);
    assert.deepEqual(waits, [0, 1, 2]);
    assert.equal(states(r).filter((s) => s === "crashed").length, 1);
    assert.match(r.statuses[r.statuses.length - 1].text, /3 restarts/);
    await sleep(300);
    assert.equal(r.spawnArgs.length, 4);
    await r.h.quit();
  }
});

test("hello then death must not loop forever: crashes are forgotten only after a stable stretch", async () => {
  const r = make({ FAKE_MODE: "crash-always" }, { backoff: () => 10, stableMs: 60000 });
  r.h.start();
  await until(() => states(r).includes("crashed"), 8000);
  assert.ok(states(r).filter((s) => s === "ready").length >= 4, "it did say hello each time");
  await r.h.quit();
});

test("a stable ready stretch forgets earlier crashes", async () => {
  const cnt = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "cav-")), "n");
  const r = make({ FAKE_MODE: "crash", FAKE_COUNT: cnt }, { backoff: () => 10, stableMs: 50 });
  r.h.start();
  await until(() => states(r).filter((s) => s === "ready").length >= 2, 6000);
  await sleep(150);
  assert.equal(r.h.attemptsForTest, 0);
  await r.h.quit();
});

test("no timer is left after quit", async () => {
  const timers = [];
  const clock = { now: () => Date.now(), setTimeout: (fn, ms) => { const h = { fn, ms, dead: false }; timers.push(h); h.real = setTimeout(() => { if (!h.dead) { h.dead = true; fn(); } }, ms); return h; }, clearTimeout: (h) => { h.dead = true; clearTimeout(h.real); } };
  const r = make({}, { clock });
  r.h.start();
  await until(() => states(r).includes("ready"));
  await r.h.quit();
  assert.deepEqual(timers.filter((x) => !x.dead).map((x) => x.ms), [], "every timer cleared");
});

test("back-off doubles to 30 s", () => {
  assert.deepEqual([0, 1, 2, 3, 4, 5, 6, 20].map(backoffMs), [1000, 2000, 4000, 8000, 16000, 30000, 30000, 30000]);
});

test("back-off grows between failed starts (fake clock), three restarts then crashed", async () => {
  const timers = [];
  let t = 0;
  const clock = { now: () => t, setTimeout: (fn, ms) => { const h = { fn, ms }; timers.push(h); return h; }, clearTimeout: (h) => { h.dead = true; } };
  const r = make({}, {
    clock,
    spawn: () => { throw new Error("boom"); },
  });
  r.h.start();
  const waits = [];
  for (let i = 0; i < 3; i++) {
    await until(() => timers.some((x) => !x.dead && !x.ran));
    const x = timers.find((y) => !y.dead && !y.ran);
    x.ran = true; waits.push(x.ms); x.fn();
  }
  await until(() => states(r).includes("crashed"));
  assert.deepEqual(waits, [1000, 2000, 4000]);
  assert.ok(!timers.some((x) => !x.dead && !x.ran), "nothing is scheduled after giving up");
});

test("child errors become words: not found, not allowed, wrong platform; never a raw message", () => {
  const { describeFailure } = require("../out/errors.js");
  const cases = [
    [{ code: "ENOENT", message: "spawn /x ENOENT" }, /was not found/],
    [{ code: "EACCES", message: "spawn /x EACCES" }, /permission denied/],
    [{ code: "ENOEXEC", message: "x" }, /wrong platform/],
    [{ message: "spawn Unknown system error -8" , code: "Unknown system error -8" }, /could not be run/],
    [{ message: "Command failed: x\nError: %1 is not a valid Win32 application." }, /wrong platform/],
    [{ killed: true, signal: "SIGTERM", message: "x" }, /in time/],
    [{ message: "`--version` did not print a version" }, /probably not Code Arena/],
  ];
  for (const [e, re] of cases) {
    const f = describeFailure(e, "/p/code-arena");
    assert.match(f.text, re);
    assert.ok(!/\bat .*:\d+/.test(f.text) && !f.text.includes("\n"), f.text);
  }
  const long = describeFailure({ message: "boom sk-abcdefghijklmnop\n    at stack:1:1\n" + "x".repeat(500) }, "/p");
  assert.ok(!long.text.includes("at stack") && !long.text.includes("abcdefghijklmnop") && long.text.length < 300);
  // The one inside the extension is not the person's to make executable or to exchange: another way out is named.
  const denied = describeFailure({ code: "EACCES" }, "/x/bin/code-arena", true).text;
  assert.match(denied, /permission denied.*inside the extension.*noexec.*Install Code Arena elsewhere/);
  assert.doesNotMatch(denied, /Make it executable/);
  assert.match(describeFailure({ code: "EBADARCH", message: "bad CPU type in executable" }, "/x/bin/code-arena", true).text, /wrong platform.*install the extension's package for this system/);
  assert.equal(describeFailure({ code: "ENOENT" }, "/p").kind, "missing");
  assert.equal(describeFailure({ message: "other" }, "/p").kind, "other");
});

test("an unrunnable program: nocli in words, one start, no restart loop", async () => {
  const r = make({}, { getVersion: async () => { throw Object.assign(new Error("spawn /x ENOENT"), { code: "ENOENT" }); } });
  r.h.start();
  await until(() => states(r).includes("nocli"));
  assert.match(r.statuses.find((s) => s.state === "nocli").text, /was not found/);
  assert.ok(!/spawn/.test(r.statuses.find((s) => s.state === "nocli").text));
  await r.h.quit();
});

test("a spawn error event (ENOENT after --version passed) is nocli, not a restart loop", async () => {
  let spawns = 0;
  const r = make({}, {
    spawn: () => {
      spawns++;
      const cbs = {};
      const c = { write() {}, end() {}, kill() {}, onStdout() {}, onStderr() {}, onExit() {}, onError: (cb) => { cbs.err = cb; } };
      setTimeout(() => cbs.err(Object.assign(new Error("spawn x ENOENT"), { code: "ENOENT" })), 10);
      return c;
    },
  });
  r.h.start();
  await until(() => states(r).includes("nocli"));
  await sleep(100);
  assert.equal(spawns, 1);
  assert.match(r.statuses.find((x) => x.state === "nocli").text, /was not found/);
  await r.h.quit();
});

test("nocli when the version cannot be read; no restart loop", async () => {
  const r = make({}, { getVersion: async () => { throw new Error("spawn x ENOENT"); } });
  r.h.start();
  await until(() => states(r).includes("nocli"));
  assert.equal(r.spawnArgs.length, 0);
});

test("lines from the page are checked", async () => {
  const r = make();
  r.h.start();
  await until(() => states(r).includes("ready"));
  assert.match(r.h.fromPage("nope"), /JSON/);
  assert.match(r.h.fromPage('{"type":3}'), /type/);
  assert.match(r.h.fromPage("[1]"), /object/);
  assert.match(r.h.fromPage('{"type":"a"}\n{"type":"b"}'), /break/);
  assert.match(r.h.fromPage('{"type":"a","x":"' + "y".repeat(1024 * 1024) + '"}'), /1 MiB/);
  assert.match(r.h.fromPage(5), /text/);
  assert.equal(r.h.fromPage('{"type":"ok"}'), null);
  await r.h.quit();
  assert.match(r.h.fromPage('{"type":"ok"}'), /not connected/);
});

test("quit sends quit and the process ends", async () => {
  const r = make();
  r.h.start();
  await until(() => states(r).includes("ready"));
  const t = Date.now();
  await r.h.quit();
  assert.ok(Date.now() - t < 250, "ended on the quit line, not the kill timer");
  await sleep(100);
  assert.equal(r.spawnArgs.length, 1, "no restart after quit");
});

test("quit kills a process that ignores it after quitMs", async () => {
  const r = make({ FAKE_MODE: "deaf" });
  r.h.start();
  await until(() => states(r).includes("ready"));
  const t = Date.now();
  await r.h.quit();
  const d = Date.now() - t;
  assert.ok(d >= 250 && d < 2000, `took ${d}`);
});

test("restart starts again at once", async () => {
  const r = make();
  r.h.start();
  await until(() => states(r).includes("ready"));
  r.h.restart();
  await until(() => r.spawnArgs.length === 2 && states(r).filter((s) => s === "ready").length === 2);
  await r.h.quit();
});

test("the log never carries a key", async () => {
  const r = make({}, { logDriverOutput: () => true });
  r.h.start();
  await until(() => states(r).includes("ready"));
  r.h.fromPage('{"type":"x"}');
  await until(() => r.logs.some((l) => l.includes("leak")));
  assert.ok(!r.logs.join("\n").includes("supersecret"));
  assert.ok(r.logs.join("\n").includes('"key":"***'));
  assert.equal(P.redact("Authorization: Bearer abcdefghijkl1234"), "Authorization: Bearer ***");
  assert.equal(P.redact("use sk-abcdefghijkl now"), "use sk-*** now");
  await r.h.quit();
});

test("LineSplitter joins partial chunks and drops blank lines", () => {
  const s = new P.LineSplitter();
  assert.deepEqual(s.push('{"a":'), []);
  assert.deepEqual(s.push('1}\r\n\n{"b"'), ['{"a":1}']);
  assert.deepEqual(s.push(":2}\n"), ['{"b":2}']);
  assert.deepEqual(s.push("a\nb\nc"), ["a", "b"]);
  assert.deepEqual(s.push("\n"), ["c"]);
  const small = new P.LineSplitter(10);
  small.push("x".repeat(20));
  assert.equal(small.overflow, true);
});

test("LineSplitter caps are in bytes, not characters, and many small chunks are cheap", () => {
  const s = new P.LineSplitter(10);
  s.push("\u00e9".repeat(6)); // 6 chars, 12 bytes
  assert.equal(s.overflow, true);
  const ok = new P.LineSplitter(10);
  assert.deepEqual(ok.push("\u00e9".repeat(5) + "\n"), ["\u00e9".repeat(5)]);
  assert.equal(ok.overflow, false);
  const split = new P.LineSplitter(10);
  split.push("abcdef");
  split.push("ghijk"); // 11 bytes pending
  assert.equal(split.overflow, true);
  // a long line arriving a few bytes at a time is not rescanned: 200k chunks stay fast
  const big = new P.LineSplitter(64 * 1024 * 1024);
  const t = Date.now();
  for (let i = 0; i < 200000; i++) big.push("xxxxxxxx");
  assert.deepEqual(big.push("\n").length, 1);
  assert.ok(Date.now() - t < 2000, "linear time");
});

test("alive/state are recognised with a to_face prefix, and only near the start", () => {
  assert.ok(P.isAliveLine('{"type":"alive"}'));
  assert.ok(P.isAliveLine('{"to_face":3,"type":"alive"}'));
  assert.ok(P.isStateLine('{"to_face":12,"type":"state","x":1}'));
  assert.ok(P.isStateLine('{ "type" : "state"}'));
  assert.ok(!P.isStateLine('{"type":"echo","line":"{\\"type\\":\\"state\\"}"}'));
  assert.ok(!P.isAliveLine('{"type":"chat","text":"' + " ".repeat(80) + '\"type\":\"alive\""}'));
  assert.ok(!P.isAliveLine('{"to_face":1,"type":"state"}'));
});

test("prefixed alive lines are swallowed and keep the connection up", async () => {
  const r = make({ FAKE_ALIVE_PREFIX: "1" });
  r.h.start();
  await until(() => states(r).includes("ready"));
  await sleep(500); // past silenceMs (150): alive must be counted as sign of life
  assert.ok(!states(r).includes("dropped"));
  assert.ok(!r.lines.some((l) => l.includes('"alive"')), "alive is not relayed");
  await r.h.quit();
});

test("the driver stays silent until it is sent hello; no state is cached before", async () => {
  const r = make();
  r.h.start();
  await until(() => states(r).includes("ready"));
  await sleep(200);
  assert.ok(!r.lines.some((l) => l.includes('"state"')));
  r.h.replay();
  assert.ok(!r.lines.some((l) => l.includes('"state"')), "nothing to replay yet");
  r.h.fromPage('{"type":"hello"}');
  await until(() => r.lines.some((l) => l.includes('"state"')));
  await r.h.quit();
});

test("a refusal after the driver's own hello (ready phase) is shown, the child stopped, no restart", async () => {
  for (const mode of ["refuse", "refuse-late"]) {
    const r = make({ FAKE_MODE: mode });
    r.h.start();
    await until(() => states(r).includes("refused"));
    const s = r.statuses.find((x) => x.state === "refused");
    assert.match(s.text, mode === "refuse" ? /does not match/ : /refused late/);
    assert.ok(!r.lines.some((l) => l.includes("remote_refused")), "not relayed to the page");
    await sleep(1400);
    assert.equal(r.spawnArgs.length, 1, "no auto-restart");
    assert.ok(!states(r).includes("dropped"));
    assert.equal(r.statuses[r.statuses.length - 1].state, "refused");
    r.h.restart(); // the user's Restart command starts again
    await until(() => r.spawnArgs.length === 2);
    await r.h.quit();
  }
});

test("stderr is line-buffered before redaction and logged only when asked", async () => {
  const on = make({ FAKE_LOUD_STDERR: "1" }, { logDriverOutput: () => true });
  on.h.start();
  await until(() => states(on).includes("ready"));
  on.h.fromPage('{"type":"x"}');
  await until(() => on.logs.some((l) => l.includes("part-one")));
  assert.ok(on.logs.some((l) => l === "part-one part-two sk-***"), JSON.stringify(on.logs));
  await on.h.quit();
  const off = make({ FAKE_LOUD_STDERR: "1" });
  off.h.start();
  await until(() => states(off).includes("ready"));
  off.h.fromPage('{"type":"x"}');
  await sleep(300);
  assert.ok(!off.logs.some((l) => l.includes("leak") || l.includes("part-")), "driver output is not logged by default");
  await off.h.quit();
});

test("a program older than the extension needs is refused before it is started, in words", async () => {
  const prog = require("../out/program.js");
  const r = make({}, {
    getVersion: async () => "1.7.0",
    checkVersion: (v) => (prog.isTooOld(v) ? prog.tooOldText(v, "linux", "ssh-remote") : null),
  });
  r.h.start();
  await until(() => states(r).includes("refused"));
  const s = r.statuses.find((x) => x.state === "refused");
  assert.equal(s.update, true);
  assert.match(s.text, /Code Arena 1\.7\.0 is installed on the SSH host, but this extension needs 1\.8\.0 or newer\./);
  assert.match(s.text, /install command again \(curl -fsSL https:\/\/github\.com\/Binchitects\/code-arena\/releases\/latest\/download\/install\.sh \| sh\)/);
  assert.equal(r.spawnArgs.length, 0, "the old program is not started");
  await sleep(100);
  assert.deepEqual(states(r).filter((x) => x === "refused").length, 1, "no retry");
});

test("a driver on an older protocol is refused with the versions named and the way to update the program", async () => {
  const prog = require("../out/program.js");
  const r = make({ FAKE_PROTOCOL: "1", FAKE_VERSION: "1.9.0" }, {
    protocolProblem: (f) => ({ text: prog.protocolText(f, P.PROTOCOL, "win32", undefined), update: prog.protocolNeedsProgramUpdate(f, P.PROTOCOL) }),
  });
  r.h.start();
  await until(() => states(r).includes("refused"));
  const s = r.statuses.find((x) => x.state === "refused");
  assert.equal(s.update, true);
  assert.match(s.text, /Code Arena 1\.9\.0 installed on this computer speaks editor protocol 1, but this extension speaks 2\./);
  assert.match(s.text, /code-arena update/);
  assert.match(s.text, /install\.ps1/);
  assert.ok(!states(r).includes("ready"));
});

test("a driver on a newer protocol is refused too, but the advice is to update the extension, not the program", async () => {
  const prog = require("../out/program.js");
  const r = make({ FAKE_PROTOCOL: "3", FAKE_VERSION: "2.5.0" }, {
    protocolProblem: (f) => ({ text: prog.protocolText(f, P.PROTOCOL, "linux", "ssh-remote"), update: prog.protocolNeedsProgramUpdate(f, P.PROTOCOL) }),
  });
  r.h.start();
  await until(() => states(r).includes("refused"));
  const s = r.statuses.find((x) => x.state === "refused");
  assert.notEqual(s.update, true, "updating the program is not the fix");
  assert.match(s.text, /Code Arena 2\.5\.0 installed on the SSH host speaks editor protocol 3, but this extension speaks 2\./);
  assert.match(s.text, /update the Code Arena extension/);
  assert.ok(!/install\.sh|code-arena update/.test(s.text));
});

test("a refusal the program writes about the version or protocol gets the update hint; any other does not", async () => {
  const r = make({ FAKE_MODE: "refuse" }, { isMismatch: (t) => /protocol|version/i.test(t), updateHint: () => "Update it." });
  r.h.start();
  await until(() => states(r).includes("refused"));
  const s = r.statuses.find((x) => x.state === "refused");
  assert.equal(s.update, true);
  assert.match(s.text, /does not match\. Update it\.$/);
  const q = make({ FAKE_MODE: "refuse-late" }, { isMismatch: (t) => /protocol|version/i.test(t), updateHint: () => "Update it." });
  q.h.start();
  await until(() => states(q).includes("refused"));
  const t = q.statuses.find((x) => x.state === "refused");
  assert.equal(t.update, undefined);
  assert.ok(!/Update it/.test(t.text));
});


// A stand-in for `code-arena ide --stdio --client vscode`, shaped like the real driver:
//  - lines addressed to a face are prefixed {"to_face":N,"type":...}, so "type" is not the first key;
//  - its own remote_hello is written BEFORE it refuses a client (remote_refused), then it exits;
//  - it sends no `state` until it is sent {"type":"hello"} (the server injects that over the WebSocket).
// FAKE_MODE: normal | refuse | refuse-late | silent | crash | deaf  (deaf ignores quit; refuse-late refuses 150 ms
// after the hello). FAKE_ALIVE_MS sets the alive period. FAKE_ALIVE_PREFIX=1 prefixes alive lines too.
// FAKE_COUNT names a file that counts starts. FAKE_LOUD_STDERR=1 writes a long line to stderr in two parts.
"use strict";
const fs = require("node:fs");
const mode = process.env.FAKE_MODE || "normal";
const aliveMs = Number(process.env.FAKE_ALIVE_MS || 50);
if (process.argv.includes("--version")) {
  console.log("code-arena 9.9.9");
  process.exit(0);
}
let starts = 1;
if (process.env.FAKE_COUNT) {
  try { starts = Number(fs.readFileSync(process.env.FAKE_COUNT, "utf8")) + 1; } catch { /* first start */ }
  fs.writeFileSync(process.env.FAKE_COUNT, String(starts));
}
const out = (o) => process.stdout.write(JSON.stringify(o) + "\n");
const face = (o) => out({ to_face: 1, ...o });
process.stderr.write(`args=${process.argv.slice(2).join(" ")} cwd=${process.cwd()}\n`);
let buf = "";
let got = false;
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
      out({ type: "remote_hello", protocol: 2, home: "/home/x", seen: m });
      if (mode === "refuse" || m.version !== "9.9.9") {
        out({ type: "remote_refused", error: `version ${m.version} does not match` });
        process.exit(0);
      }
      if (mode === "refuse-late") {
        setTimeout(() => { out({ type: "remote_refused", error: "refused late" }); process.exit(0); }, 150);
      }
      if (mode === "crash" && starts === 1) setTimeout(() => process.exit(3), 30);
      if (mode !== "silent") setInterval(() => (process.env.FAKE_ALIVE_PREFIX ? face : out)({ type: "alive" }), aliveMs);
      continue;
    }
    if (m.type === "quit" && mode !== "deaf") process.exit(0);
    if (m.type === "hello") { face({ type: "state", n: 1 }); continue; }
    face({ type: "echo", line });
    process.stderr.write('leak "key":"sk-supersecret1234"\n');
    if (process.env.FAKE_LOUD_STDERR) { process.stderr.write("part-one "); setTimeout(() => process.stderr.write("part-two sk-abcdefghijkl\n"), 30); }
  }
});
process.stdin.on("end", () => { if (mode !== "deaf") process.exit(0); });
if (mode === "deaf") setInterval(() => out({ type: "alive" }), aliveMs);

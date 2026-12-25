// Whether a program is the one a VS Code package for TARGET must hold, read from its file without running it: made for
// that system and processor, static on Linux (it runs on any, with no library of the system), signed on Apple silicon
// (it does not start there otherwise), and of VERSION.
//   node scripts/vsix-program.js FILE TARGET VERSION      0: it is; 1: it is not, and why; 2: it could not be asked
// The version is the line `--version` prints, which is in the program's file as one text (crates/ca-cli/src/installed.rs).
"use strict";
const fs = require("node:fs");

/** What each target's program is: the system's kind of file, and the processor's number in it. */
const TARGETS = {
  "linux-x64": ["elf", 62], "linux-arm64": ["elf", 183], "alpine-x64": ["elf", 62], "alpine-arm64": ["elf", 183],
  "darwin-x64": ["macho", 0x01000007], "darwin-arm64": ["macho", 0x0100000c],
  "win32-x64": ["pe", 0x8664], "win32-arm64": ["pe", 0xaa64],
};
const KIND = { elf: "a Linux program", macho: "a macOS program", pe: "a Windows program" };

/** The kind of program, its processor, and what else is looked at; throws where the file is none of them. */
function read(b) {
  if (b.length > 64 && b.readUInt32BE(0) === 0x7f454c46) {
    if (b[4] !== 2 || b[5] !== 1) throw new Error("it is no 64-bit little-endian Linux program");
    const at = Number(b.readBigUInt64LE(32));
    const [size, count] = [b.readUInt16LE(54), b.readUInt16LE(56)];
    let loader = false;
    for (let i = 0; i < count; i++) loader = loader || b.readUInt32LE(at + i * size) === 3; // PT_INTERP
    return { kind: "elf", machine: b.readUInt16LE(18), loader };
  }
  if (b.length > 32 && b.readUInt32LE(0) === 0xfeedfacf) {
    let signed = false;
    for (let i = 0, at = 32; i < b.readUInt32LE(16); i++, at += b.readUInt32LE(at + 4)) signed = signed || b.readUInt32LE(at) === 0x1d; // LC_CODE_SIGNATURE
    return { kind: "macho", machine: b.readUInt32LE(4), signed };
  }
  if (b.length > 64 && b.toString("latin1", 0, 2) === "MZ") {
    const at = b.readUInt32LE(0x3c);
    if (b.toString("latin1", at, at + 4) === "PE\0\0") return { kind: "pe", machine: b.readUInt16LE(at + 4) };
  }
  throw new Error("it is no program of Linux, macOS or Windows");
}

/** Why `b` is not the program for `target` of `version`; null when it is. */
function problem(b, target, version) {
  const [kind, machine] = TARGETS[target];
  let is;
  try {
    is = read(b);
  } catch (e) {
    return e instanceof RangeError ? "its file is cut short" : e.message;
  }
  if (is.kind !== kind) return `it is ${KIND[is.kind]}`;
  if (is.machine !== machine) return `it is for another processor (its file says 0x${is.machine.toString(16)}, not 0x${machine.toString(16)})`;
  if (is.loader) return "it is not static: it would need the system's C library";
  if (target === "darwin-arm64" && !is.signed) return "it has no signature, and Apple silicon starts none without";
  if (!b.includes(`code-arena ${version}\n`, 0, "latin1")) {
    const said = /code-arena (\d+\.\d+\.\d+[0-9A-Za-z.+-]*)\n/.exec(b.toString("latin1"));
    return said ? `it is Code Arena ${said[1]}, not ${version}` : `it does not say that it is Code Arena ${version}`;
  }
  return null;
}
module.exports = { TARGETS, problem };

if (require.main === module) {
  const [file, target, version] = process.argv.slice(2);
  if (!file || !version || !Object.hasOwn(TARGETS, target ?? "")) {
    console.error(`usage: vsix-program.js FILE TARGET VERSION (TARGET: ${Object.keys(TARGETS).join(" ")})`);
    process.exit(2);
  }
  let bytes;
  try {
    bytes = fs.readFileSync(file);
  } catch (e) {
    console.error(`vsix-program: ${e.message}`);
    process.exit(2);
  }
  const why = problem(bytes, target, version);
  if (why) console.error(`vsix-program: this is not the program for ${target}: ${why}`);
  process.exit(why ? 1 : 0);
}

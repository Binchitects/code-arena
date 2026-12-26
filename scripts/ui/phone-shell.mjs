// The Android app's page in Chrome, with what the app's shell does for it: its files under the app's own policy, no
// storage of the browser's, and one channel of lines to the engine. What is behind the channel is chosen:
//
// - `bridge(FOLDER)`: the app's real engine (`crates/ca-phone/examples/phone-bridge.rs`), which speaks to a real
//   `code-arena phone serve` and to an Arena; the shell's own lines, its sheets and its presses are said here.
// - `examples(answer)`: a function that is given each line of the page's and says the engine's, for what is not served
//   yet and for pictures (`phone-shots.mjs`).
//
// Used by scripts/ui/phone-shots.mjs and phone-real.mjs; and by hand, with a window to look at:
//
//   cd web && npx vite build --mode android; cd ..
//   cargo build -p ca-phone --examples
//   node scripts/ui/phone-shell.mjs FOLDER [--certs FOLDER]
//
// FOLDER keeps the phone: started on it again, it is the same one. Then on standard input, a line each:
//   code TEXT          what `code-arena phone add` shows (the camera's part)
//   allow N | deny N   a press on the shell's sheet N
//   {"type": ...}      any other line of the shell's
import { spawn } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { createServer } from "node:http";
import { dirname, extname, join, normalize } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { open } from "./page.mjs";

export const ROOT = join(dirname(fileURLToPath(import.meta.url)), "../..");
const PAGE = join(ROOT, "android/app/src/main/assets/page");
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".ttf": "font/ttf", ".woff": "font/woff", ".woff2": "font/woff2", ".png": "image/png" };

/** The app's own policy for the page's files, read where the app has it, so that it cannot be another one here. */
function policy() {
  const java = readFileSync(join(ROOT, "android/app/src/main/java/codearena/shell/Files.java"), "utf8");
  const said = /POLICY =([\s\S]*?");\r?\n/.exec(java)?.[1] ?? "";
  const words = [...said.matchAll(/"([^"]*)"/g)].map((m) => m[1]).join("");
  if (!words.includes("default-src")) throw new Error("the app's policy was not found in Files.java");
  return words;
}

function served() {
  if (!existsSync(join(PAGE, "phone.html"))) throw new Error("no page: cd web && npx vite build --mode android");
  const csp = policy();
  const server = createServer((q, a) => {
    const path = normalize(decodeURIComponent(new URL(q.url, "http://x").pathname));
    const file = join(PAGE, path);
    // Chrome asks for a picture of its tab by itself; the app has none.
    if (path === "/favicon.ico") return a.writeHead(204).end();
    if (!file.startsWith(PAGE) || !existsSync(file) || !extname(file)) return a.writeHead(404).end();
    a.writeHead(200, { "content-type": TYPES[extname(file)] ?? "application/octet-stream", "content-security-policy": csp, "cache-control": "no-store" });
    a.end(readFileSync(file));
  });
  return new Promise((ok) => server.listen(0, "127.0.0.1", () => ok({ server, url: `http://127.0.0.1:${server.address().port}/phone.html` })));
}

// The web view's side of the page: no storage, and the channel, given once when the page is loaded.
const BEFORE = `
  for (const name of ["localStorage", "sessionStorage"]) Object.defineProperty(window, name, { get: () => null });
  Object.defineProperty(window, "indexedDB", { get: () => { throw new Error("the app has no indexedDB"); } });
  addEventListener("load", () => {
    const { port1, port2 } = new MessageChannel();
    port1.onmessage = (e) => arenaPhone(e.data);
    window.__engine = (lines) => port1.postMessage(lines);
    postMessage("port", "*", [port2]);
  });`;

/** The app's page over an engine. `font`: Android's own setting for larger words, 1 for none. */
export async function phone(engine, { width = 360, height = 740, dark = true, font = 1, hash = "", ...more } = {}) {
  const { server, url } = await served();
  const heard = [];
  const page = await open(url + hash, {
    width, height, dark, touch: true, watched: true, before: BEFORE, ...more,
    hears: { arenaPhone: (line) => (heard.push(JSON.parse(line)), engine.page(line)) },
  });
  const give = (lines) => page.evaluate(`window.__engine?.(${JSON.stringify(lines.join("\n") + "\n")})`).catch(() => {});
  engine.start(give);
  await page.until("document.querySelector('.ph')");
  if (font !== 1) await larger(page, font);
  const close = page.close;
  return Object.assign(page, { heard, engine, larger: (by) => larger(page, by), async close() {
    engine.stop();
    await close();
    server.close();
  } });
}

/** Android's text zoom: every size of words grows, nothing else. */
const larger = (page, by) => page.evaluate(`(() => {
  const walk = (rules) => { for (const r of rules) {
    if (r.cssRules?.length) walk(r.cssRules);
    if (!r.style) continue;
    const s = r.style.fontSize; const m = /^([\\d.]+)px$/.exec(s ?? "");
    if (m) r.style.fontSize = Number(m[1]) * ${by} + "px";
  } };
  for (const s of document.styleSheets) walk(s.cssRules);
})()`);

/** An engine that is a function: `answer(line)` gives what the engine says to it (none: nothing). */
export function examples(answer, first = []) {
  let give = () => {};
  const early = [...first];
  const say = (...lines) => (give ? give(lines.map((m) => JSON.stringify(m))) : early.push(...lines));
  return {
    say,
    start: (g) => ((give = g), early.length && say(...early)),
    page: (line) => {
      const m = JSON.parse(line);
      const said = answer(m, say);
      if (said) say(...[said].flat().map((a) => ("n" in m && !("n" in a) ? { ...a, n: m.n } : a)));
    },
    stop() {},
  };
}

/** The app's real engine as a program of its own. `toShell` is told what the engine wants of the shell. */
export function bridge(folder, { certs = [], name = "Pixel 8", toShell = () => {} } = {}) {
  const program = join(ROOT, "target/debug/examples/phone-bridge");
  const child = spawn(program, [folder, "--name", name, ...certs.flatMap((c) => ["--certs", c])], { stdio: ["pipe", "pipe", "inherit"] });
  const kill = () => child.kill();
  process.once("exit", kill);
  let give = () => {};
  const [shown, told] = [[], []];
  const waiting = [];
  const call = (m) => child.stdin.writable && child.stdin.write(`${JSON.stringify(m)}\n`);
  createInterface({ input: child.stdout }).on("line", (line) => {
    const m = JSON.parse(line);
    if (m.call === "toPage") {
      told.push(...m.lines.map((l) => JSON.parse(l)));
      give(m.lines);
    } else if (m.call === "toShell") {
      shown.push(m.line);
      toShell(m.line);
      for (const w of [...waiting]) if (w.is(m.line)) (waiting.splice(waiting.indexOf(w), 1), w.ok(m.line));
    }
  });
  return {
    child,
    /** What it said to the shell, and to the page. */
    shown,
    told,
    start: (g) => ((give = g), call({ call: "shell", line: { type: "shell_front", front: true } })),
    page: (line) => call({ call: "page", line }),
    shell: (line, secret) => call({ call: "shell", line, ...(secret === undefined ? {} : { secret }) }),
    press: (sheet, press) => call({ call: "press", sheet, press }),
    /** The next line for the shell that is so; one that came already counts when `from` says from where on. */
    until: (is, from = shown.length, most = 30_000) => new Promise((ok, no) => {
      const there = shown.slice(from).find(is);
      if (there) return ok(there);
      const late = setTimeout(() => no(new Error(`the engine did not say it to the shell; it said ${shown.map((m) => m.type).join(", ")}`)), most);
      waiting.push({ is, ok: (m) => (clearTimeout(late), ok(m)) });
    }),
    stop() {
      process.off("exit", kill);
      child.stdin.end();
      kill();
    },
  };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [folder, ...rest] = process.argv.slice(2);
  if (!folder) {
    console.error("node scripts/ui/phone-shell.mjs FOLDER [--certs FOLDER]");
    process.exit(2);
  }
  const certs = rest.flatMap((a, i) => (a === "--certs" ? [rest[i + 1]] : []));
  const engine = bridge(folder, { certs, toShell: (m) => console.log(JSON.stringify(m)) });
  const page = await phone(engine, { shown: true });
  engine.child.once("exit", () => process.exit(1));
  for await (const line of createInterface({ input: process.stdin })) {
    const [word, ...of] = line.trim().split(" ");
    if (word === "code") engine.shell({ type: "shell_code", text: of.join(" ") });
    else if (word === "allow" || word === "deny") engine.press(Number(of[0]), word);
    else if (line.trim().startsWith("{")) engine.shell(JSON.parse(line));
    else if (word) console.log("code TEXT, allow N, deny N, or a line of the shell's");
  }
  await page.close();
}

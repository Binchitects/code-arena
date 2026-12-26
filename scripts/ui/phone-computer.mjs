// A whole small world for the app's page: a computer of its own (a home, a trusted folder, the stand-in model, the real
// `code-arena phone serve` on 127.0.0.1), the app's real engine, and its page in Chrome; and the hands of who is there:
// the person at the phone (`press`, `writeIn`, `chat`), the person at the computer (`person`, `ide`), and the shell,
// which presses on the engine's sheets (`sheet`). Used by scripts/ui/phone-real.mjs.
//
// Nobody's account, model or key: a home made for it, deleted after. Every port is one that was free.
import { spawn, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { connect, createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { ROOT, bridge, phone } from "./phone-shell.mjs";

const program = join(ROOT, "target/debug/code-arena");
export const sleep = (ms) => new Promise((f) => setTimeout(f, ms));
export const must = (is, what) => {
  if (!is) throw new Error(what);
};
const free = () => new Promise((ok) => {
  const s = createServer().listen(0, "127.0.0.1", () => {
    const { port } = s.address();
    s.close(() => ok(port));
  });
});

/** Lines of JSON, waited for: `next(is)` gives the first that is so and takes it out. */
function heard(stream, who) {
  const all = [];
  let wake = () => {};
  createInterface({ input: stream }).on("line", (l) => {
    try {
      all.push(JSON.parse(l));
    } catch {
      return;
    }
    wake();
  });
  return {
    all,
    async next(is, most = 30_000) {
      const end = Date.now() + most;
      for (;;) {
        const i = all.findIndex(is);
        if (i >= 0) return all.splice(i, 1)[0];
        if (Date.now() > end) throw new Error(`${who} did not say it; it said ${all.slice(-12).map(short).join("\n       ")}`);
        await new Promise((f) => ((wake = f), setTimeout(f, 200)));
      }
    },
  };
}

/** One line in as much room as a report has. */
export const short = (m) => {
  const s = JSON.stringify(m);
  return s.length > 260 ? `${s.slice(0, 260)}…` : s;
};

/** The world, its phone not yet paired. `settings`: the computer's, beside what every one here has. */
export async function world(settings = {}) {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "arena-phone-")));
  const [home, work] = [join(dir, "home"), join(dir, "shop")];
  const started = [];
  const run = (file, args, opts) => (started.push(spawn(file, args, opts)), started.at(-1));
  for (const d of [join(home, "config"), join(home, "data"), join(work, "src")]) mkdirSync(d, { recursive: true });
  writeFileSync(join(home, "config/settings.json"), JSON.stringify({ "phone.listen": ["127.0.0.1"], "phone.atLogin": false, "arena.syncChats": false, "mcp.arenaTools": false, "mcp.coreIntelTools": false, "memory.autoCapture": false, "plan.secondReading": false, "tools.sandbox": "off", ...settings }));
  writeFileSync(join(home, "data/trust.json"), JSON.stringify({ folders: { [work]: true } }));
  writeFileSync(join(work, "src/main.rs"), 'fn main() {\n    println!("hello");\n}\n');
  const git = (...a) => spawnSync("git", ["-C", work, "-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false", ...a]);
  git("init", "-q", "-b", "main");
  git("config", "core.autocrlf", "false");
  git("add", "-A");
  git("commit", "-qm", "start");

  const port = await free();
  const env = { ...process.env, HOME: home, CODE_ARENA_HOME: home, ARENA_URL: "https://arena.example", ARENA_API_KEY: "sk-test-only", ARENA_MODEL: "qwen", ARENA_PROJECT: "p-test", ARENA_GATEWAY_URL: `http://127.0.0.1:${port}`, NO_PROXY: "127.0.0.1", NO_COLOR: "1" };
  // The desk's own programs begin with what is in the person's own shell; what this script was begun with is not theirs.
  for (const name of ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "CODE_ARENA_MODE", "ARENA_MCP_URL"]) delete env[name];
  run("python3", ["-I", join(ROOT, "scripts/ui/fake-model.py"), String(port)], { stdio: "ignore" });
  for (let i = 0; !(await fetch(`${env.ARENA_GATEWAY_URL}/v1/models`).then((r) => r.ok, () => false)); i++) {
    must(i < 200, "the stand-in model did not come up");
    await sleep(100);
  }

  /** A run of the program, to its end: what it printed. */
  const code_arena = (...args) => new Promise((ok, no) => {
    const child = spawn(program, args, { cwd: work, env, stdio: ["ignore", "pipe", "pipe"] });
    let said = "";
    for (const s of [child.stdout, child.stderr]) s.on("data", (d) => (said += d));
    const late = setTimeout(() => child.kill(), 120_000);
    child.on("close", (code) => (clearTimeout(late), code === 0 ? ok(said) : no(new Error(`code-arena ${args.join(" ")}: ${said}`))));
  });
  const instance = () => JSON.parse(readFileSync(join(home, "data/phone.instance"), "utf8"));

  const engine = bridge(join(dir, "phone"));
  const page = await phone(engine, {});
  // A person touches what stands still: what grows over it or is drawn anew has done so first. `one`: the element.
  const touch = page.tap;
  page.tapOn = async (one, most) => {
    await page.until(`!!(${one})`, most);
    const at = `(() => { const e = ${one}; if (!e) return ""; const r = e.getBoundingClientRect(); return [r.x, r.y, r.width, r.height].join(" "); })()`;
    for (let i = 0, was = ""; i < 40; i++) {
      const now = await page.evaluate(at);
      if (now && now === was) break;
      was = now;
      await sleep(60);
    }
    await page.evaluate(`document.querySelectorAll("[data-touched]").forEach((e) => e.removeAttribute("data-touched")); (${one})?.setAttribute("data-touched", "")`);
    await touch("[data-touched]");
  };
  page.tap = (selector, nth = 0) => page.tapOn(`document.querySelectorAll(${JSON.stringify(selector)})[${nth}]`);
  // A button by its words without the sign beside them, or by its name for a screen reader; what is on the screen that is
  // shown. Capitals may be the look's alone.
  await page.evaluate("window.__named = (b, text) => [b.innerText.replace(/[\\ue000-\\uf8ff]/g, '').trim(), b.getAttribute('aria-label') ?? ''].some((n) => n.toLowerCase() === text.toLowerCase()); window.__has = (text) => document.querySelector('.ph').innerText.toLowerCase().includes(text.toLowerCase()); window.__shown = () => document.querySelector('.ph-screen:not([hidden])');");

  /** What the page was told holds these words, where the person sees them. */
  const has = (text, most) => page.until(`__has(${JSON.stringify(text)})`, most);
  const hasNot = (text, most) => page.until(`!__has(${JSON.stringify(text)})`, most);
  const at = () => page.evaluate("location.hash");
  const which = (text) => `[...document.querySelectorAll("button")].find((b) => b.checkVisibility() && !b.disabled && __named(b, ${JSON.stringify(text)}))`;

  let mark = 0;
  const w = {
    dir, home, work, env, engine, page, run, program, code_arena, instance, has, hasNot, at,
    /** A touch on the button of that name (its words, or its name for a screen reader). */
    async press(text, most) {
      await page.until(`!!${which(text)}`, most);
      await page.evaluate(`${which(text)}?.scrollIntoView({ block: "nearest" })`);
      await page.tapOn(which(text), most);
    },
    /** Words written into a box, once the touch on it brought the caret there: what stands over it may just come or go. */
    async writeIn(box, words) {
      for (let i = 0; !(await page.evaluate(`document.activeElement?.matches(${JSON.stringify(box)})`)); i++) {
        must(i < 20, `${box} does not take the caret`);
        await page.tap(box);
        await sleep(150);
      }
      await page.type(words);
    },
    /** The box under the chat. */
    write: (words) => w.writeIn(".ph-screen:not([hidden]) .ph-box > .ph-write textarea", words),
    /** Words written there and sent by this button: they are the chat's when the box is empty again. */
    async send(words, by = "Send") {
      if (by === "Send") mark = engine.told.length;
      await w.write(words);
      await w.press(by);
      await page.until("__shown().querySelector('.ph-box > .ph-write textarea').value === ''");
    },
    /** One of the bar's screens, from wherever the person is. */
    async tab(name) {
      for (let i = 0; !["", "#work", "#new", "#history"].includes(await at()); i++) {
        must(i < 12, `Back does not lead out of ${await at()}`);
        const was = await at();
        await page.back();
        await page.until(`location.hash !== ${JSON.stringify(was)}`, 5000);
      }
      await page.tap(".ph-bar button", ["Work", "History", "New"].indexOf(name));
    },
    /** The row whose words hold these, on the screen that is shown. */
    async row(words, most, screen = "chat") {
      const one = `[...document.querySelectorAll(".ph-row-open")].find((e) => e.checkVisibility() && e.innerText.includes(${JSON.stringify(words)}))`;
      await page.until(`!!${one}`, most);
      // It may stand under the bar.
      await page.evaluate(`${one}?.scrollIntoView({ block: "nearest" })`);
      await page.tapOn(one, most);
      await page.until(`location.hash.startsWith('#${screen}/')`);
    },
    /** The chat of that title, from the list. */
    async chat(words) {
      await w.tab("History");
      await w.row(words);
      await page.until("document.querySelector('.ph-thread .ph-item')");
    },
    /** From here on turns are counted. */
    begins: () => (mark = engine.told.length),
    /** The turn that was begun with `send` is over (or so many since `begins`), and nothing runs in the open chat. */
    async rests(turns = 1, most = 60_000) {
      for (const end = Date.now() + most; engine.told.slice(mark).filter((m) => m.type === "turn_end").length < turns; await sleep(50)) must(Date.now() < end, "the turn did not end");
      await page.until("!__shown().querySelector('.ph-stop')", most);
    },
    /** The sentences over the screen are read and put away. */
    async notes() {
      for (let i = 0; i < 5 && (await page.evaluate("!!document.querySelector('.ph-notes button')")); i++) await page.tap(".ph-notes button");
    },
    /** The sheet of the question the person opened: the one that can be allowed. What was not yet so comes with it. */
    async sheet(from) {
      const first = await engine.until((m) => m.type === "show_sheet" && m.kind === "ask", from);
      must(first.allow === false, `the sheet came with Allow at once: ${short(first)}`);
      const then = await engine.until((m) => m.type === "show_sheet" && m.allow === true && m.sheet === first.sheet, from);
      must(first.title === then.title && JSON.stringify(first.rows) === JSON.stringify(then.rows), "the question's words changed under one number");
      return then;
    },
    /** "Open the question" is pressed. Where the thread just grew, the touch may have met what stood there before. */
    async asks() {
      const from = page.heard.length;
      for (let i = 0; !page.heard.slice(from).some((m) => m.type === "page_open"); i++) {
        must(i < 10, "the question does not open");
        await w.press("Open the question", 40_000);
        await sleep(300);
      }
    },
    /** What waits is unfolded, if the person did not leave it so. */
    async unfold() {
      await page.until("document.querySelector('.ph-queue-open')");
      if (await page.evaluate("document.querySelector('.ph-queue-open').getAttribute('aria-expanded') !== 'true'")) await page.tap(".ph-queue-open");
    },
    /** Opens the question on the screen and answers it, as the shell would once the person pressed. */
    async answer(yes) {
      const from = engine.shown.length;
      await w.asks();
      const sheet = await w.sheet(from);
      engine.press(sheet.sheet, yes ? "allow" : "deny");
      await engine.until((m) => (m.type === "show_sheet" && m.sheet === sheet.sheet && m.state === "taken") || (m.type === "show_sheet_end" && m.sheet === sheet.sheet), from);
      engine.shell({ type: "shell_sheet", sheet: sheet.sheet, press: "close" });
      return sheet;
    },
    /** The person at the computer: what the window's dialog or `code-arena phone add` does. */
    async person() {
      const { port, key } = instance();
      const s = connect(port, "127.0.0.1");
      const { next } = heard(s, "the computer's dialog");
      const say = (m) => s.write(`${JSON.stringify(m)}\n`);
      say({ key, verb: "words" });
      await next((m) => m.ok === true);
      say({ type: "phones" });
      return { say, hears: next, end: () => s.destroy() };
    },
    /** The phone is let in, with every right. */
    async pair() {
      const p = await w.person();
      p.say({ type: "phone_code" });
      const { text } = await p.hears((m) => m.type === "phone_code");
      const sheet = engine.until((m) => m.type === "show_sheet");
      engine.shell({ type: "shell_code", text });
      engine.press((await sheet).sheet, "allow");
      const wants = await p.hears((m) => m.type === "phone_wants");
      p.say({ type: "phone_allow", number: wants.number, rights: ["look", "answer", "work"] });
      await engine.until((m) => m.type === "show_pairing" && m.state === "paired", 0);
      p.end();
      await page.until("document.querySelector('.ph-bar')");
    },
    /** An editor's extension on the folder: a real `code-arena ide --stdio`, which lends its session to the phone. */
    async ide(client = "vscode") {
      const child = run(program, ["ide", "--stdio", "--client", client, "-C", work], { cwd: work, env, stdio: ["pipe", "pipe", "ignore"] });
      const { next, all } = heard(child.stdout, "the editor's session");
      const say = (m) => child.stdin.write(`${JSON.stringify(m)}\n`);
      const hello = await next((m) => m.type === "remote_hello");
      say({ type: "remote_hello", protocol: hello.protocol, version: hello.version, client, can: [] });
      say({ type: "hello" });
      const { session } = await next((m) => m.type === "state");
      return { say, next, all, session, end: () => child.stdin.end() };
    },
    async close() {
      await page.close().catch(() => {});
      let pid;
      try {
        pid = instance().pid;
      } catch {
        // It never came up.
      }
      await code_arena("phone", "off").catch(() => {});
      for (const c of started) c.kill();
      // Told to end it does; one that does not is this script's own all the same.
      for (let i = 0; pid && i < 50; i++) {
        try {
          process.kill(pid, i > 40 ? "SIGKILL" : 0);
        } catch {
          pid = undefined;
          break;
        }
        await sleep(100);
      }
      rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
    },
  };
  return w;
}

/** The stand-in Arena, with a certificate of its own: its address, and `kill`. */
export async function arena(w) {
  const port = await free();
  // Built in the build image, the stand-in looks for its certificates where the source was there: /src.
  const stand_in = "target/debug/examples/stand-in-arena";
  const box = ["--ro-bind", "/usr", "/usr", "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64", "--proc", "/proc", "--dev", "/dev", "--ro-bind", ROOT, "/src", "--unshare-pid", "--die-with-parent"];
  const built = readFileSync(join(ROOT, stand_in)).includes(join(ROOT, "crates/ca-phone"));
  const stdio = ["ignore", "pipe", "ignore"];
  const child = built ? w.run(join(ROOT, stand_in), [String(port)], { stdio }) : w.run("bwrap", [...box, `/src/${stand_in}`, String(port)], { stdio });
  const url = await new Promise((ok, no) => {
    const late = setTimeout(() => no(new Error("the stand-in Arena did not come up")), 30_000);
    createInterface({ input: child.stdout }).on("line", (l) => /^Arena (\S+)/.test(l) && (clearTimeout(late), ok(/^Arena (\S+)/.exec(l)[1])));
  });
  return { url, kill: () => child.kill() };
}

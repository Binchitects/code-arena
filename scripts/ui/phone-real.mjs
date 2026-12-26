// The Android app's page over the app's own engine, with a real computer (`code-arena phone serve`, on 127.0.0.1, with
// sessions a stand-in model made) and the stand-in Arena beside it: from the first start to a chat through Arena, by
// touches on the page. The shell's part (its code field, its sheets) is said by this script. No account, no model and
// no key of anybody's: a home of its own, deleted after. What only a phone has (the camera, Android's Back, the
// keyboard, the notices) is not here.
//
//   cd web && npx vite build --mode android; cd ..
//   cargo build -p ca-cli; cargo build -p ca-phone --examples
//   node scripts/ui/phone-real.mjs [FOLDER for the pictures]
import { spawn, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { connect } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { ROOT, bridge, phone } from "./phone-shell.mjs";

const out = process.argv[2] ?? join(ROOT, "target/ui/phone-real");
mkdirSync(out, { recursive: true });
const dir = realpathSync(mkdtempSync(join(tmpdir(), "arena-phone-")));
const [home, work] = [join(dir, "home"), join(dir, "shop")];
const program = join(ROOT, "target/debug/code-arena");
const started = [];
const run = (file, args, opts) => (started.push(spawn(file, args, opts)), started.at(-1));
/** The first line of a program's words that is so. */
const line = (child, is) => new Promise((ok, no) => {
  const late = setTimeout(() => no(new Error("a program did not come up")), 30_000);
  createInterface({ input: child.stdout }).on("line", (l) => is.test(l) && (clearTimeout(late), ok(is.exec(l)[1])));
});

let failed = 0;
async function step(name, what) {
  try {
    await what();
    console.log(`ok   ${name}`);
  } catch (e) {
    failed++;
    console.log(`FAIL ${name}: ${e.message}`);
    await page?.shot(join(out, "WRONG.png")).catch(() => {});
    throw e;
  }
}
const must = (is, what) => {
  if (!is) throw new Error(what);
};

// ---- the computer ----

for (const d of [join(home, "config"), join(home, "data"), join(work, "src")]) mkdirSync(d, { recursive: true });
writeFileSync(join(home, "config/settings.json"), JSON.stringify({ "phone.listen": ["127.0.0.1"], "arena.syncChats": false, "mcp.arenaTools": false, "mcp.coreIntelTools": false }));
writeFileSync(join(home, "data/trust.json"), JSON.stringify({ folders: { [work]: true } }));
writeFileSync(join(work, "src/main.rs"), 'fn main() {\n    println!("hello");\n}\n');
const git = (...a) => spawnSync("git", ["-C", work, "-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false", ...a]);
git("init", "-q", "-b", "main");
git("config", "core.autocrlf", "false");
git("add", "-A");
git("commit", "-qm", "start");

const env = { ...process.env, HOME: home, CODE_ARENA_HOME: home, ARENA_URL: "https://arena.example", ARENA_API_KEY: "sk-test-only", ARENA_MODEL: "qwen", ARENA_PROJECT: "p-test", NO_PROXY: "127.0.0.1", NO_COLOR: "1" };
function code_arena(...args) {
  const r = spawnSync(program, args, { cwd: work, env, encoding: "utf8", timeout: 120_000 });
  if (r.status !== 0) throw new Error(`code-arena ${args.join(" ")}: ${r.stdout}${r.stderr}`);
  return r.stdout;
}
const instance = () => JSON.parse(readFileSync(join(home, "data/phone.instance"), "utf8"));

/** The person at the computer: what the window's dialog or `code-arena phone add` does. */
async function person() {
  const { port, key } = instance();
  const s = connect(port, "127.0.0.1");
  const heard = [];
  let wake = () => {};
  createInterface({ input: s }).on("line", (l) => (heard.push(JSON.parse(l)), wake()));
  const say = (m) => s.write(`${JSON.stringify(m)}\n`);
  const hears = async (is) => {
    const end = Date.now() + 30_000;
    for (;;) {
      const i = heard.findIndex(is);
      if (i >= 0) return heard.splice(i, 1)[0];
      if (Date.now() > end) throw new Error("the computer did not say it");
      await new Promise((f) => ((wake = f), setTimeout(f, 200)));
    }
  };
  say({ key, verb: "words" });
  await hears((m) => m.ok === true);
  say({ type: "phones" });
  return { say, hears, end: () => s.destroy() };
}

/** The first request of the long chat is there; its words are the chat's title too. */
const FIRST = "[...document.querySelectorAll('.ph-thread .user')].some((e) => e.innerText.includes('for the 1. time'))";

let page;
let engine;
const has = (text) => page.until(`document.body.innerText.includes(${JSON.stringify(text)})`);
const shot = (name) => page.shot(join(out, `${name}.png`));
const at = () => page.evaluate("location.hash");
const button = (text) => page.evaluate(`(() => { const b = [...document.querySelectorAll("button")].filter((b) => b.checkVisibility() && __named(b, ${JSON.stringify(text)})); b[0]?.scrollIntoView({ block: "nearest" }); return [...document.querySelectorAll("button")].indexOf(b[0]); })()`);
/** Words written into a box, once the touch on it brought the caret there: what stands over it may just come or go. */
async function writeIn(box, words) {
  for (let i = 0; !(await page.evaluate(`document.activeElement?.matches(${JSON.stringify(box)})`)); i++) {
    must(i < 20, `${box} does not take the caret`);
    await page.tap(box);
    await new Promise((f) => setTimeout(f, 150));
  }
  await page.type(words);
}
/** A touch on the button of that name. */
async function press(text) {
  await page.until(`[...document.querySelectorAll("button")].some((b) => b.checkVisibility() && !b.disabled && __named(b, ${JSON.stringify(text)}))`);
  await page.tap("button", await button(text));
}

try {
  const model = run("python3", ["-I", join(ROOT, "scripts/ui/fake-model.py"), "18747"], { stdio: "ignore" });
  void model;
  env.ARENA_GATEWAY_URL = "http://127.0.0.1:18747";
  for (let i = 0; ; i++) {
    if (await fetch("http://127.0.0.1:18747/v1/models").then((r) => r.ok, () => false)) break;
    must(i < 100, "the stand-in model did not come up");
    await new Promise((f) => setTimeout(f, 100));
  }
  // One in the mode where the person is asked: what the computer serves of it is seen below.
  code_arena("-p", "hello there, politely");
  code_arena("--mode", "yolo", "-p", "please edit the greeting");
  code_arena("--mode", "yolo", "-p", "a mixed turn");
  code_arena("--mode", "yolo", "-p", "یک پاسخ persian");
  for (let i = 1; i <= 14; i++) code_arena("--mode", "yolo", ...(i > 1 ? ["-c"] : []), "-p", `hello there, for the ${i}. time`);
  code_arena("phone", "on");

  // Built in the build image, the stand-in looks for its certificates where the source was there: /src.
  const stand_in = "target/debug/examples/stand-in-arena";
  const box = ["--ro-bind", "/usr", "/usr", "--symlink", "usr/lib", "/lib", "--symlink", "usr/lib64", "/lib64", "--proc", "/proc", "--dev", "/dev", "--ro-bind", ROOT, "/src", "--unshare-pid", "--die-with-parent"];
  const built = readFileSync(join(ROOT, stand_in)).includes(join(ROOT, "crates/ca-phone"));
  const arena = built ? run(join(ROOT, stand_in), ["18748"], { stdio: ["ignore", "pipe", "ignore"] }) : run("bwrap", [...box, `/src/${stand_in}`, "18748"], { stdio: ["ignore", "pipe", "ignore"] });
  const url = await line(arena, /^Arena (\S+)/);

  engine = bridge(join(dir, "phone"));
  page = await phone(engine, {});
  // A button's words without the sign beside them.
  await page.evaluate("window.__named = (b, text) => b.innerText.replace(/[\\ue000-\\uf8ff]/g, '').trim() === text");

  await step("the first start says what to do, and leads to the shell's screens", async () => {
    await has("With your computer");
    await shot("01-first-start");
    const from = engine.shown.length;
    await press("Connect a computer");
    await engine.until((m) => m.type.startsWith("show_") && JSON.stringify(m).includes("pair"), from).catch(async () => must(page.heard.some((m) => m.type === "page_open" && m.what === "pair"), "page_open pair was not said"));
  });

  await step("a computer is paired: its sessions are the list", async () => {
    const p = await person();
    p.say({ type: "phone_code" });
    const { text } = await p.hears((m) => m.type === "phone_code");
    const sheet = engine.until((m) => m.type === "show_sheet");
    engine.shell({ type: "shell_code", text });
    engine.press((await sheet).sheet, "allow");
    const wants = await p.hears((m) => m.type === "phone_wants");
    p.say({ type: "phone_allow", number: wants.number, rights: ["look", "answer", "work"] });
    await engine.until((m) => m.type === "show_pairing" && m.state === "paired", 0);
    p.end();
    await has("Finished today");
    await has("a mixed turn");
    await shot("02-work");
    // What of a session this computer lets a phone do yet; the rest of the page is shown by phone-shots.mjs alone.
    const app = engine.told.findLast((m) => m.type === "app_state" && m.computer.away === false);
    console.log(`     the computer serves: ${app.can.join(" ") || "nothing"}; the phone may: ${app.rights.join(" ")}`);
    const asked = engine.told.filter((m) => m.type === "phone_list").flatMap((m) => m.rows).findLast((r) => r.title?.includes("politely"));
    console.log(`     a chat in mode ask: follow ${asked?.follow}, write ${asked?.write}${asked?.why ? `, ${asked.why}` : ""}`);
  });

  await step("History has them by their day", async () => {
    await press("History");
    await has("Today");
    must((await at()) === "#history", await at());
    await shot("03-history");
  });

  await step("a chat is opened and read, its beginning by scrolling up", async () => {
    await page.tap(".ph-screen:not([hidden]) .ph-row-open", 0);
    await page.until("document.querySelectorAll('.ph-item').length > 3");
    await has("for the 14. time");
    await shot("04-chat");
    for (let i = 0; i < 12 && !(await page.evaluate(FIRST)); i++) {
      for (let j = 0; j < 3; j++) await page.swipe([180, 200], [180, 640], 6);
      await new Promise((f) => setTimeout(f, 300));
    }
    await page.until(FIRST);
    must(await page.evaluate("(() => { const t = document.querySelector('.ph-thread'); return t.scrollHeight - t.scrollTop - t.clientHeight > 1000; })()"), "the thread sprang back to its end");
    await shot("05-chat-up");
  });

  await step("Back goes one screen back at a time", async () => {
    // A touch while the thread still rolls only stops it.
    await page.evaluate("new Promise((done) => { let y = -1; const t = setInterval(() => { const now = document.querySelector('.ph-thread').scrollTop; if (now === y) (clearInterval(t), done(1)); y = now; }, 200); })");
    must((await at()).startsWith("#chat/"), await at());
    await page.tap("[aria-label='About this chat']");
    await has("About this chat");
    must((await at()).startsWith("#about/"), await at());
    await page.back();
    await page.until("location.hash.startsWith('#chat/')");
    await page.back();
    await page.until("location.hash === '#history'");
    await page.back();
    await page.until("['', '#work'].includes(location.hash)");
    await has("Finished today");
  });

  await step("a right-to-left chat stands from right to left", async () => {
    await page.until("[...document.querySelectorAll('.ph-row-title')].some((e) => e.innerText.includes('پاسخ'))");
    await page.tap(".ph-row-open", await page.evaluate("[...document.querySelectorAll('.ph-row-open')].findIndex((e) => e.innerText.includes('پاسخ'))"));
    await page.until("document.querySelector('.ph-thread .user')");
    must((await page.evaluate("getComputedStyle(document.querySelector('.ph-thread .user [dir]')).direction")) === "rtl", "the request is not from right to left");
    await shot("06-persian");
    await page.back();
    await page.until("!location.hash.startsWith('#chat')");
  });

  await step("a word is found in a chat's text, and the hit opens there", async () => {
    await page.tap(".ph-screen:not([hidden]) [aria-label=Search]");
    await writeIn(".ph-screen:not([hidden]) .ph-search input", "3. time");
    await page.until("document.querySelector('.ph-hit')");
    await shot("07-search");
    await page.tap(".ph-hit");
    await has("for the 3. time");
    await shot("08-hit");
    await page.back();
    await page.until("location.hash === '#search'");
    must((await page.evaluate("document.querySelectorAll('.ph-hit').length")) > 0, "the hits are gone");
    await page.back();
  });

  await step("the computer goes away: the top line says it, and what is kept is grey", async () => {
    await page.until("!location.hash.startsWith('#search')");
    process.kill(instance().pid);
    await page.until("document.querySelector('.ph-top')");
    await page.until("document.querySelector('.ph-screen:not([hidden]) .ph-grey')");
    await shot("09-away");
  });

  await step("a chat that was read is there without it", async () => {
    await page.tap(".ph-row-open", await page.evaluate("[...document.querySelectorAll('.ph-row-open')].findIndex((e) => e.innerText.includes('14. time') || e.innerText.includes('hello there'))"));
    await has("for the 14. time");
    await has("What you write is kept here until");
    await shot("10-kept-chat");
    await writeIn(".ph-screen:not([hidden]) .ph-write textarea", "And later this.");
    await page.back();
  });

  await step("signed in to Arena, its chats are on the list", async () => {
    await press("History");
    const from = engine.shown.length;
    engine.shell({ type: "shell_signin", url, address: "127.0.0.1", user: "sara", budget: 10 }, "a password with a blank");
    const ca = await engine.until((m) => m.type === "show_ca" || (m.type === "show_signin" && m.state !== "working"), from);
    if (ca.type === "show_ca") engine.shell({ type: "shell_ca", sha256: ca.sha256, trust: true });
    await has("The basket's total");
    await shot("11-arena-list");
  });

  await step("a chat goes on through Arena", async () => {
    await page.tap(".ph-screen:not([hidden]) .ph-row-open", await page.evaluate("[...document.querySelector('.ph-screen:not([hidden])').querySelectorAll('.ph-row-open')].findIndex((e) => e.innerText.includes(\"The basket's total\"))"));
    await has("It is taken off twice.");
    await writeIn(".ph-screen:not([hidden]) .ph-write textarea", "Where is it taken off?");
    await press("Send");
    await page.until("document.querySelectorAll('.ph-thread .user').length === 2 && document.querySelectorAll('.ph-thread .assistant').length === 2 && document.querySelector('.ph-screen:not([hidden]) .ph-write textarea').value === ''");
    await page.until("![...document.querySelectorAll('button')].some((b) => b.checkVisibility() && b.innerText.trim() === 'Stop')");
    await shot("12-arena-chat");
    await page.back();
  });

  await step("a new chat is begun through Arena", async () => {
    await press("New");
    await has("goes through Arena");
    await writeIn(".ph-screen:not([hidden]) .ph-new textarea", "Give me five names for the summer sale.");
    await shot("13-new-arena");
    await press("Start the chat");
    await page.until("location.hash.startsWith('#chat/')");
    await has("Give me five names");
    await page.until("document.querySelector('.ph-thread .assistant')");
    await shot("14-new-arena-chat");
  });

  await step("Arena goes away too: words that are not sent stay, and nothing says they went", async () => {
    arena.kill();
    await writeIn(".ph-screen:not([hidden]) .ph-write textarea", "And five for winter?");
    // It may be known to be away by now: then nothing is sent, and the box says so.
    await page.until("[...document.querySelectorAll('.ph-says, .ph-again, .ph-queue')].some((e) => /away|not sent|cut off|waits/.test(e.innerText)) || (document.querySelector('.ph-screen:not([hidden]) .ph-ways .primary:not(:disabled)')?.click(), false)");
    await shot("15-arena-away");
    must((await page.evaluate("document.body.innerText + document.querySelector('.ph-screen:not([hidden]) .ph-write textarea')?.value")).includes("And five for winter?"), "the words are gone");
  });

  await step("the computer is back: its list is, and the words that waited are in their box", async () => {
    code_arena("phone", "off");
    code_arena("phone", "on");
    await press("Try now");
    await page.until("location.hash.startsWith('#chat/')");
    await page.back();
    await page.until("['', '#new', '#work', '#history'].includes(location.hash)");
    await press("Work");
    await page.until("!document.querySelector('.ph-screen:not([hidden]) .ph-grey')");
    await page.tap(".ph-row-open", await page.evaluate("[...document.querySelectorAll('.ph-row-open')].findIndex((e) => e.innerText.includes('hello there'))"));
    await page.until("document.querySelector('.ph-thread .user')");
    await page.until("document.querySelector('.ph-screen:not([hidden]) .ph-says')");
    must((await page.evaluate("document.querySelector('.ph-screen:not([hidden]) .ph-write textarea')?.value")) === "And later this.", "the words that waited are gone");
    await shot("16-back");
  });

  await step("nothing went wrong in the page, and it held to the rules of what it may say", async () => {
    must(!page.said.length, page.said.join("; "));
    const said = new Set(page.heard.map((m) => m.type));
    must(![...said].some((t) => /allow|yes|approve/.test(t)), [...said].join(" "));
    console.log(`     the page said: ${[...said].join(" ")}`);
  });
} catch (e) {
  // A step said it already.
  if (!failed++) console.log(e.message);
} finally {
  await page?.close().catch(() => {});
  spawnSync(program, ["phone", "off"], { cwd: work, env });
  for (const c of started) c.kill();
  rmSync(dir, { recursive: true, force: true });
}
console.log(failed ? "not well" : `all well; pictures in ${out}`);
process.exitCode = failed ? 1 : 0;

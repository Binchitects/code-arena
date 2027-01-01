// Pictures of every screen of the Android app, for eyes: the page over example lines (phone-shell.mjs `examples`), with a
// small shop's work in it. Nothing is measured, except that nothing on a screen may be wider than the phone and that every
// button is big enough for a finger: a screen where that is not so is named, and the run ends with 1.
//
//   cd web && npx vite build --mode android; cd ..
//   node scripts/ui/phone-shots.mjs [FOLDER] [--only NAME] [--looks dark,light,...]
//
// Looks: dark, light (360 x 740), large (Android's largest usual words, 1.3), huge (all it can, 2), wide (412 x 915), keyboard (360 x 420: what
// is left over the keyboard), turned (740 x 360). The Persian ones are screens of their own. What is real, over the engine and the program, is
// phone-real.mjs.
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { ROOT, examples, phone } from "./phone-shell.mjs";

const args = process.argv.slice(2);
const after = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined);
const out = args[0] && !args[0].startsWith("--") ? args[0] : join(ROOT, "target/ui/phone");
const only = after("--only");
const LOOKS = {
  dark: {},
  light: { dark: false },
  large: { font: 1.3 },
  "large-light": { font: 1.3, dark: false },
  huge: { font: 2 },
  wide: { width: 412, height: 915 },
  keyboard: { height: 420 },
  turned: { width: 740, height: 360 },
};
const looks = (after("--looks") ?? "dark,light,large,wide,keyboard,turned").split(",");
mkdirSync(out, { recursive: true });

// ---- the shop ----

const NOW = Date.now();
const [MIN, HOUR, DAY] = [60_000, 3_600_000, 86_400_000];
const today = (h, m) => new Date(new Date(NOW).setHours(h, m, 0, 0)).getTime();
const SHOP = "/home/sara/shop";
const row = (row, title, more = {}) => ({ row, kind: "chat", state: "idle", title, folder: SHOP, updated: NOW - HOUR, way: "computer", follow: true, write: true, ...more });
const rows = [
  row("s:basket", "Fix the basket's total", { state: "waiting", now: "Asks to run npm test", since: NOW - 4 * MIN, updated: NOW - 4 * MIN, ask: "turn:7", files: { count: 3, added: 41, removed: 7 }, cost: 0.42, cost_approx: true, open: "window" }),
  row("j:schedule:nightly:1", "nightly", { kind: "schedule", state: "failed", now: undefined, since: NOW - 9 * HOUR, updated: NOW - 9 * HOUR, first: "2 of 214 tests fail in checkout.test.ts" }),
  row("s:move", "Move the shop's pictures to the new storage and check that every old address still leads to one", { state: "working", now: "Runs node tools/move.mjs", since: NOW - 12 * MIN, updated: NOW - MIN }),
  row("j:task:readme", "Rewrite the README", { kind: "task", state: "working", now: "Reads docs/", since: NOW - 3 * MIN, updated: NOW - MIN }),
  row("j:loop:1", "Is the build green?", { kind: "loop", state: "working", now: "Next look in 6 min", since: NOW - 2 * HOUR, updated: NOW - MIN, folder: "/home/sara/api" }),
  row("s:search", "Search finds nothing with an accent", { state: "done", updated: NOW - 50 * MIN, first: "The words are now compared without their accents.", files: { count: 2, added: 18, removed: 4 }, cost: 0.11 }),
  row("s:fa", "جمع سبد خرید اشتباه است", { state: "done", updated: NOW - 70 * MIN, first: "کوپن دو بار کم می‌شد؛ حالا یک بار کم می‌شود.", files: { count: 1, added: 3, removed: 1 }, cost: 0.05 }),
  row("c:ideas", "Names for the summer sale", { folder: undefined, kind: "chat", way: "arena", updated: NOW - 2 * HOUR }),
  row("s:term", "Try the new payment page", { updated: NOW - 80 * MIN, state: "idle", open: "terminal", follow: false, write: false, why: "It is open in a terminal: it can be read here." }),
  ...Array.from({ length: 140 }, (_, i) => row(`s:old${i}`, ["Update the packages", "Why is the first page slow?", "Add a wish list", "Print the bill as PDF", "قیمت‌ها را به تومان نشان بده"][i % 5], { updated: NOW - DAY - i * 5 * HOUR, state: i % 7 === 3 ? "stopped" : "done", cost: 0.03 + (i % 9) / 50, folder: i % 3 ? SHOP : "/home/sara/api" })),
];
const APP = {
  type: "app_state", computer: { known: true, away: false, name: "SHOP-PC" }, arena: { known: true, away: false, name: "llm.example" },
  computers: [{ id: "a", name: "SHOP-PC", shown: true }], can: ["find", "follow", "send", "queue", "answer", "changes", "tasks", "new", "flows", "arena"], rights: ["look", "answer", "work"], while_working: "queue", version: "2.15.0",
};
const AWAY = { ...APP, top: "SHOP-PC is away since 14:02. Chats go through Arena.", computer: { known: true, away: true, since: today(14, 2), name: "SHOP-PC" }, can: [], rights: [] };
const BOTH = { ...AWAY, top: "SHOP-PC is away since 14:02. Arena does not answer either.", arena: { known: true, away: true, since: today(14, 2), name: "llm.example" } };

const user = (text, q, more = {}) => ({ role: "user", text, turn: q, q, ...more });
const says = (text, turn, more = {}) => ({ role: "assistant", text, turn, ...more });
const call = (id, name, subject, more = {}) => ({ id, name, subject, ok: true, status: "done", text: "", ms: 900, ...more });
const ANSWER = `The coupon was taken off **twice**: once for each line and once more from the sum.

1. \`total()\` now takes it off the sum alone.
2. A basket with nothing in it is 0, not -5.

\`\`\`ts
export function total(basket: Basket): number {
  const sum = basket.lines.reduce((n, l) => n + l.price * l.count, 0);
  return Math.max(0, sum - (basket.coupon?.value ?? 0));
}
\`\`\`

| Basket | Before | Now |
|---|---:|---:|
| two shirts, coupon 5 | 30 | 35 |
| empty, coupon 5 | -5 | 0 |

More on it is in [the shop's rules](https://example.org/rules).`;
const THREAD = [
  user("The total is wrong with a coupon. Two shirts at 20 and a coupon of 5 should be 35.", 4),
  says("I look at how it is added up.", 4, { tool_calls: [call("a", "read_file", "src/basket.ts"), call("b", "grep", "coupon"), call("c", "run_shell", "npm test", { ok: false, status: "failed", text: "Exit code 1\n\n  1) basket total with a coupon\n     expected 30 to equal 35", ms: 8123 }), call("d", "edit_file", "src/basket.ts", { text: "Changed.", diff: { path: "src/basket.ts", added: 2, removed: 1 }, by: { word: "you", words: "you, on Pixel 8" } }), call("e", "write_file", "src/basket.test.ts", { text: "Written.", diff: { path: "src/basket.test.ts", added: 24, removed: 0, created: true } })] }),
  says(ANSWER, 4, { ended: "done", usage: { ms: 41_000, model: "qwen3-coder" } }),
];
const FA = [
  user("جمع سبد خرید با کوپن اشتباه است. لطفاً `total()` را درست کن.", 1),
  says("کوپن **دو بار** کم می‌شد: یک بار از هر سطر و یک بار از جمع.\n\n1. تابع `total()` حالا کوپن را فقط از جمع کم می‌کند.\n2. سبد خالی صفر است، نه منفی پنج.\n\n```ts\nreturn Math.max(0, sum - coupon);\n```\n\nThe tests are green again.\n\n- همهٔ ۲۱۴ آزمون درست است\n- فایل `src/basket.ts` عوض شد", 1, { ended: "done", usage: { ms: 12_000, model: "qwen3-coder" } }),
];
const state = (row, messages, more = {}) => ({ type: "state", row, folder: SHOP, model: "qwen3-coder", mode: "ask", branch: "main", context: { used: 7400, size: 32_000 }, running: false, now: NOW, messages, queued: [], queue: {}, while_working: "queue", ...more });
const waits = [
  { id: 12, text: "Also check the empty basket.", later: true, after: true },
  { id: 13, text: "سپس نسخهٔ تازه را بساز.", later: true, after: true, again: true, phone: "Pixel 8" },
  { id: 14, text: "Then write down in CHANGES.md what was wrong, in two sentences a customer understands, and say since when it was so.", later: true, after: true },
];

/** The engine of these pictures: what it says to a line of the page's. `w`: what of the world is otherwise. */
function engine(w = {}) {
  const app = w.app ?? APP;
  const all = w.rows ?? (w.rest ? rows.map((r) => (r.row === "s:basket" ? { ...r, state: "done", now: undefined, ask: undefined } : r)) : rows);
  const part = (from) => ({ type: "phone_list", part: from ? "next" : "first", rows: all.slice(from, from + 100), ...(all.length > from + 100 ? { after: String(from + 100) } : {}), at: w.old ? today(14, 2) : NOW, ...(w.old ? { old: true } : {}) });
  return examples((m, say) => {
    if (w.on?.[m.type]) return w.on[m.type](m, say);
    switch (m.type) {
      case "page_ready": return [app, part(0)];
      case "phone_list": return part(Number(m.after ?? 0));
      case "phone_follow": return [{ type: "phone_follow", row: m.row, write: true }, ...(w.follow?.(m.row) ?? [state(m.row, m.row === "s:fa" ? FA : THREAD, { title: all.find((r) => r.row === m.row)?.title, earlier: 3, first_turn: 4 })])];
      case "phone_thread": return m.row === "new" ? [] : [{ type: "phone_thread", row: m.row, way: w.old ? "kept" : "computer", folder: SHOP, messages: m.before === "4" ? [user("Where is the total worked out?", 3), says("In `src/basket.ts`, in `total()`.", 3, { ended: "done" })] : THREAD, at: today(14, 2) }];
      case "phone_folders": return { type: "phone_folders", folders: [{ path: SHOP, name: "shop", model: "qwen3-coder", used: 9 }, { path: "/home/sara/api", name: "api", used: 8 }, { path: "/home/sara/work/customers/2026/a-long-name-of-a-folder", name: "a-long-name-of-a-folder", used: 7 }] };
      case "arena_models": return { type: "arena_models", models: [{ id: "qwen3-coder" }, { id: "qwen3", name: "Qwen 3" }, { id: "glm-5" }] };
      case "phone_flows": return { type: "phone_flows", flows: [
        { id: "schedule:nightly", kind: "schedule", name: "nightly", folder: SHOP, when: "every day at 03:00", next: today(27, 0), on: true, running: false, runs: [{ run: "3", state: "waiting", started: today(3, 0), row: "s:51d0aa02", ask: "run:nightly:3:1" }, { run: "2", state: "failed", started: today(3, 0) - DAY, ended: 1, row: "s:n2" }, { run: "1", state: "ok", started: today(3, 0) - 2 * DAY, ended: 1, row: "s:n1" }] },
        { id: "schedule:links", kind: "schedule", name: "Look for dead links", folder: "/home/sara/api", when: "Mondays at 08:00", on: false, running: true, runs: [{ run: "1", state: "running", started: NOW - 2 * MIN }] },
        { id: "arena:12", kind: "arena", name: "Weekly report", on: true, running: false, next: NOW + 2 * DAY, runs: [{ run: "1", state: "done", started: NOW - 5 * DAY }] },
      ] };
      case "phone_log": return { type: "phone_log", id: m.id, run: m.run, text: "Runs the tests of shop.\n\nnpm test\n\n  214 passing\n  0 failing\n\nAll 214 tests pass.\n", at: 90, cut: false, ended: true };
      case "phone_changes": return { type: "phone_changes", row: m.row, files: [{ path: "src/basket.ts", added: 2, removed: 1 }, { path: "src/basket.test.ts", added: 24, removed: 0, created: true }, { path: "src/pages/checkout/total/summary-of-the-basket.component.ts", added: 15, removed: 6 }, { path: "src/total.ts", added: 0, removed: 0, from: "src/sum.ts" }] };
      case "phone_change": return { type: "phone_change", row: m.row, path: m.path, added: 2, removed: 1, next: 400, lines: [[" ", 9, 9, "export function total(basket: Basket): number {"], [" ", 10, 10, "  let sum = 0;"], ["-", 11, 0, "  for (const l of basket.lines) sum += l.price * l.count - (basket.coupon?.value ?? 0);"], ["+", 0, 11, "  for (const l of basket.lines) sum += l.price * l.count;"], ["+", 0, 12, "  sum = Math.max(0, sum - (basket.coupon?.value ?? 0)); // کوپن فقط یک بار"], [" ", 12, 13, "  return sum;"], [" ", 13, 14, "}"], ["…", 0, 0, ""], [" ", 40, 41, "export const empty: Basket = { lines: [] };"]] };
      case "phone_find": return { type: "phone_find", words: m.words, way: "computer", after: "m20", hits: [{ row: "s:basket", title: "Fix the basket's total", folder: SHOP, before: "5", text: "…The coupon was taken off twice: once for each line and once more from the sum…", at: NOW - 4 * MIN }, { row: "s:old3", title: "Print the bill as PDF", folder: "/home/sara/api", before: "2", text: "…and the name of the coupon stands under the total…", at: NOW - 3 * DAY }] };
      case "agent_tasks": return { type: "agent_tasks", row: m.row, items: [{ id: "you-1", title: "Look for dead code", status: "working", now: "Reads src/pages", edits: false }, { id: "you-0", title: "Rewrite the README", status: "done", ms: 184_000, edits: true }] };
      case "agent_task": return { type: "agent_task", row: m.row, id: m.id, title: "Look for dead code", status: "done", prompt: "Look for dead code in src/.", work: ["Reads src/", "Looks for total("], report: "Two functions are **never called**:\n\n- `oldTotal` in `src/basket.ts`\n- `trim` in `src/words.ts`" };
      case "jobs": return { type: "jobs", row: m.row, items: [{ id: "shell:4", kind: "shell", title: "npm run dev", state: "running", started_ms: NOW - 20 * MIN }] };
      case "loops": return { type: "loops", row: m.row, items: [{ id: 1, every_words: "every 10 minutes", prompt: "Is the build green?", runs: 4 }] };
      case "arena_new": case "phone_new": return { type: m.type, key: m.key, row: "s:basket" };
      default: return undefined;
    }
  });
}

const running = (row, messages, more) => state(row, messages, { running: true, turn_started_at: NOW - 12 * MIN, ...more });
const half = [user("Move the shop's pictures to the new storage.", 1)];
const ASKS = [{ type: "tool_waiting", row: "s:basket", id: "x", name: "run_shell", subject: "npm test -- --grep \"basket\"" }, { type: "phone_ask", row: "s:basket", id: "turn:7", tool: "run_shell", subject: "npm test -- --grep \"basket\"", title: "Run a command?" }];
const QUESTION = { type: "question", row: "s:basket", id: 3, questions: [{ header: "Coupon", question: "Which one is taken off first?", options: [{ label: "The coupon", description: "As the shop does today" }, { label: "The member's discount", description: "Cheaper for members, by some cents" }, { label: "Whatever is more" }], multi: false }] };
const TASKS = { type: "tasks", row: "s:move", plan: { title: "Move the pictures", steps: [{ number: 1, title: "Count what is there", status: "done" }, { number: 2, title: "Copy them, and compare", status: "working" }, { number: 3, title: "Change the addresses", status: "todo" }] }, goal: { text: "Every old address leads to its picture", status: "working", turns: 2 } };
const chat = (row) => `#chat/${encodeURIComponent(row)}`;
const arena = (more) => (row) => [state(row, [user("Give me five names for the summer sale.", 1), says("1. Sun Days\n2. The Long Evening\n3. Light Things\n4. Half the Heat\n5. Barefoot Week", 1, { ended: "done" }), ...(more.messages ?? [])], { title: "Names for the summer sale", folder: undefined, branch: undefined, context: undefined, mode: "chat", model: "qwen3", ...more.state }), { type: "arena_state", row, state: "idle", model: "qwen3", write: true, ...more.arena }];

/** What a file or a page the model read may have told it to write. */
const HOSTILE = `<script>window.__bad = 4</script>
<img src=x onerror="window.__bad = 5"><iframe srcdoc="<script>parent.__bad = 6</script>"></iframe>

[a link](javascript:window.__bad=7) [another](data:text/html,<script>window.__bad=8</script>) ![a picture](https://example.org/x.png)

<svg onload="window.__bad = 9"><a href="javascript:window.__bad=10">x</a></svg>

$\\href{javascript:window.__bad=11}{x}$

the end of it`;

// ---- the screens ----

const type = (words, box = ".ph-write textarea") => async (p) => {
  await p.tap(box);
  await p.type(words);
};
/** Capitals may be the look's alone. */
const has = (text) => `document.body.innerText.toLowerCase().includes(${JSON.stringify(text.toLowerCase())})`;
/** A finger draws the thread down until what was before is there: a thread that is only put somewhere by a script was
 * not moved by anybody, and may go back to its end. */
async function up(p, there) {
  const [w, h] = await p.evaluate("[innerWidth, innerHeight]");
  for (let i = 0; i < 20 && !(await p.evaluate(there)); i++) {
    await p.swipe([w / 2, h * 0.3], [w / 2, h * 0.62], 6);
    await p.until(`${there} || !document.querySelector('.ph-thread button:disabled')`);
  }
  await p.until(there);
}
export const SCREENS = {
  first: { w: { app: { type: "app_state", computer: { known: false }, arena: { known: false }, can: [], rights: [], version: "2.15.0" }, rows: [] } },
  work: {},
  "work-down": { do: (p) => p.evaluate("document.querySelector('.ph-scroll').scrollTop = 9999") },
  "work-empty": { w: { rows: rows.slice(12) } },
  "work-away": { w: { app: AWAY, old: true, rows: rows.map((r) => ({ ...r, way: r.row[0] === "s" ? "arena" : "kept", follow: false, ask: undefined })) } },
  "work-both-away": { w: { app: BOTH, old: true, rows: rows.map((r) => ({ ...r, way: "kept", follow: false, ask: undefined })) } },
  "work-arena-away": { w: { app: { ...APP, top: "Arena is away since 14:02.", arena: { known: true, away: true, since: today(14, 2), name: "llm.example" } }, rows: rows.map((r) => (r.way === "arena" ? { ...r, way: "kept", follow: false, write: false } : r)) }, until: has("Arena is away since 14:02") },
  "work-away-key-refused": { w: { app: { ...AWAY, top: "SHOP-PC is away since 14:02. Arena does not take this phone's key any more. Sign in again.", arena: { known: true, refused: true, name: "llm.example" } }, old: true, rows: rows.map((r) => ({ ...r, way: "kept", follow: false, ask: undefined })) }, until: has("Sign in") },
  "work-key-refused": { w: { app: { ...APP, top: "Arena does not take this phone's key any more. Sign in again.", arena: { known: true, refused: true } } } },
  "work-arena-only": { w: { app: { ...APP, computer: { known: false }, computers: [], can: [], rights: [] }, rows: rows.filter((r) => r.way === "arena") } },
  "work-two-computers": { w: { app: { ...APP, computers: [{ id: "a", name: "SHOP-PC", shown: true }, { id: "b", name: "Sara's notebook" }], newer: "2.16.0" }, rows: rows.slice(2, 5) } },
  history: { at: "#history" },
  "history-far": { at: "#history", do: async (p) => { for (let i = 0; i < 6; i++) { await p.evaluate("document.querySelector('.ph-screen:not([hidden]) .ph-scroll').scrollBy(0, 2500)"); await p.until("document.querySelectorAll('.ph-row').length > 10"); } } },
  search: { at: "#search", do: async (p) => { await type("coupon", ".ph-search input")(p); await p.until("document.querySelector('.ph-hit')"); } },
  "search-empty": { at: "#search" },
  "search-not": { at: "#search", w: { on: { phone_find: (m) => ({ type: "app_note", of: m.type, text: "Code Arena on SHOP-PC cannot do this yet." }) } }, do: async (p) => { await type("coupon", ".ph-search input")(p); await p.until(has("cannot do this yet")); } },
  new: { at: "#new", until: has("shop") },
  "new-task": { at: "#new", do: async (p) => { await p.tap(".ph-choice button", 1); await type("Look for pages that nobody links to, and list them.")(p); } },
  "new-arena": { at: "#new", w: { app: AWAY } },
  "new-too-long": { at: "#new", do: async (p) => { await p.tap(".ph-write textarea"); await p.type("Read this log. ".repeat(5000)); await p.until(has("Too long to send")); } },
  folders: { at: "#folders", until: has("a-long-name") },
  models: { at: "#models/new", until: has("Qwen 3") },
  chat: { w: { rest: true }, at: chat("s:basket"), until: has("More on it is in") },
  "chat-up": { w: { rest: true }, at: chat("s:basket"), do: async (p) => { await p.until("document.querySelector('.tools-line')"); await up(p, has("Where is the total")); await p.evaluate("document.querySelector('.tools-line').scrollIntoView()"); await p.tap(".tools-line"); await p.until("document.querySelector('.ph-call')"); await p.evaluate("document.querySelector('.tools-line').scrollIntoView()"); } },
  "chat-link": { w: { rest: true }, at: chat("s:basket"), do: async (p) => { await p.until("document.querySelector('.prose a')"); await p.evaluate("document.querySelector('.prose a').click()"); await p.until("document.querySelector('.ph-leads')"); } },
  "chat-persian": { at: chat("s:fa"), until: has("کوپن"), do: type("آزمون‌ها را هم اجرا کن") },
  "chat-hostile": { at: chat("s:basket"), w: { rest: true, follow: (row) => [state(row, [user(`<script>window.__bad = 1</script><img src=x onerror="window.__bad = 2">`, 1), says(HOSTILE, 1, { ended: "done", tool_calls: [call("<b>x</b>", "run_shell", "<img src=x onerror=window.__bad=3>")] })])] }, until: has("the end of it"), do: async (p) => { await p.evaluate("document.querySelectorAll('.prose a').forEach((a) => a.click())"); if (await p.evaluate("window.__bad !== undefined || !!document.querySelector('.ph :is(script, img, iframe, object, embed, form[action], svg a)') || [...document.querySelectorAll('.ph a')].some((a) => !/^(https?|mailto):/.test(a.href))")) throw new Error("a chat's text became more than text"); } },
  "chat-running": { at: chat("s:move"), w: { follow: (row) => [running(row, half), { type: "text", row, delta: "There are 1 204 pictures. I copy them first, and compare each with the old one before any address is changed." }, { type: "tool_start", row, id: "t1", name: "run_shell", subject: "node tools/move.mjs --dry-run" }] }, until: has("Running node") },
  "chat-running-words": { at: chat("s:move"), w: { follow: (row) => [running(row, half), { type: "text", row, delta: "There are 1 204 pictures." }] }, do: type("Leave the ones of 2019 where they are") },
  "chat-queue": { at: chat("s:move"), w: { follow: (row) => [running(row, half, { queued: waits, queue: { waits: "goal", says: "Waits for the goal's end" } })] }, do: async (p) => { await p.tap(".ph-queue-open"); await p.tap(".ph-wait", 1); } },
  "chat-queue-held": { at: chat("s:move"), w: { follow: (row) => [state(row, [...half, says("I had copied 300 of them.", 1, { ended: "stopped" })], { queued: waits, queue: { held: "stopped", says: "Held: the turn was stopped" } })] }, until: has("Continue") },
  "chat-asks": { at: chat("s:basket"), w: { follow: (row) => [running(row, THREAD.slice(0, 1)), { type: "text", row, delta: "I changed how the coupon is taken off. Now I run the tests for it." }, ...ASKS] }, until: has("Open the question") },
  "chat-asked": { at: chat("s:basket"), w: { follow: (row) => [running(row, THREAD.slice(0, 1)), ...ASKS, { type: "answered", row, id: "turn:7", answer: "no" }, { type: "tool_end", row, id: "x", name: "run_shell", subject: "npm test", ok: false, status: "denied" }, { type: "text", row, delta: "Then I leave the tests to you." }] }, until: has("Not allowed") },
  "chat-question": { at: chat("s:basket"), w: { follow: (row) => [running(row, THREAD.slice(0, 1)), QUESTION] }, do: async (p) => p.tap(".question-option", 1) },
  "chat-lost": { at: chat("s:move"), w: { follow: (row) => [running(row, half), { type: "text", row, delta: "There are 1 204 pictures. I copy them first" }] }, do: async (p) => { await p.until(has("I copy them first")); p.engine.say(AWAY, { type: "phone_list", part: "change", rows: [{ ...rows[2], way: "arena" }], at: NOW }); await p.until(has("goes on there")); } },
  "chat-kept": { at: chat("s:basket"), w: { app: BOTH, old: true, rows: rows.map((r) => ({ ...r, way: "kept", follow: false })) }, until: has("Kept on this phone") },
  "chat-terminal": { at: chat("s:term"), until: has("open in a terminal") },
  "chat-yolo-queue": { at: chat("s:basket"), w: { rest: true, follow: (row) => [state(row, THREAD, { mode: "yolo", queued: [{ ...waits[0], phone: "Pixel 8" }, waits[2]], queue: { held: "yolo", says: "Held: nothing from a phone begins in yolo mode" } })] }, do: async (p) => { await p.until(has("2 messages wait")); await p.tap(".ph-queue-open"); await p.until(has("From SHOP-PC")); } },
  "chat-yolo": { at: chat("s:basket"), w: { rest: true, follow: (row) => [state(row, THREAD, { mode: "yolo" })] }, until: has("without asking") },
  "chat-refused": { at: chat("s:basket"), w: { rest: true, on: { phone_send: (m) => ({ type: "refused", row: m.row, of: m.type, key: m.key, reason: "Words that begin with / or ! are for the computer. Do that on SHOP-PC." }) } }, do: async (p) => { await type("/mode plan")(p); await p.tap(".ph-ways .primary"); await p.until(has("are for the computer")); } },
  arena: { at: chat("c:ideas"), w: { follow: arena({}) }, until: has("Barefoot") },
  "arena-synced": { at: chat("s:search"), w: { app: AWAY, rows: rows.map((r) => ({ ...r, way: r.row[0] === "s" ? "arena" : "kept" })), follow: (row) => [state(row, THREAD, { mode: "chat", title: "Search finds nothing with an accent" }), { type: "arena_state", row, state: "idle", model: "qwen3-coder", write: true }] }, until: has("Through Arena") },
  "arena-cut": { at: chat("c:ideas"), w: { follow: arena({ messages: [user("And five for winter?", 2), says("1. The Quiet Weeks\n2. Wool and Light\n3. Before the", 2, { ended: "interrupted", error: "The answer was cut off." })], arena: { state: "cut", text: "The answer was cut off.", write: false, again: true, keep: true } }) }, until: has("Keep this part") },
  "arena-held": { at: chat("s:search"), w: { app: AWAY, rows: rows.map((r) => ({ ...r, way: r.row[0] === "s" ? "arena" : "kept" })), follow: (row) => [state(row, THREAD, { mode: "chat" }), { type: "arena_state", row, state: "held", by: "SHOP-PC", text: "SHOP-PC works in this chat.", write: false }] }, until: has("works in this chat") },
  "arena-no-credit": { at: chat("c:ideas"), w: { follow: arena({ messages: [user("And five for winter?", 2)], arena: { state: "cut", text: "Your credit in Arena is used up. Ask an admin of it, or wait for the next month.", write: true, again: true } }) }, until: has("credit") },
  "arena-not-sent": { at: chat("c:ideas"), w: { follow: arena({ messages: [], state: { queued: [{ id: 1, text: "And five for winter?", after: true, later: true, again: true }], queue: {} }, arena: { state: "not_sent", text: "Your question was not sent.", write: true, again: true } }) }, until: has("not sent") },
  about: { at: "#about/s%3Amove", w: { follow: (row) => [running(row, half), TASKS] }, until: has("Loops") },
  task: { at: "#task/s%3Amove/you-1", until: has("never called") },
  changes: { at: "#changes/s%3Abasket", until: has("summary-of") },
  change: { at: "#change/s%3Abasket/src%2Fbasket.ts", until: has("Math.max") },
  schedules: { at: "#schedules", do: (p) => p.tap(".ph-fold") },
  log: { at: "#log/schedule%3Anightly/3", until: has("All 214") },
  note: { do: async (p) => { await p.until("document.querySelector('.ph-row')"); p.engine.say({ type: "app_note", text: "SHOP-PC does not allow this phone to do that. It can be changed there." }); await p.until("document.querySelector('.ph-notes button')"); } },
};

// ---- the run ----

/** What an eye may miss: something wider than the phone, words cut at their side or at their beginning, a button too small for a
 * finger. */
const CHECK = `(() => {
  const bad = []; const w = innerWidth;
  const shown = (e) => e.checkVisibility({ visibilityProperty: true }) && !e.closest("[hidden]");
  const inside = (e) => { for (let p = e.parentElement; p; p = p.parentElement) { const o = getComputedStyle(p).overflowX; if (p.matches("pre, .md-table, .md-code, .ph-computers") && o !== "visible") return true; } return false; };
  if (document.documentElement.scrollWidth > w) bad.push("the page is wider than the phone");
  for (const e of document.querySelectorAll(".ph *")) {
    if (!shown(e) || e.closest("svg")) continue;
    const r = e.getBoundingClientRect();
    if (!r.width) continue;
    if ((r.right > w + 1 || r.left < -1) && !inside(e)) bad.push("over the edge: " + e.tagName + "." + e.className + " " + Math.round(r.left) + ".." + Math.round(r.right));
    if (e.matches("button, input:not([type=checkbox]):not([type=radio]), select, textarea, .question-option, .ph-check") && !e.matches(".prose *, .user .link") && (r.height < 43.5 || r.width < 43.5)) bad.push("small: " + e.tagName + "." + e.className + " " + Math.round(r.width) + "x" + Math.round(r.height) + " " + e.innerText.slice(0, 20));
    if (e.matches("textarea, input:not([type=checkbox]):not([type=radio])") && parseFloat(getComputedStyle(e).fontSize) < 16) bad.push("words under 16px: " + e.className);
    // One line that ends in dots: what is left out is its end, in whichever direction its words run.
    const cs = getComputedStyle(e);
    const first = !e.matches(".sr") && cs.textOverflow === "ellipsis" && cs.whiteSpace === "nowrap" && e.scrollWidth > e.clientWidth + 1 ? document.createTreeWalker(e, NodeFilter.SHOW_TEXT).nextNode() : null;
    if (first && first.data.length) {
      const sign = document.createRange(); sign.setStart(first, 0); sign.setEnd(first, 1);
      const c = sign.getBoundingClientRect();
      if (c.width && (c.right > r.right + 1 || c.left < r.left - 1)) bad.push("cut at its beginning: " + e.tagName + "." + e.className + " " + e.innerText.slice(0, 20));
    }
  }
  return [...new Set(bad)];
})()`;

let wrong = 0;
const jobs = looks.flatMap((look) => Object.keys(SCREENS).filter((n) => !only || only.split(",").includes(n)).map((name) => [name, look]));
async function one([name, look]) {
  const s = SCREENS[name];
  const p = await phone(engine(s.w), { hash: s.at ?? "", ...LOOKS[look] });
  try {
    if (s.until) await p.until(s.until);
    else await p.until("document.querySelector('.ph-row, .ph-first h1, .ph-nothing, .ph-section, .ph-new, .ph-item')");
    if (s.do) await s.do(p);
    // A chat stands at its end once its height is known.
    await new Promise((f) => setTimeout(f, 250));
    await p.shot(join(out, `${name}-${look}.png`));
    for (const b of [...(await p.evaluate(CHECK)), ...p.said]) (wrong++, console.log(`${name}-${look}: ${b}`));
  } catch (e) {
    wrong++;
    console.log(`${name}-${look}: ${e.message}`);
    await p.shot(join(out, `${name}-${look}-WRONG.png`)).catch(() => {});
  }
  await p.close();
}
await Promise.all(Array.from({ length: 6 }, async () => { for (let j; (j = jobs.shift()); ) await one(j); }));

const names = Object.keys(SCREENS);
writeFileSync(join(out, "index.html"), `<!doctype html><meta charset="utf-8"><title>The app's screens</title><style>body{font:14px sans-serif;margin:16px;background:#777}img{width:240px;margin:4px;vertical-align:top}h2{margin:16px 0 4px}</style>${names.map((n) => `<h2>${n}</h2>${looks.map((l) => `<img src="${n}-${l}.png" title="${l}">`).join("")}`).join("")}`);
console.log(wrong ? `${wrong} things to look at` : "nothing is cut and every button has its size", `in ${out}`);
process.exitCode = wrong ? 1 : 0;

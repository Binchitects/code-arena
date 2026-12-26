// Drives the IDE's page in a headless Chrome of its own (a profile that is deleted after), for pictures and checks:
// Chrome's own debugging protocol over Node's WebSocket, no package. Used by scripts/ui/pair.sh.
//
//   import { open } from "./page.mjs";
//   const page = await open(url, { width: 1280, height: 800, dark: true });
//   await page.until("document.querySelector('.box textarea')");   // waits until it is true
//   await page.click(".tree button"); await page.type("text"); await page.key("Enter", ["Control"]);
//   await page.shot("a.png"); await page.close();
//
// `touch: true` is a phone's browser: fingers instead of a mouse (`tap`, `swipe`), its own bars over the page, and two
// pixels a point. `before` runs in the page ahead of its own scripts; `hears` are functions the page can call.
import { spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const MODIFIERS = { Alt: 1, Control: 2, Meta: 4, Shift: 8 };
const CODES = { Enter: 13, Escape: 27, Tab: 9, ArrowDown: 40, ArrowUp: 38, ArrowLeft: 37, ArrowRight: 39, Home: 36, End: 35 };

export async function open(url, { width = 1280, height = 800, dark = true, contrast = false, reduce = false, touch = false, watched = false, shown = false, before = "", hears = {}, chrome = process.env.CHROME ?? "google-chrome" } = {}) {
  const profile = mkdtempSync(join(tmpdir(), "arena-page-"));
  const child = spawn(chrome, [...(shown ? [] : ["--headless=new"]), "--no-sandbox", "--disable-gpu", "--no-first-run", "--hide-scrollbars=false", "--remote-debugging-port=0", `--user-data-dir=${profile}`, `--window-size=${width},${height}`, "about:blank"], { stdio: "ignore" });
  // A run that ends in the middle leaves no browser behind.
  const kill = () => child.kill();
  process.once("exit", kill);
  const portFile = join(profile, "DevToolsActivePort");
  for (let i = 0; !existsSync(portFile) && i < 200; i++) await sleep(50);
  const port = readFileSync(portFile, "utf8").split("\n")[0];
  const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
  const ws = new WebSocket(targets.find((t) => t.type === "page").webSocketDebuggerUrl);
  await new Promise((ok, no) => ((ws.onopen = ok), (ws.onerror = no)));
  let id = 0;
  const waiting = new Map();
  const said = [];
  const loads = [];
  let paused = () => {};
  ws.onmessage = (e) => {
    const m = JSON.parse(e.data);
    if (m.id) {
      const [ok, no] = waiting.get(m.id) ?? [() => {}, () => {}];
      waiting.delete(m.id);
      m.error ? no(new Error(m.error.message)) : ok(m.result);
    } else if (m.method === "Debugger.paused") paused(m.params.callFrames);
    else if (m.method === "Runtime.exceptionThrown") said.push(m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text);
    else if (m.method === "Runtime.consoleAPICalled" && m.params.type === "error") said.push(m.params.args.map((a) => a.value ?? a.description).join(" "));
    else if (m.method === "Log.entryAdded" && m.params.entry.level === "error") said.push(`${m.params.entry.text} ${m.params.entry.url ?? ""}`);
    else if (m.method === "Network.responseReceived") loads.push(m.params.response.url);
    else if (m.method === "Runtime.bindingCalled") hears[m.params.name]?.(m.params.payload);
  };
  const cdp = (method, params = {}) => new Promise((ok, no) => (waiting.set(++id, [ok, no]), ws.send(JSON.stringify({ id, method, params }))));
  await cdp("Page.enable");
  await cdp("Runtime.enable");
  await cdp("Log.enable");
  await cdp("Network.enable");
  const seen = (v) => cdp("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: v.dark ? "dark" : "light" }, { name: "prefers-contrast", value: v.contrast ? "more" : "no-preference" }, { name: "prefers-reduced-motion", value: v.reduce ? "reduce" : "no-preference" }] });
  await seen({ dark, contrast, reduce });
  const sized = (width, height) => cdp("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: touch ? 2 : 1, mobile: touch });
  await sized(width, height);
  if (touch) await cdp("Emulation.setTouchEmulationEnabled", { enabled: true, maxTouchPoints: 5 });
  for (const name of Object.keys(hears)) await cdp("Runtime.addBinding", { name });
  if (before) await cdp("Page.addScriptToEvaluateOnNewDocument", { source: before });
  await cdp("Page.navigate", { url });
  // `watched`: a page that is caught in its own script, and answers nothing, says where, instead of a run that never ends.
  // Asked for: with a debugger there a page may be slower.
  if (watched) await cdp("Debugger.enable");
  const caught = async () => {
    const at = new Promise((ok) => (paused = ok));
    void cdp("Debugger.pause").catch(() => {});
    const frames = await Promise.race([at, sleep(5000).then(() => [])]);
    void cdp("Debugger.resume").catch(() => {});
    if (!frames.length) return "the page does not answer: what it was asked for does not come";
    return `the page does not answer; its script is at ${frames.slice(0, 12).map((f) => `${f.functionName || "?"}:${f.location.lineNumber + 1}:${f.location.columnNumber}`).join(" < ")}`;
  };
  const evaluate = async (expression) => {
    let [late, stuck] = [];
    if (!watched) stuck = new Promise(() => {});
    else stuck = new Promise((_, no) => (late = setTimeout(() => void caught().then((where) => no(new Error(where))), 45_000)));
    const r = await Promise.race([cdp("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true }), stuck]).finally(() => clearTimeout(late));
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result.value;
  };
  const mouse = (type, x, y, more = {}) => cdp("Input.dispatchMouseEvent", { type, x, y, ...more });
  const page = {
    said,
    loads,
    /** A processor so many times slower, as a phone is. */
    slower: (rate) => cdp("Emulation.setCPUThrottlingRate", { rate }),
    evaluate,
    seen,
    resize: sized,
    async until(expression, most = 20_000) {
      for (let t = 0; t < most; t += 50) {
        if (await evaluate(`!!(${expression})`).catch((e) => {
          if (e.message.startsWith("the page does not answer")) throw e;
          return false;
        })) return;
        await sleep(50);
      }
      throw new Error(`not so after ${most} ms: ${expression}\n${said.join("\n")}`);
    },
    async click(selector, nth = 0) {
      await page.until(`document.querySelectorAll(${JSON.stringify(selector)})[${nth}]`);
      const [x, y] = await evaluate(`(() => { const e = document.querySelectorAll(${JSON.stringify(selector)})[${nth}]; e.scrollIntoView({ block: "nearest" }); const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
      await mouse("mouseMoved", x, y);
      await mouse("mousePressed", x, y, { button: "left", clickCount: 1 });
      await mouse("mouseReleased", x, y, { button: "left", clickCount: 1 });
    },
    move: (x, y) => mouse("mouseMoved", x, y),
    /** A finger on the middle of an element, as a person puts it: what lies over it is what is touched. */
    async tap(selector, nth = 0) {
      await page.until(`document.querySelectorAll(${JSON.stringify(selector)})[${nth}]`);
      const [x, y] = await evaluate(`(() => { const e = document.querySelectorAll(${JSON.stringify(selector)})[${nth}]; const h = innerHeight; const r = e.getBoundingClientRect(); if (r.top < 0 || r.bottom > h) e.scrollIntoView({ block: "center" }); const q = e.getBoundingClientRect(); return [q.x + q.width / 2, q.y + q.height / 2]; })()`);
      await cdp("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
      await cdp("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    },
    /** A finger drawn from one place to another, in some steps. */
    async swipe([x, y], [toX, toY], steps = 12, hold = false) {
      await cdp("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
      for (let i = 1; i <= steps; i++) {
        await cdp("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: x + ((toX - x) * i) / steps, y: y + ((toY - y) * i) / steps }] });
        await sleep(16);
      }
      if (!hold) await cdp("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    },
    release: () => cdp("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] }),
    back: () => evaluate("history.back()"),
    reload: () => cdp("Page.reload"),
    type: (text) => cdp("Input.insertText", { text }),
    async key(key, held = []) {
      const modifiers = held.reduce((n, k) => n | MODIFIERS[k], 0);
      const one = key.length === 1;
      const code = one ? (/[a-z]/i.test(key) ? `Key${key.toUpperCase()}` : key === "`" ? "Backquote" : key) : key;
      const windowsVirtualKeyCode = CODES[key] ?? (key === "`" ? 192 : key.toUpperCase().charCodeAt(0));
      const more = { key, code, modifiers, windowsVirtualKeyCode };
      await cdp("Input.dispatchKeyEvent", { type: key === "Enter" ? "keyDown" : "rawKeyDown", ...(key === "Enter" ? { text: "\r" } : {}), ...more });
      await cdp("Input.dispatchKeyEvent", { type: "keyUp", ...more });
    },
    /** A picture once what moves in has arrived (what is far from the screen never does), the fonts are there and two frames were drawn. */
    async shot(file) {
      await evaluate("Promise.race([new Promise((r) => setTimeout(r, 2000)), Promise.all(document.getAnimations().filter((a) => a.effect.getComputedTiming().endTime !== Infinity).map((a) => a.finished.catch(() => 0)))]).then(() => document.fonts.ready).then(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(() => r(1)))))");
      const { data } = await cdp("Page.captureScreenshot", { format: "png" });
      writeFileSync(file, Buffer.from(data, "base64"));
    },
    async close() {
      const gone = new Promise((r) => child.once("exit", r));
      ws.send(JSON.stringify({ id: ++id, method: "Browser.close" }));
      await gone;
      process.off("exit", kill);
      // Its last helpers may still write there for a moment.
      for (let i = 0; i < 40 && existsSync(profile); i++) {
        try {
          rmSync(profile, { recursive: true, force: true });
        } catch {
          await sleep(100);
        }
      }
    },
  };
  return page;
}

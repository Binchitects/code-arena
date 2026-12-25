// The page's half of scripts/ui/pair.sh: node pair-page.mjs URL FOLDER SETTINGS.JSON
import { readFileSync, writeFileSync } from "node:fs";
import { open } from "./page.mjs";

const [url, out, settings] = process.argv.slice(2);
const page = await open(url);
try {
  const shot = (name) => page.shot(`${out}/${name}-page.png`);
  const shown = (selector, text) => page.until(`[...document.querySelectorAll(${JSON.stringify(selector)})].some((e) => e.textContent.includes(${JSON.stringify(text)}))`);
  const still = () => page.until("!document.querySelector('.working, .spinner')", 60_000);
  const say = async (text) => {
    await page.click(".box textarea");
    await page.type(text);
    await page.key("Enter");
  };
  await page.until("document.querySelector('.first-cards') && document.querySelector('.empty-editor') && document.querySelector('.tree-row')");
  await shot("empty");
  // The light theme, by the settings file as the window's half does it, and back.
  const was = readFileSync(settings, "utf8");
  writeFileSync(settings, JSON.stringify({ ...JSON.parse(was), "workbench.colorTheme": "Code Arena Light", "window.autoDetectColorScheme": false }));
  await page.until("document.documentElement.dataset.themeKind === 'light'");
  await shot("light");
  writeFileSync(settings, was);
  await page.until("document.documentElement.dataset.themeKind === 'dark'");
  await page.key("k", ["Control"]);
  await page.key("t", ["Control"]);
  await shown(".quick-list button", "Nord");
  await shot("themes");
  await page.key("Escape");
  await page.key("p", ["Control"]);
  await page.until("document.querySelector('.quick input')");
  await page.type("main.rs");
  await shown(".quick-list button", "main.rs");
  await page.key("Enter");
  await shown(".view-lines", "println");
  await shot("file");
  await page.key("F", ["Control", "Shift"]);
  await page.until("document.querySelector('.search-form input')");
  await page.click(".search-form input");
  await page.type("total");
  await page.key("Enter");
  await shown(".hit", "total");
  await shot("search");
  await say("hello there");
  await page.until("document.querySelector('.assistant pre')");
  await still();
  await shot("chat");
  await say("please run it");
  await page.until("document.querySelector('.card.ask')");
  await shot("ask");
  // The turn of six steps, with nothing that waits for a yes.
  await page.evaluate("[...document.querySelectorAll('.card.ask button')].find((b) => b.textContent === 'Deny').click()");
  await still();
  await page.evaluate("(() => { const s = document.querySelector('footer.status select[aria-label=Mode], footer.status .pick select'); s.value = 'yolo'; s.dispatchEvent(new Event('change', { bubbles: true })); })()");
  await say("a mixed turn");
  await shown(".assistant", "one check failed");
  await still();
  await shot("calls");
  if (page.said.length) console.error(page.said.join("\n"));
} finally {
  await page.close();
}

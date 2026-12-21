// A fake VS Code webview host for looking at the chat page without VS Code: `node web/scripts/vscode-preview/build.mjs
// [THEMES_DIR]` (after `cd web && npx vite build --mode vscode --outDir dist-vscode`) writes dist-vscode/preview.html, the
// built page with host.js and scenes.js loaded before it and the six VS Code themes resolved into themes.js. Serve
// dist-vscode with any static server and open /preview.html?theme=2026-dark&scene=chat (see host.js for the options).
// Developer tool only: it is not part of the extension or of the page, and it reads no settings or credentials.
import { copyFileSync, existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const web = resolve(here, "../..");
const out = join(web, "dist-vscode");
const themes = resolve(process.argv[2] ?? "/usr/share/code/resources/app/extensions/theme-defaults/themes");
const NAMES = ["2026-dark", "2026-light", "dark_modern", "light_modern", "hc_black", "hc_light"];

/** A theme file's colours with its `include` chain resolved (the including file wins). The files are plain JSON. */
function colours(file, seen = new Set()) {
  if (seen.has(file)) return {};
  seen.add(file);
  const j = JSON.parse(readFileSync(join(themes, file), "utf8"));
  const base = j.include ? colours(join(dirname(file), j.include), seen) : {};
  return { ...base, ...(j.colors ?? {}) };
}
if (!existsSync(join(out, "index.html"))) throw new Error("build the page first: cd web && npx vite build --mode vscode --outDir dist-vscode");
const all = {};
for (const n of NAMES) all[n] = { colors: colours(`${n}.json`) };
writeFileSync(join(out, "themes.js"), `window.__themes = ${JSON.stringify(all)};\n`);
for (const f of ["host.js", "scenes.js"]) copyFileSync(join(here, f), join(out, f));
const page = readFileSync(join(out, "index.html"), "utf8");
const tags = `<script src="./themes.js"></script><script src="./scenes.js"></script><script src="./host.js"></script>`;
writeFileSync(join(out, "preview.html"), page.replace("</head>", `${tags}</head>`));
console.log(`preview.html written for ${NAMES.length} themes`);

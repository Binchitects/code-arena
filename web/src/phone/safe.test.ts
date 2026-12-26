// What the app's page is made of, read from its own source: nothing of it keeps anything in the browser's storage (off in
// the app), makes elements or script out of a text, loads from anywhere, or says a yes.
import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const src = join(dirname(fileURLToPath(import.meta.url)), "..");

/** Every file of the app's page, followed from its way in; what is only a type's is not in it. */
function files(): Map<string, string> {
  const all = new Map<string, string>();
  const packages = new Set<string>();
  const follow = (file: string) => {
    if (all.has(file)) return;
    // Without its comments: they may name what is not used.
    const text = readFileSync(file, "utf8").replace(/\/\*[\s\S]*?\*\/|^\s*\/\/.*$/gm, "");
    all.set(file, text);
    for (const m of text.matchAll(/^(?:import|export)\s+(?!type\b)(?:[^"';]*?\sfrom\s+)?"([^"]+)"|\bimport\(\s*"([^"]+)"/gm)) {
      const name = (m[1] ?? m[2])!;
      if (!name.startsWith(".")) packages.add(name);
      else if (!name.endsWith(".css")) {
        const at = join(dirname(file), name);
        const found = [at, `${at}.ts`, `${at}.tsx`, `${at}.json`].find((f) => existsSync(f) && /\.\w+$/.test(f));
        assert.ok(found, `${relative(src, file)} brings in ${name}, which is not there`);
        follow(found);
      }
    }
  };
  follow(join(src, "phone/main.tsx"));
  assert.deepEqual([...packages].filter((p) => !p.startsWith("solid-js")), [], "a package the app did not have");
  return all;
}

const never = (words: RegExp, why: string) => {
  for (const [file, text] of files()) assert.doesNotMatch(text, words, `${relative(src, file)}: ${why}`);
};

test("the app's page is all found, and none of the browser's page is in it", () => {
  const names = [...files().keys()].map((f) => relative(src, f).replaceAll("\\", "/"));
  for (const f of ["phone/phone.ts", "phone/views/chat.tsx", "stream.ts", "markdown-view.tsx", "question-view.tsx"]) assert.ok(names.includes(f), f);
  for (const f of ["app.tsx", "main.tsx", "theme-store.ts", "editor.tsx"]) assert.ok(!names.includes(f), f);
});

test("the app's page keeps nothing in the browser's storage", () => never(/localStorage|sessionStorage|indexedDB|\bcaches\b|document\.cookie/, "the app has no storage of the browser's"));

test("no text of a chat becomes an element or a script in the app's page", () =>
  never(/innerHTML|outerHTML|insertAdjacentHTML|document\.write|DOMParser|createContextualFragment|srcdoc|\beval\(|new Function/, "a chat's text would be more than text"));

test("the app's page never says a yes: only the shell's own sheet does", () => {
  for (const [file, text] of files()) {
    if (!relative(src, file).startsWith("phone")) continue;
    assert.doesNotMatch(text, /"(approve|phone_answer|answer_ask|page_answer)"|answer: "(yes|always)"/, relative(src, file));
  }
});

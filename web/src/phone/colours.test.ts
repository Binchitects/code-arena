// The app's colours: the window's own where it has them, and each of them read on what it stands on.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const css = readFileSync(new URL("./phone.css", import.meta.url), "utf8");
const pins = (from: string): Record<string, string> => Object.fromEntries([...css.slice(css.indexOf(from)).split("}", 1)[0]!.matchAll(/(--[a-z0-9-]+): (#[0-9a-f]{6});/g)].map((m) => [m[1]!.slice(2), m[2]!]));
const LOOKS = { dark: pins(':root[data-host="phone"] {'), light: pins("@media (prefers-color-scheme: light)") };

const channel = (v: number) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
const light = (c: string) => [1, 3, 5].reduce((sum, at, i) => sum + channel(parseInt(c.slice(at, at + 2), 16) / 255) * [0.2126, 0.7152, 0.0722][i]!, 0);
const contrast = (a: string, b: string) => {
  const [more, less] = [light(a), light(b)].sort((x, y) => y - x) as [number, number];
  return (more + 0.05) / (less + 0.05);
};

/** What words of a colour stand on. */
const ON: Record<string, string[]> = {
  text: ["chrome", "panel", "editor", "raised", "input", "code", "bubble", "button2", "button2-on", "row-on", "chosen", "hit", "edge"],
  muted: ["chrome", "panel", "editor", "raised", "input", "code", "bubble", "chosen", "row-on"],
  link: ["panel", "editor", "raised", "button2", "chrome", "row-on"],
  ok: ["panel", "editor", "raised", "row-on"],
  warn: ["panel", "chrome", "raised", "row-on"],
  danger: ["panel", "editor", "raised", "row-on"],
  "on-accent": ["accent", "accent-on"],
};

test("both looks have every colour, and words can be read on all they stand on", () => {
  assert.deepEqual(Object.keys(LOOKS.light).sort(), Object.keys(LOOKS.dark).sort());
  assert.ok(Object.keys(LOOKS.dark).length >= 24);
  for (const [look, of] of Object.entries(LOOKS)) {
    for (const [words, grounds] of Object.entries(ON)) for (const ground of grounds) assert.ok(contrast(of[words]!, of[ground]!) >= 4.5, `${look}: ${words} on ${ground} has ${contrast(of[words]!, of[ground]!).toFixed(2)}`);
    assert.ok(contrast("#ffffff", of["strip-warn"]!) >= 4.5);
    assert.ok(contrast(of.accent!, of.chrome!) >= 3, `${look}: a line of the accent is seen on the frame`);
  }
});

test("the frame, the words and the accents are the window's own", () => {
  const theme = (look: string) => (JSON.parse(readFileSync(new URL(`../../../crates/ca-themes/themes/code-arena-${look}.json`, import.meta.url), "utf8")) as { colors: Record<string, string> }).colors;
  for (const [look, of] of Object.entries(LOOKS)) {
    const its = theme(look);
    for (const [name, key] of [["chrome", "activityBar.background"], ["panel", "sideBar.background"], ["editor", "editor.background"], ["text", "foreground"], ["accent", "button.background"], ["on-accent", "button.foreground"], ["link", "textLink.foreground"]] as const)
      assert.equal(of[name], its[key]?.toLowerCase(), `${look}: ${name}`);
  }
});

test("the app's screens in Java have the same colours", () => {
  // What is pressed has another name there; the rest go by one.
  const NAMES: Record<string, string> = { "button2-pressed": "button2-on", "accent-pressed": "accent-on", "row-pressed": "row-on" };
  for (const [folder, of] of [["values-night", LOOKS.dark], ["values", LOOKS.light]] as const) {
    const xml = readFileSync(new URL(`../../../android/app/src/main/res/${folder}/colors.xml`, import.meta.url), "utf8");
    const there = [...xml.matchAll(/<color name="(\w+)">(#[0-9A-F]{6})<\/color>/g)].map((m) => [m[1]!.replaceAll("_", "-"), m[2]!.toLowerCase()] as const);
    assert.ok(there.length >= 21 && there.length === xml.split("<color ").length - 1, `${folder}: each is read`);
    for (const [name, colour] of there) assert.equal(colour, of[NAMES[name] ?? name], `${folder}: ${name}`);
  }
});

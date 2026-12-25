import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";
import { type Art, HOVER, PRESS, REST, UNKNOWN, askedFor, asking, dots, left, moved, next, offset, quietOn, same, sceneOf, shows, stripIn, ticked, wantsOf } from "./scene.ts";

const folder = new URL("../../crates/ca-core/src/season/art/", import.meta.url);
/** The scenes of the program's own sources (none when the page is built apart from them). */
const arts: [string, Art][] = !existsSync(folder)
  ? []
  : readdirSync(folder).map((id) => {
      const art = JSON.parse(readFileSync(new URL(`${id}/scene.json`, folder), "utf8"));
      for (const p of art.pieces) p.svg = readFileSync(new URL(`${id}/${p.svg}.svg`, folder), "utf8");
      return [id, art];
    });

test("the day the page asks with is the browser's own, not the world's", () => {
  const m = asking(new Date(2027, 2, 18, 0, 30), "Asia/Tehran", ["fa-IR", "en"]);
  assert.deepEqual(m, { type: "scene_ask", day: "2027-03-18", hour: 0, zone: "Asia/Tehran", languages: ["fa-IR", "en"] });
});

test("a scene is taken as the driver says it, and what cannot be drawn is none", () => {
  for (const [id, art] of arts) {
    const s = sceneOf({ type: "scene", day: "2027-01-01", id, name: "x", art, toy: true });
    assert.ok(s && s.toy && !s.chosen, id);
  }
  assert.equal(sceneOf({ type: "scene", day: "2027-05-10" }), undefined);
  const one = { format: 1, canvas: { width: 420, height: 160 }, pieces: [{ svg: "<svg/>", x: 0, y: 0, w: 1, h: 1 }], steps: [[0]], still: 0, move: { kind: "fly", speed: 1 } };
  assert.ok(sceneOf({ id: "a", art: one }));
  for (const bad of [{ format: 2 }, { steps: [[1]] }, { still: 4 }, { pieces: [] }, { pieces: [{ svg: 3 }] }, { canvas: undefined }, { canvas: { width: 0, height: 160 } }]) assert.equal(sceneOf({ id: "a", art: { ...one, ...bad } }), undefined);
});

test("less motion and more contrast leave a scene the person chose, and none by itself", () => {
  const art = {} as Art;
  const s = { day: "", id: "a", name: "", art, toy: true, chosen: false };
  assert.ok(shows(s, { less: false, plain: false }));
  assert.ok(!shows(s, { less: true, plain: false }) && !shows(s, { less: false, plain: true }) && !shows(undefined, { less: false, plain: false }));
  assert.ok(shows({ ...s, chosen: true }, { less: true, plain: true }));
  assert.deepEqual(wantsOf({ values: { "workbench.reduceMotion": "on" } }), { less: true, plain: false });
  assert.deepEqual(wantsOf({ values: { "codeArena.accessibility.contrast": "more" } }), { less: false, plain: true });
  assert.deepEqual(wantsOf({ values: {} }), { less: false, plain: false });
  // Before the settings are known nothing comes by itself: they may keep it away.
  assert.ok(!shows(s, UNKNOWN) && shows({ ...s, chosen: true }, UNKNOWN));
});

test("a project's file does not get to say that more may move or that less contrast will do", () => {
  const files = { user: "/home/me/.config/code-arena/settings.json", project: "/work/.code-arena/settings.json" };
  const from = (key: string, value: string, file: string) => wantsOf({ values: { [key]: value }, sources: { [key]: file }, files });
  // What the person set for themselves is not known under a project's word: it is taken that they asked.
  assert.deepEqual(from("workbench.reduceMotion", "auto", "/work/.vscode/settings.json"), { less: true, plain: false });
  assert.deepEqual(from("codeArena.accessibility.contrast", "standard", files.project), { less: false, plain: true });
  // Their own file, the command line, the environment and a managed file are their word, or go before it.
  for (const own of [files.user, "flag", "managed", "env:CODE_ARENA_X"]) assert.deepEqual(from("workbench.reduceMotion", "auto", own), { less: false, plain: false }, own);
  assert.deepEqual(from("workbench.reduceMotion", "on", files.user), { less: true, plain: false });
});

test("none is shown while the person wants none, whatever the driver said before", () => {
  const s = { day: "2027-03-21", id: "nowruz", name: "", art: {} as Art, toy: true, chosen: true };
  const free = { less: false, plain: false };
  assert.ok(quietOn("told", "2027-03-21") && quietOn("2027-03-21", "2027-03-21"));
  assert.ok(!quietOn("", "2027-03-21") && !quietOn("2027-03-20", "2027-03-21") && !quietOn("", ""));
  assert.ok(shows(s, free, false) && !shows(s, free, true));
});

test("the driver is asked again only when its answer can be another, and the same scene stays as it is", () => {
  const m = asking(new Date(2027, 2, 21, 9), "Asia/Tehran", []);
  const key = askedFor(m, "", { "codeArena.scenes.show": "on", "editor.fontSize": 13 });
  assert.equal(askedFor(m, "", { "codeArena.scenes.show": "on", "editor.fontSize": 14 }), key, "a setting that is not the scenes'");
  const others = [
    askedFor(asking(new Date(2027, 2, 21, 12), "", []), "", { "codeArena.scenes.show": "on" }),
    askedFor(asking(new Date(2027, 2, 22, 9), "", []), "", { "codeArena.scenes.show": "on" }),
    askedFor(m, "told", { "codeArena.scenes.show": "on" }),
    askedFor(m, "", { "codeArena.scenes.show": "off" }),
    askedFor(m, "", { "codeArena.scenes.show": "on", "codeArena.scenes.pick": "kite" }),
    askedFor(m, "", { "codeArena.scenes.show": "on", "codeArena.scenes.days": ["-winter"] }),
    askedFor(m, "", { "codeArena.scenes.show": "on", "codeArena.scenes.region": "DE" }),
  ];
  assert.equal(new Set([key, ...others]).size, others.length + 1);
  const s = { day: "2027-03-21", id: "nowruz", name: "Nowruz", art: {} as Art, toy: true, chosen: false };
  assert.ok(same(s, { ...s, art: {} as Art }) && same(undefined, undefined));
  for (const other of [undefined, { ...s, id: "kite" }, { ...s, toy: false }, { ...s, chosen: true }, { ...s, day: "2027-03-22" }]) assert.ok(!same(s, other));
});

test("a scene keeps its distance to the words, and there is none where it has no room", () => {
  for (const [w, h] of [[1200, 900], [500, 760], [333, 900], [300, 740]] as const) {
    for (const words of [
      { x: w / 2 - 140, y: h / 2 - 180, width: 280, height: 360 },
      { x: 16, y: h - 90, width: w - 32, height: 80 },
    ]) {
      const s = stripIn(w, h, words);
      assert.ok(s, `${w}x${h}`);
      const [top, foot] = [s.y, s.y + 160 * s.share];
      assert.ok(s.x >= 0 && top >= 0 && s.x + 420 * s.share <= w && foot <= h, `${w}x${h}`);
      assert.ok(top >= words.y + words.height + 12 || foot <= words.y - 12, `${w}x${h}: over the words`);
    }
  }
  assert.equal(stripIn(299, 900), undefined);
  // A low room has it smaller, down to six tenths, whole and at its distance; under that there is none.
  const low = (h: number) => stripIn(500, h, { x: 0, y: h - 90, width: 200, height: 80 });
  assert.equal(low(201), undefined);
  for (const [h, share] of [[202, 0.6], [230, 0.75], [265, 0.95], [266, 1], [900, 1]] as const) {
    const s = low(h);
    assert.equal(s?.share, share, `${h}`);
    assert.ok(s && s.y >= 4 && s.y + 160 * s.share <= h - 90 - 12, `${h}`);
  }
  assert.equal(stripIn(0, 0), undefined, "a place put away");
});

test("a movement ends by itself, and at rest a scene is its whole still picture", () => {
  let r = moved(REST, HOVER, false);
  let ticks = 0;
  for (; r.left > 0; ticks++) r = ticked(r);
  assert.deepEqual([ticks, r], [HOVER, REST]);
  assert.equal(left(moved(REST, HOVER, false)), REST);
  assert.equal(left(ticked(moved(moved(REST, HOVER, false), PRESS, true))).left, PRESS - 1, "a press goes on");
  for (const [id, art] of arts) {
    assert.deepEqual(dots(art, REST), [], id);
    art.pieces.forEach((_, n) => assert.deepEqual(offset(art, n, REST, [n]), [0, 0], id));
    // Through every step and back, each showing something new; nothing leaves the strip as it moves.
    let at = art.still;
    for (let i = 0; i < art.steps.length; i++) at = next(art, at).step;
    assert.equal(at, art.still);
    for (let gone = 0; gone < HOVER; gone++) {
      const run = { gone, left: HOVER - gone, came: Math.min(gone, 5), press: 0 };
      art.pieces.forEach((p, n) => {
        const [x, y] = offset(art, n, run, [n]);
        assert.ok(p.x + x >= 0 && p.y + y >= 0 && p.x + x + p.w <= 420.001 && p.y + y + p.h <= 160.001, `${id} ${n} at ${gone}`);
      });
      for (const d of dots(art, run)) assert.ok(d.x >= 0 && d.y >= 0 && d.x <= 420 && d.y <= 160 && d.seen >= 0 && d.seen <= 1, id);
    }
  }
});

test("the page and the window move a scene by the same numbers", () => {
  const native = new URL("../../crates/ca-native/src/scenes.rs", import.meta.url);
  if (!existsSync(native)) return;
  const rust = readFileSync(native, "utf8").replaceAll("_", "");
  const page = readFileSync(new URL("./scene.ts", import.meta.url), "utf8");
  for (const [name, value] of [["HOVER", 120], ["PRESS", 20], ["ARRIVE", 5], ["FADE", 6]] as const) {
    assert.match(rust, new RegExp(`const ${name}: u32 = ${value};`));
    assert.match(page, new RegExp(`const ${name} = ${value};`));
  }
  for (const n of ["0.7548776662466927", "0.5698402909980532", "0.618033988749895"]) assert.ok(rust.includes(n) && page.includes(n), n);
});

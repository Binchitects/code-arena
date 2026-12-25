import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";
import { type Art, HOVER, PRESS, REST, asking, dots, left, moved, next, offset, sceneOf, shows, stripIn, ticked, wantsOf } from "./scene.ts";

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
  const one = { format: 1, pieces: [{ svg: "<svg/>", x: 0, y: 0, w: 1, h: 1 }], steps: [[0]], still: 0, move: { kind: "fly", speed: 1 } };
  assert.ok(sceneOf({ id: "a", art: one }));
  for (const bad of [{ format: 2 }, { steps: [[1]] }, { still: 4 }, { pieces: [] }, { pieces: [{ svg: 3 }] }]) assert.equal(sceneOf({ id: "a", art: { ...one, ...bad } }), undefined);
});

test("less motion and more contrast leave a scene the person chose, and none by itself", () => {
  const art = {} as Art;
  const s = { day: "", id: "a", name: "", art, toy: true, chosen: false };
  assert.ok(shows(s, { less: false, plain: false }));
  assert.ok(!shows(s, { less: true, plain: false }) && !shows(s, { less: false, plain: true }) && !shows(undefined, { less: false, plain: false }));
  assert.ok(shows({ ...s, chosen: true }, { less: true, plain: true }));
  assert.deepEqual(wantsOf({ "workbench.reduceMotion": "on" }), { less: true, plain: false });
  assert.deepEqual(wantsOf({ "codeArena.accessibility.contrast": "more" }), { less: false, plain: true });
  assert.deepEqual(wantsOf(undefined), { less: false, plain: false });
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

import assert from "node:assert/strict";
import { test } from "node:test";
import { ZOOMS, bounds, clampPan, fileName, fit, itemOf, kindOf, opens, orbit, panAfterZoom, parseObj, parseStl, stepIndex, zoomStep } from "./media.ts";

test("a file's kind is its mime type's, else its name's, and its name is the last part of its address", () => {
  assert.equal(kindOf("x.bin", "image/png"), "image");
  assert.equal(kindOf("clip.MP4"), "video");
  assert.equal(kindOf("a.wav"), "audio");
  assert.equal(kindOf("doc.pdf"), "pdf");
  assert.equal(kindOf("part.stl"), "model");
  assert.equal(kindOf("drawing.svg"), "image");
  assert.equal(kindOf("notes.txt"), "other");
  assert.equal(fileName("/media/a%20b.png?x=1#y"), "a b.png");
  assert.equal(fileName("data:image/png;base64,AAA"), "media");
  const m = itemOf("http://h/p/robot.GLB");
  assert.deepEqual([m.kind, m.format, m.name], ["model", "glb", "robot.GLB"]);
  assert.equal(itemOf("blob:abc", { name: "shot.png" }).kind, "image");
});

test("zoom goes by the steps and stops at the ends", () => {
  assert.equal(zoomStep(1, 1), 1.5);
  assert.equal(zoomStep(1, -1), 0.9);
  assert.equal(zoomStep(0.95, 1), 1);
  assert.equal(zoomStep(20, 1), 20);
  assert.equal(zoomStep(0.1, -1), 0.1);
  assert.equal(zoomStep(0.15, -1), 0.1);
  assert.ok(ZOOMS.every((z, i) => i === 0 || z > ZOOMS[i - 1]!));
});

test("a picture fits its box without growing, and a pan never lets it leave the box", () => {
  assert.equal(fit({ w: 2000, h: 1000 }, { w: 1000, h: 1000 }), 0.5);
  assert.equal(fit({ w: 100, h: 100 }, { w: 1000, h: 1000 }), 1);
  assert.equal(fit({ w: 0, h: 0 }, { w: 1, h: 1 }), 1);
  assert.deepEqual(clampPan({ x: 500, y: 500 }, 1, { w: 100, h: 100 }, { w: 1000, h: 1000 }), { x: 0, y: 0 });
  assert.deepEqual(clampPan({ x: 5000, y: -5000 }, 2, { w: 1000, h: 1000 }, { w: 1000, h: 1000 }), { x: 500, y: -500 });
  // Zooming around a point keeps it still.
  const p = panAfterZoom({ x: 0, y: 0 }, 1, 2, { x: 100, y: 50 });
  assert.deepEqual(p, { x: -100, y: -50 });
});

test("the arrows go round a list and stay on a single picture", () => {
  assert.equal(stepIndex(0, 3, 1), 1);
  assert.equal(stepIndex(2, 3, 1), 0);
  assert.equal(stepIndex(0, 3, -1), 2);
  assert.equal(stepIndex(0, 1, 1), 0);
});

test("a drag turns the model and the pitch stops short of the poles", () => {
  const a = orbit({ yaw: 0, pitch: 0 }, 100, 50);
  assert.ok(Math.abs(a.yaw - 1) < 1e-9 && Math.abs(a.pitch - 0.5) < 1e-9);
  assert.ok(orbit({ yaw: 0, pitch: 0 }, 0, 1e6).pitch < Math.PI / 2);
});

const cube = `solid c
facet normal 0 0 0
 outer loop
  vertex 0 0 0
  vertex 1 0 0
  vertex 0 1 0
 endloop
endfacet
endsolid c`;

test("STL (ASCII and binary) and OBJ are read, and what is not a model is refused", () => {
  const ascii = parseStl(new TextEncoder().encode(cube).buffer as ArrayBuffer);
  assert.equal(ascii?.positions.length, 9);
  assert.deepEqual([...ascii!.normals.slice(0, 3)], [0, 0, 1]);
  const bin = new ArrayBuffer(84 + 50);
  const v = new DataView(bin);
  v.setUint32(80, 1, true);
  [0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0].forEach((x, i) => v.setFloat32(84 + i * 4, x, true));
  assert.equal(parseStl(bin)?.positions.length, 9);
  assert.equal(parseStl(new TextEncoder().encode("hello").buffer as ArrayBuffer), undefined);
  assert.equal(parseStl(new ArrayBuffer(10)), undefined);
  const obj = parseObj("v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1 2 3 4\n");
  assert.equal(obj?.positions.length, 18);
  assert.equal(parseObj("v 0 0 0\nf 1 2 9\n"), undefined);
  assert.equal(parseObj("v 0 0 0\n"), undefined);
  const b = bounds(ascii!);
  assert.deepEqual(b.centre, [0.5, 0.5, 0]);
});

test("only a picture big enough to look at, a video or an audio opens, and not what is marked or the viewer's own", () => {
  const el = (tagName: string, over: { naturalWidth?: number; naturalHeight?: number; hit?: boolean } = {}) => ({
    tagName,
    naturalWidth: over.naturalWidth,
    naturalHeight: over.naturalHeight,
    closest: () => (over.hit ? {} : null),
  });
  assert.equal(opens(el("IMG", { naturalWidth: 400, naturalHeight: 300 })), true);
  assert.equal(opens(el("IMG", { naturalWidth: 16, naturalHeight: 16 })), false);
  assert.equal(opens(el("VIDEO")), true);
  assert.equal(opens(el("AUDIO")), true);
  assert.equal(opens(el("IMG", { naturalWidth: 400, naturalHeight: 300, hit: true })), false);
  assert.equal(opens(el("DIV")), false);
});

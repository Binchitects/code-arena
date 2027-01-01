import assert from "node:assert/strict";
import { test } from "node:test";
import { ZOOMS, blobType, bounds, clampPan, fileName, fit, isSvgBlock, itemOf, kindOf, mediaIn, opens, orbit, panAfterZoom, parseGltf, parseObj, parsePly, parseStl, stepIndex, svgPicture, zoomStep } from "./media.ts";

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

// ---- glTF, GLB, PLY ----

/** A GLB of a unit quad (two triangles, u16 indices, normals) under a node moved by (10, 0, 0) and scaled 2. */
function glb(extra: Record<string, unknown> = {}, cut = 0): ArrayBuffer {
  const pos = new Float32Array([0, 0, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0]);
  const nrm = new Float32Array([0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1]);
  const idx = new Uint16Array([0, 1, 2, 0, 2, 3]);
  const parts = [new Uint8Array(pos.buffer), new Uint8Array(nrm.buffer), new Uint8Array(idx.buffer)];
  const bin = new Uint8Array(48 + 48 + 12 + 0);
  bin.set(parts[0]!, 0);
  bin.set(parts[1]!, 48);
  bin.set(parts[2]!, 96);
  const json = {
    asset: { version: "2.0" },
    scene: 0,
    scenes: [{ nodes: [0] }],
    nodes: [{ mesh: 0, translation: [10, 0, 0], scale: [2, 2, 2] }],
    meshes: [{ primitives: [{ attributes: { POSITION: 0, NORMAL: 1 }, indices: 2 }] }],
    accessors: [
      { bufferView: 0, componentType: 5126, count: 4, type: "VEC3" },
      { bufferView: 1, componentType: 5126, count: 4, type: "VEC3" },
      { bufferView: 2, componentType: 5123, count: 6, type: "SCALAR" },
    ],
    bufferViews: [{ buffer: 0, byteOffset: 0, byteLength: 48 }, { buffer: 0, byteOffset: 48, byteLength: 48 }, { buffer: 0, byteOffset: 96, byteLength: 12 }],
    buffers: [{ byteLength: 108 }],
    ...extra,
  };
  let text = JSON.stringify(json);
  while (text.length % 4) text += " ";
  const j = new TextEncoder().encode(text);
  const out = new Uint8Array(12 + 8 + j.length + 8 + bin.length);
  const v = new DataView(out.buffer);
  v.setUint32(0, 0x46546c67, true);
  v.setUint32(4, 2, true);
  v.setUint32(8, out.length, true);
  v.setUint32(12, j.length, true);
  v.setUint32(16, 0x4e4f534a, true);
  out.set(j, 20);
  v.setUint32(20 + j.length, bin.length, true);
  v.setUint32(24 + j.length, 0x004e4942, true);
  out.set(bin, 28 + j.length);
  return out.buffer.slice(0, out.length - cut);
}

test("a GLB is read to triangles with its normals, its node's move and scale applied", () => {
  const m = parseGltf(glb());
  assert.ok(typeof m !== "string");
  assert.equal(m.positions.length, 18);
  assert.deepEqual([...m.positions.slice(0, 9)], [10, 0, 0, 12, 0, 0, 12, 2, 0]);
  assert.deepEqual([...m.normals.slice(0, 3)], [0, 0, 1]);
  const b = bounds(m);
  assert.deepEqual(b.centre, [11, 1, 0]);
});

test("a glTF with its buffer inside as a data address is read as a GLB is", () => {
  const big = glb();
  const v = new DataView(big);
  const jl = v.getUint32(12, true);
  const json = JSON.parse(new TextDecoder().decode(new Uint8Array(big, 20, jl)));
  const bin = new Uint8Array(big, 28 + jl, 108);
  json.buffers = [{ byteLength: 108, uri: `data:application/octet-stream;base64,${Buffer.from(bin).toString("base64")}` }];
  const m = parseGltf(new TextEncoder().encode(JSON.stringify(json)).buffer as ArrayBuffer);
  assert.ok(typeof m !== "string");
  assert.equal(m.positions.length, 18);
  json.buffers = [{ byteLength: 108, uri: "scene.bin" }];
  assert.match(parseGltf(new TextEncoder().encode(JSON.stringify(json)).buffer as ArrayBuffer) as string, /other files/);
});

test("a glTF that cannot be drawn is refused with a word and never throws", () => {
  assert.match(parseGltf(glb({ extensionsRequired: ["KHR_draco_mesh_compression"] })) as string, /draco/i);
  assert.match(parseGltf(glb({ accessors: [{ bufferView: 0, componentType: 5126, count: 400, type: "VEC3" }, { bufferView: 1, componentType: 5126, count: 4, type: "VEC3" }, { bufferView: 2, componentType: 5123, count: 6, type: "SCALAR" }] })) as string, /past its buffer/);
  assert.match(parseGltf(glb({ accessors: [{ bufferView: 0, componentType: 5126, count: 4, type: "VEC3" }, { bufferView: 1, componentType: 5126, count: 4, type: "VEC3" }, { bufferView: 2, componentType: 5123, count: 6, type: "SCALAR", sparse: {} }] })) as string, /sparse/);
  assert.match(parseGltf(glb({ nodes: [{ mesh: 0, children: [0] }] })) as string, /deep/);
  assert.match(parseGltf(glb({}, 20)) as string, /cut short/);
  assert.match(parseGltf(new TextEncoder().encode("hello").buffer as ArrayBuffer) as string, /not a glTF/);
  // An index past the vertices.
  const bad = glb();
  new DataView(bad).setUint16(bad.byteLength - 2 - 0, 99, true);
  const r = parseGltf(bad);
  assert.equal(typeof r, "string");
});

test("a glTF without scenes draws its nodes, and a node's children move with it", () => {
  const m = parseGltf(glb({ scene: undefined, scenes: undefined, nodes: [{ translation: [0, 5, 0], children: [1] }, { mesh: 0 }] }));
  assert.ok(typeof m !== "string");
  assert.deepEqual([...m.positions.slice(0, 3)], [0, 5, 0]);
});

const head = (fmt: string, vertices: number, faces: number, extra = "") => `ply\nformat ${fmt} 1.0\ncomment made by a test\nelement vertex ${vertices}\nproperty float x\nproperty float y\nproperty float z\n${extra}element face ${faces}\nproperty list uchar int vertex_indices\nend_header\n`;

test("an ASCII PLY is read to triangles, a quad fanned in two", () => {
  const text = head("ascii", 4, 1) + "0 0 0\n1 0 0\n1 1 0\n0 1 0\n4 0 1 2 3\n";
  const m = parsePly(new TextEncoder().encode(text).buffer as ArrayBuffer);
  assert.ok(typeof m !== "string");
  assert.equal(m.positions.length, 18);
  assert.deepEqual([...m.normals.slice(0, 3)], [0, 0, 1]);
});

test("a binary PLY is read in either order of bytes, its header found among the bytes", () => {
  for (const little of [true, false]) {
    const h = new TextEncoder().encode(head(little ? "binary_little_endian" : "binary_big_endian", 3, 1));
    const body = new Uint8Array(3 * 12 + 1 + 12);
    const v = new DataView(body.buffer);
    [0, 0, 0, 2, 0, 0, 0, 2, 0].forEach((x, i) => v.setFloat32(i * 4, x, little));
    v.setUint8(36, 3);
    [0, 1, 2].forEach((x, i) => v.setInt32(37 + i * 4, x, little));
    const all = new Uint8Array(h.length + body.length);
    all.set(h);
    all.set(body, h.length);
    const m = parsePly(all.buffer);
    assert.ok(typeof m !== "string", String(m));
    assert.deepEqual([...m.positions.slice(0, 9)], [0, 0, 0, 2, 0, 0, 0, 2, 0]);
  }
});

test("a PLY that cannot be drawn says why", () => {
  assert.match(parsePly(new TextEncoder().encode("solid").buffer as ArrayBuffer) as string, /not a PLY/);
  assert.match(parsePly(new TextEncoder().encode(head("ascii", 3, 0) + "0 0 0\n1 0 0\n0 1 0\n").buffer as ArrayBuffer) as string, /no faces/);
  assert.match(parsePly(new TextEncoder().encode(head("ascii", 3, 1) + "0 0 0\n1 0 0\n0 1 0\n3 0 1 9\n").buffer as ArrayBuffer) as string, /past its vertices/);
  assert.match(parsePly(new TextEncoder().encode(head("ascii", 3, 1) + "0 0 0\n").buffer as ArrayBuffer) as string, /cut short/);
});

// ---- pictures made from text, and what a result names ----

test("an SVG is made safe to show: no script, no handler, a namespace and a size", () => {
  const svg = svgPicture(`<svg viewBox="0 0 40 20" onload="x()"><script>alert(1)</script><a href="javascript:alert(2)"><rect width="4" height="4" onclick='y()'/></a></svg>`)!;
  assert.doesNotMatch(svg, /script|onload|onclick|javascript:/i);
  assert.match(svg, /xmlns="http:\/\/www\.w3\.org\/2000\/svg"/);
  assert.match(svg, /width="40" height="20"/);
  assert.equal(svgPicture("<p>not a picture</p>"), undefined);
  assert.match(svgPicture("<svg><circle r='3'/></svg>")!, /width="300"/);
  assert.match(svgPicture(`<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><g/></svg>`)!, /^<svg xmlns="http:\/\/www\.w3\.org\/2000\/svg" width="8" height="8">/);
});

test("a code block is a drawing when its fence says svg or it is one whole svg element", () => {
  assert.equal(isSvgBlock("svg", "<svg><g/></svg>"), true);
  assert.equal(isSvgBlock("", "  <svg width='1'></svg>\n"), true);
  assert.equal(isSvgBlock("xml", "<svg></svg>"), true);
  assert.equal(isSvgBlock("svg", "<svg><g/>"), false);
  assert.equal(isSvgBlock("rust", "<svg></svg>"), false);
  assert.equal(isSvgBlock("svg", "<p>hi</p>"), false);
});

test("a blob is typed by the file's name, for the PDF and the models the driver has no type for", () => {
  assert.equal(blobType("a.pdf", "application/octet-stream"), "application/pdf");
  assert.equal(blobType("m.GLB"), "model/gltf-binary");
  assert.equal(blobType("a.png", "image/png"), "image/png");
});

test("a tool's result is searched for what it made, its pictures, links and data addresses", () => {
  const text = [
    "(Saved image/png as /home/a/p/.code-arena/media/draw-1.png: tell the person.)",
    "(Saved audio/wav as C:\\p\\.code-arena\\media\\say-1.wav)",
    "![the chart](out/chart.png) and [the spec](docs/spec.pdf) and [text](notes.txt) and [up](../x.png)",
    "see https://example.com/v/clip.mp4?x=1 and data:image/png;base64,iVBORw0KGgo= and ![dot](data:image/gif;base64,R0lGOD==)",
    "again .code-arena/media/draw-1.png",
  ].join("\n");
  const got = mediaIn(text);
  assert.deepEqual(got.map((r) => [r.how, r.kind, r.name]), [
    ["path", "image", "draw-1.png"],
    ["path", "audio", "say-1.wav"],
    ["path", "image", "chart.png"],
    ["path", "pdf", "spec.pdf"],
    ["web", "video", "clip.mp4"],
    ["data", "image", "media"],
    ["data", "image", "media"],
  ]);
  assert.equal(got[0]!.ref, ".code-arena/media/draw-1.png");
  assert.deepEqual(mediaIn("nothing here, just words.txt"), []);
  assert.equal(mediaIn(Array.from({ length: 30 }, (_, i) => `.code-arena/media/a${i}.png`).join(" ")).length, 12);
});

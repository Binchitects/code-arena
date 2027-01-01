// Media in a modal viewer: what kind a file is, how an image is zoomed and moved, which of several is next, and a small
// reader for the 3D files the viewer can show (STL and OBJ). Pure: the modal (media-modal.tsx) only draws.

export type Kind = "image" | "video" | "audio" | "pdf" | "model" | "other";

/** What the viewer is given: where to read it, its name (for Save), and what it is when the address does not say. */
export interface Item {
  src: string;
  name: string;
  kind: Kind;
  /** A model's format, lower case (`stl`, `obj`, `glb`): what the viewer can show of it. */
  format?: string;
  /** Words shown in place of the file: it is being read, or could not be. */
  note?: string;
}

const IMAGES = ["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "ico", "svg"];
const VIDEOS = ["mp4", "webm", "mov", "m4v", "ogv"];
const AUDIOS = ["mp3", "wav", "ogg", "oga", "m4a", "flac", "opus", "aac"];
const MODELS = ["stl", "obj", "glb", "gltf", "ply", "3mf", "fbx"];
/** The 3D formats the viewer draws itself; the others are offered for download. */
export const DRAWN = ["stl", "obj", "glb", "gltf", "ply"];

/** The last part of an address or path, without its query or fragment, decoded where it can be. */
export function fileName(src: string): string {
  if (src.startsWith("data:")) return "media";
  const bare = src.split(/[?#]/, 1)[0] ?? "";
  const last = bare.split(/[\\/]/).filter(Boolean).pop() ?? "media";
  try {
    return decodeURIComponent(last);
  } catch {
    return last;
  }
}

const extOf = (name: string): string => {
  const at = name.lastIndexOf(".");
  return at < 0 ? "" : name.slice(at + 1).toLowerCase();
};

/** What a file is, from its mime type when it has one, else from its name. */
export function kindOf(name: string, mime?: string): Kind {
  const m = (mime ?? "").toLowerCase();
  if (m.startsWith("image/")) return "image";
  if (m.startsWith("video/")) return "video";
  if (m.startsWith("audio/")) return "audio";
  if (m === "application/pdf") return "pdf";
  if (m.startsWith("model/")) return "model";
  const e = extOf(name);
  if (IMAGES.includes(e)) return "image";
  if (VIDEOS.includes(e)) return "video";
  if (AUDIOS.includes(e)) return "audio";
  if (e === "pdf") return "pdf";
  if (MODELS.includes(e)) return "model";
  return "other";
}

/** An item for an address (and, where known, its mime type or a name to show). */
export function itemOf(src: string, opts: { name?: string; mime?: string } = {}): Item {
  const name = opts.name && opts.name.trim() ? opts.name.trim() : fileName(src);
  const kind = kindOf(name, opts.mime) !== "other" ? kindOf(name, opts.mime) : kindOf(fileName(src), opts.mime);
  const item: Item = { src, name, kind };
  if (kind === "model") item.format = extOf(name) || extOf(fileName(src));
  return item;
}

/** The zoom steps, as VS Code's picture preview has them. */
export const ZOOMS = [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1, 1.5, 2, 3, 5, 7, 10, 15, 20];

/** The next zoom step up (`1`) or down (`-1`) from `zoom`: the nearest step past it, never outside the steps. */
export function zoomStep(zoom: number, dir: 1 | -1): number {
  if (dir === 1) return ZOOMS.find((z) => z > zoom + 1e-9) ?? ZOOMS[ZOOMS.length - 1]!;
  return [...ZOOMS].reverse().find((z) => z < zoom - 1e-9) ?? ZOOMS[0]!;
}

export interface Size {
  w: number;
  h: number;
}
export interface Pan {
  x: number;
  y: number;
}

/** The scale at which an image fits its box whole; never above 1 (a small picture is not blown up by fitting). */
export function fit(natural: Size, box: Size): number {
  if (natural.w <= 0 || natural.h <= 0 || box.w <= 0 || box.h <= 0) return 1;
  return Math.min(1, box.w / natural.w, box.h / natural.h);
}

/** A pan kept so that the picture never leaves the box entirely: while it is smaller than the box it sits centred. */
export function clampPan(pan: Pan, scale: number, natural: Size, box: Size): Pan {
  const limit = (shown: number, room: number) => (shown <= room ? 0 : (shown - room) / 2);
  const mx = limit(natural.w * scale, box.w);
  const my = limit(natural.h * scale, box.h);
  return { x: Math.max(-mx, Math.min(mx, pan.x)), y: Math.max(-my, Math.min(my, pan.y)) };
}

/** The pan after zooming from `from` to `to` around a point (from the box's centre): the point stays where it is. */
export function panAfterZoom(pan: Pan, from: number, to: number, at: Pan): Pan {
  const k = to / from;
  return { x: at.x - (at.x - pan.x) * k, y: at.y - (at.y - pan.y) * k };
}

/** The item after `dir` steps in a list of `n`, wrapping round; `i` when there is one only. */
export function stepIndex(i: number, n: number, dir: 1 | -1): number {
  if (n <= 1) return i;
  return (i + dir + n) % n;
}

export interface Angles {
  yaw: number;
  pitch: number;
}

/** The view angles after a drag of `dx`, `dy` pixels: the pitch stops short of the poles. */
export function orbit(a: Angles, dx: number, dy: number): Angles {
  const limit = Math.PI / 2 - 0.05;
  return { yaw: a.yaw + dx * 0.01, pitch: Math.max(-limit, Math.min(limit, a.pitch + dy * 0.01)) };
}

export interface Mesh {
  /** Three numbers a vertex, three vertices a triangle. */
  positions: Float32Array;
  /** One unit normal a vertex. */
  normals: Float32Array;
}

/** The most triangles the viewer draws: a larger file is refused with a word, not left to hang the page. */
export const MOST_TRIANGLES = 1_500_000;

const normalOf = (a: number[], b: number[], c: number[]): [number, number, number] => {
  const ux = b[0]! - a[0]!, uy = b[1]! - a[1]!, uz = b[2]! - a[2]!;
  const vx = c[0]! - a[0]!, vy = c[1]! - a[1]!, vz = c[2]! - a[2]!;
  const x = uy * vz - uz * vy, y = uz * vx - ux * vz, z = ux * vy - uy * vx;
  const len = Math.hypot(x, y, z) || 1;
  return [x / len, y / len, z / len];
};

function meshOf(tris: number[][][]): Mesh | undefined {
  if (tris.length === 0 || tris.length > MOST_TRIANGLES) return undefined;
  const positions = new Float32Array(tris.length * 9);
  const normals = new Float32Array(tris.length * 9);
  tris.forEach((t, i) => {
    const n = normalOf(t[0]!, t[1]!, t[2]!);
    for (let v = 0; v < 3; v++) {
      for (let k = 0; k < 3; k++) {
        positions[i * 9 + v * 3 + k] = t[v]![k]!;
        normals[i * 9 + v * 3 + k] = n[k]!;
      }
    }
  });
  return { positions, normals };
}

/** An STL file, binary or ASCII; none when it is neither, is empty or has too many triangles. */
export function parseStl(buffer: ArrayBuffer): Mesh | undefined {
  if (buffer.byteLength >= 84) {
    const view = new DataView(buffer);
    const count = view.getUint32(80, true);
    // A binary file is exactly its header, its count and 50 bytes a triangle.
    if (84 + count * 50 === buffer.byteLength) {
      if (count === 0 || count > MOST_TRIANGLES) return undefined;
      const tris: number[][][] = [];
      for (let i = 0; i < count; i++) {
        const at = 84 + i * 50 + 12;
        const t: number[][] = [];
        for (let v = 0; v < 3; v++) t.push([view.getFloat32(at + v * 12, true), view.getFloat32(at + v * 12 + 4, true), view.getFloat32(at + v * 12 + 8, true)]);
        tris.push(t);
      }
      return meshOf(tris);
    }
  }
  const text = new TextDecoder().decode(buffer);
  if (!/^\s*solid/i.test(text)) return undefined;
  const tris: number[][][] = [];
  let cur: number[][] = [];
  for (const m of text.matchAll(/vertex\s+(\S+)\s+(\S+)\s+(\S+)/gi)) {
    const v = [Number(m[1]), Number(m[2]), Number(m[3])];
    if (v.some((x) => !Number.isFinite(x))) return undefined;
    cur.push(v);
    if (cur.length === 3) {
      tris.push(cur);
      cur = [];
    }
  }
  return cur.length === 0 ? meshOf(tris) : undefined;
}

/** An OBJ file (its vertices and faces; faces of more than three corners are fanned); none when there is no face. */
export function parseObj(text: string): Mesh | undefined {
  const vs: number[][] = [];
  const tris: number[][][] = [];
  for (const line of text.split(/\r?\n/)) {
    const parts = line.trim().split(/\s+/);
    if (parts[0] === "v" && parts.length >= 4) {
      const v = [Number(parts[1]), Number(parts[2]), Number(parts[3])];
      if (v.some((x) => !Number.isFinite(x))) return undefined;
      vs.push(v);
    } else if (parts[0] === "f" && parts.length >= 4) {
      const ids = parts.slice(1).map((p) => {
        const n = parseInt(p.split("/")[0] ?? "", 10);
        return n < 0 ? vs.length + n : n - 1;
      });
      if (ids.some((i) => !Number.isInteger(i) || i < 0 || i >= vs.length)) return undefined;
      for (let k = 1; k + 1 < ids.length; k++) tris.push([vs[ids[0]!]!, vs[ids[k]!]!, vs[ids[k + 1]!]!]);
      if (tris.length > MOST_TRIANGLES) return undefined;
    }
  }
  return meshOf(tris);
}

/** The middle of a mesh and the radius of the sphere that holds it: where the camera looks, and how far it stands. */
export function bounds(mesh: Mesh): { centre: [number, number, number]; radius: number } {
  const lo = [Infinity, Infinity, Infinity];
  const hi = [-Infinity, -Infinity, -Infinity];
  for (let i = 0; i < mesh.positions.length; i += 3) {
    for (let k = 0; k < 3; k++) {
      const x = mesh.positions[i + k]!;
      lo[k] = Math.min(lo[k]!, x);
      hi[k] = Math.max(hi[k]!, x);
    }
  }
  const centre: [number, number, number] = [(lo[0]! + hi[0]!) / 2, (lo[1]! + hi[1]!) / 2, (lo[2]! + hi[2]!) / 2];
  const radius = Math.max(1e-6, Math.hypot(hi[0]! - lo[0]!, hi[1]! - lo[1]!, hi[2]! - lo[2]!) / 2);
  return { centre, radius };
}

/** Whether something the page shows should open in the viewer: a picture big enough to be looked at (not an icon), or a
 * video, an audio or a PDF; never what says otherwise (`data-no-media`) or is the viewer's own. */
export function opens(el: { tagName: string; naturalWidth?: number; naturalHeight?: number; closest(sel: string): unknown }): boolean {
  if (el.closest("[data-no-media], .media-modal")) return false;
  const tag = el.tagName.toLowerCase();
  if (tag === "video" || tag === "audio") return true;
  if (tag === "img") return (el.naturalWidth ?? 0) >= 48 && (el.naturalHeight ?? 0) >= 48;
  return false;
}

// ---- glTF, GLB and PLY ----

const fail = (why: string): string => why;

type Mat = number[];
const IDENTITY: Mat = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
/** `a` then `b` (column-major, as glTF writes a matrix): `b` applied first, then `a`. */
function times(a: Mat, b: Mat): Mat {
  const o = new Array<number>(16).fill(0);
  for (let c = 0; c < 4; c++) for (let r = 0; r < 4; r++) for (let k = 0; k < 4; k++) o[c * 4 + r]! += a[k * 4 + r]! * b[c * 4 + k]!;
  return o;
}
function trs(t: number[], q: number[], s: number[]): Mat {
  const [x, y, z, w] = q as [number, number, number, number];
  const n = Math.hypot(x, y, z, w) || 1;
  const [qx, qy, qz, qw] = [x / n, y / n, z / n, w / n];
  const [sx, sy, sz] = s as [number, number, number];
  return [
    (1 - 2 * (qy * qy + qz * qz)) * sx, 2 * (qx * qy + qz * qw) * sx, 2 * (qx * qz - qy * qw) * sx, 0,
    2 * (qx * qy - qz * qw) * sy, (1 - 2 * (qx * qx + qz * qz)) * sy, 2 * (qy * qz + qx * qw) * sy, 0,
    2 * (qx * qz + qy * qw) * sz, 2 * (qy * qz - qx * qw) * sz, (1 - 2 * (qx * qx + qy * qy)) * sz, 0,
    t[0]!, t[1]!, t[2]!, 1,
  ];
}

const COMPONENT: Record<number, { size: number; get: (v: DataView, at: number, le: boolean) => number; max: number }> = {
  5120: { size: 1, get: (v, a) => v.getInt8(a), max: 127 },
  5121: { size: 1, get: (v, a) => v.getUint8(a), max: 255 },
  5122: { size: 2, get: (v, a, le) => v.getInt16(a, le), max: 32767 },
  5123: { size: 2, get: (v, a, le) => v.getUint16(a, le), max: 65535 },
  5125: { size: 4, get: (v, a, le) => v.getUint32(a, le), max: 4294967295 },
  5126: { size: 4, get: (v, a, le) => v.getFloat32(a, le), max: 1 },
};
const WIDTH: Record<string, number> = { SCALAR: 1, VEC2: 2, VEC3: 3, VEC4: 4 };

type Json = Record<string, any>;

function base64Bytes(b64: string): Uint8Array | undefined {
  try {
    const bin = atob(b64);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  } catch {
    return undefined;
  }
}

/** A glTF (`.gltf` JSON, its buffers embedded as data: addresses) or GLB (binary) file as one mesh: every triangle
 * primitive of the default scene, its nodes' transforms applied. The words of why not when it cannot be drawn: a
 * buffer in another file, a compressed one, or one not readable or too big. Only what is asked of the file is
 * read; a bad index or offset is a refusal, never a throw or a hang. */
export function parseGltf(buffer: ArrayBuffer): Mesh | string {
  let json: Json;
  const bins: Uint8Array[] = [];
  let glbBin: Uint8Array | undefined;
  try {
    const head = new DataView(buffer);
    if (buffer.byteLength >= 12 && head.getUint32(0, true) === 0x46546c67) {
      if (head.getUint32(4, true) !== 2) return fail("Only version 2 of GLB is read.");
      let at = 12;
      let text: string | undefined;
      const end = Math.min(head.getUint32(8, true), buffer.byteLength);
      while (at + 8 <= end) {
        const len = head.getUint32(at, true);
        const type = head.getUint32(at + 4, true);
        if (at + 8 + len > buffer.byteLength) return fail("The file is cut short.");
        if (type === 0x4e4f534a && text === undefined) text = new TextDecoder().decode(new Uint8Array(buffer, at + 8, len));
        else if (type === 0x004e4942 && !glbBin) glbBin = new Uint8Array(buffer, at + 8, len);
        at += 8 + ((len + 3) & ~3);
      }
      if (text === undefined) return fail("The file has no glTF description.");
      json = JSON.parse(text);
    } else {
      json = JSON.parse(new TextDecoder().decode(buffer));
    }
  } catch {
    return fail("The file is not a glTF or GLB file.");
  }
  if (!json || typeof json !== "object" || !json.asset) return fail("The file is not a glTF or GLB file.");
  const need: string[] = Array.isArray(json.extensionsRequired) ? json.extensionsRequired : [];
  if (need.some((e) => /draco|meshopt|quantiz/i.test(String(e)))) return fail(`This file needs ${need.find((e) => /draco|meshopt|quantiz/i.test(String(e)))}: the viewer reads plain glTF only.`);
  const buffers: Json[] = Array.isArray(json.buffers) ? json.buffers : [];
  for (let i = 0; i < buffers.length; i++) {
    const uri = buffers[i]?.uri;
    if (uri === undefined) {
      if (i !== 0 || !glbBin) return fail("A buffer of the file has no data.");
      bins.push(glbBin);
    } else if (typeof uri === "string" && uri.startsWith("data:")) {
      const comma = uri.indexOf(",");
      const data = comma < 0 || !/;base64$/i.test(uri.slice(0, comma)) ? undefined : base64Bytes(uri.slice(comma + 1));
      if (!data) return fail("A buffer of the file is not readable.");
      bins.push(data);
    } else {
      return fail("This glTF keeps its data in other files: open a .glb, or a .gltf with its data inside.");
    }
  }
  const views: Json[] = Array.isArray(json.bufferViews) ? json.bufferViews : [];
  const accessors: Json[] = Array.isArray(json.accessors) ? json.accessors : [];
  const nodes: Json[] = Array.isArray(json.nodes) ? json.nodes : [];
  const meshes: Json[] = Array.isArray(json.meshes) ? json.meshes : [];

  type Acc = { n: number; at: (i: number, k: number) => number };
  /** An accessor's numbers (normalized where it says), or the reason it cannot be read. */
  const read = (index: unknown, width: number): Acc | string => {
    const a = typeof index === "number" ? accessors[index] : undefined;
    const comp = a ? COMPONENT[a.componentType] : undefined;
    if (!a || !comp || !Number.isInteger(a.count) || a.count < 0) return fail("An accessor of the file is not readable.");
    if (WIDTH[a.type] !== width) return fail("An accessor of the file is of another shape than its use.");
    if (a.sparse) return fail("A sparse accessor is not read.");
    const bv = views[a.bufferView];
    if (!bv) return fail("An accessor of the file has no data.");
    const data = bins[bv.buffer ?? 0];
    if (!data) return fail("An accessor of the file has no buffer.");
    const stride = bv.byteStride || comp.size * width;
    const offset = (bv.byteOffset ?? 0) + (a.byteOffset ?? 0);
    const last = a.count === 0 ? offset : offset + stride * (a.count - 1) + comp.size * width;
    const viewEnd = Math.min(data.byteLength, (bv.byteOffset ?? 0) + (bv.byteLength ?? data.byteLength));
    if (stride < comp.size * width || offset < 0 || last > viewEnd) return fail("An accessor of the file reaches past its buffer.");
    const v = new DataView(data.buffer, data.byteOffset, data.byteLength);
    const norm = a.normalized === true && a.componentType !== 5126;
    return { n: a.count, at: (i, k) => { const x = comp.get(v, offset + i * stride + k * comp.size, true); return norm ? Math.max(x / comp.max, -1) : x; } };
  };

  type Job = { pos: Acc; nrm?: Acc; idx?: Acc; m: Mat; tris: number };
  const jobs: Job[] = [];
  let total = 0;
  let visits = 0;
  const addMesh = (mi: number, m: Mat): string | undefined => {
    const mesh = meshes[mi];
    for (const p of Array.isArray(mesh?.primitives) ? mesh.primitives : []) {
      if ((p.mode ?? 4) !== 4) continue;
      if (p.extensions && /draco|meshopt/i.test(Object.keys(p.extensions).join(" "))) return fail("This file is compressed (Draco): the viewer reads plain glTF only.");
      const pos = read(p.attributes?.POSITION, 3);
      if (typeof pos === "string") return pos;
      let nrm: Job["nrm"];
      if (p.attributes?.NORMAL !== undefined) {
        const n = read(p.attributes.NORMAL, 3);
        if (typeof n !== "string" && n.n === pos.n) nrm = n;
      }
      let idx: Job["idx"];
      if (p.indices !== undefined) {
        const i = read(p.indices, 1);
        if (typeof i === "string") return i;
        idx = i;
      }
      const count = idx ? idx.n : pos.n;
      const tris = Math.floor(count / 3);
      total += tris;
      if (total > MOST_TRIANGLES) return fail("This model has too many triangles for the viewer.");
      jobs.push({ pos, nrm, idx, m, tris });
    }
    return undefined;
  };
  const walk = (ni: number, parent: Mat, depth: number): string | undefined => {
    const n = nodes[ni];
    if (!n || depth > 64 || ++visits > 100_000) return depth > 64 || visits > 100_000 ? fail("The file's nodes go too deep.") : undefined;
    const local: Mat = Array.isArray(n.matrix) && n.matrix.length === 16 ? n.matrix : trs(n.translation ?? [0, 0, 0], n.rotation ?? [0, 0, 0, 1], n.scale ?? [1, 1, 1]);
    const m = times(parent, local);
    if (typeof n.mesh === "number") {
      const e = addMesh(n.mesh, m);
      if (e) return e;
    }
    for (const c of Array.isArray(n.children) ? n.children : []) {
      const e = walk(c, m, depth + 1);
      if (e) return e;
    }
    return undefined;
  };
  const scenes: Json[] = Array.isArray(json.scenes) ? json.scenes : [];
  const scene = scenes[json.scene ?? 0];
  let roots: number[];
  if (scene && Array.isArray(scene.nodes)) roots = scene.nodes;
  else {
    const child = new Set<number>(nodes.flatMap((n) => (Array.isArray(n.children) ? n.children : [])));
    roots = nodes.map((_, i) => i).filter((i) => !child.has(i));
  }
  if (nodes.length === 0) {
    for (let i = 0; i < meshes.length; i++) {
      const e = addMesh(i, IDENTITY);
      if (e) return e;
    }
  }
  for (const r of roots) {
    const e = walk(r, IDENTITY, 0);
    if (e) return e;
  }
  if (total === 0) return fail("This file has no triangles the viewer can read, or too many of them.");
  const positions = new Float32Array(total * 9);
  const normals = new Float32Array(total * 9);
  let o = 0;
  for (const j of jobs) {
    const m = j.m;
    const vert = (vi: number, out: number[]): boolean => {
      if (!(vi >= 0 && vi < j.pos.n)) return false;
      const x = j.pos.at(vi, 0), y = j.pos.at(vi, 1), z = j.pos.at(vi, 2);
      out[0] = m[0]! * x + m[4]! * y + m[8]! * z + m[12]!;
      out[1] = m[1]! * x + m[5]! * y + m[9]! * z + m[13]!;
      out[2] = m[2]! * x + m[6]! * y + m[10]! * z + m[14]!;
      return true;
    };
    for (let t = 0; t < j.tris; t++) {
      const ids = [0, 1, 2].map((k) => (j.idx ? j.idx.at(t * 3 + k, 0) : t * 3 + k));
      const tri: number[][] = [[0, 0, 0], [0, 0, 0], [0, 0, 0]];
      if (!ids.every((id, k) => vert(id, tri[k]!))) return fail("An index of the file points past its vertices.");
      const flat = normalOf(tri[0]!, tri[1]!, tri[2]!);
      for (let k = 0; k < 3; k++) {
        for (let c = 0; c < 3; c++) positions[o + k * 3 + c] = tri[k]![c]!;
        let n: number[] = flat;
        if (j.nrm) {
          const [a, b, c] = [j.nrm.at(ids[k]!, 0), j.nrm.at(ids[k]!, 1), j.nrm.at(ids[k]!, 2)];
          const x = m[0]! * a + m[4]! * b + m[8]! * c, y = m[1]! * a + m[5]! * b + m[9]! * c, z = m[2]! * a + m[6]! * b + m[10]! * c;
          const len = Math.hypot(x, y, z);
          if (len > 1e-9) n = [x / len, y / len, z / len];
        }
        for (let c = 0; c < 3; c++) normals[o + k * 3 + c] = n[c]!;
      }
      o += 9;
    }
  }
  return { positions, normals };
}

/** A PLY file, ASCII or binary (either order of bytes): its vertices (`x y z`, and `nx ny nz` when it has them) and
 * faces (fanned to triangles). The words of why not when it cannot be drawn (no faces: a cloud of points). */
export function parsePly(buffer: ArrayBuffer): Mesh | string {
  const bytes = new Uint8Array(buffer);
  const limit = Math.min(bytes.length, 64 * 1024);
  let end = -1;
  const key = "end_header";
  outer: for (let i = 0; i + key.length < limit; i++) {
    for (let k = 0; k < key.length; k++) if (bytes[i + k] !== key.charCodeAt(k)) continue outer;
    end = i + key.length;
    break;
  }
  if (end < 0) return fail("The file is not a PLY file.");
  // The header ends at the line's end.
  let body = end;
  while (body < bytes.length && bytes[body] !== 10) body++;
  body++;
  const lines = new TextDecoder().decode(bytes.subarray(0, end)).split(/\r?\n/).map((l) => l.trim().split(/\s+/));
  if (lines[0]?.[0] !== "ply") return fail("The file is not a PLY file.");
  let format = "";
  type Prop = { name: string; type: string; count?: string };
  const elements: { name: string; n: number; props: Prop[] }[] = [];
  for (const l of lines.slice(1)) {
    if (l[0] === "format") format = l[1] ?? "";
    else if (l[0] === "element") elements.push({ name: l[1] ?? "", n: Number(l[2]), props: [] });
    else if (l[0] === "property" && elements.length) {
      if (l[1] === "list") elements[elements.length - 1]!.props.push({ name: l[4] ?? "", type: l[3] ?? "", count: l[2] });
      else elements[elements.length - 1]!.props.push({ name: l[2] ?? "", type: l[1] ?? "" });
    }
  }
  const ascii = format === "ascii";
  if (!ascii && format !== "binary_little_endian" && format !== "binary_big_endian") return fail("The PLY file's format is not one the viewer reads.");
  const le = format !== "binary_big_endian";
  const SIZE: Record<string, number> = { char: 1, int8: 1, uchar: 1, uint8: 1, short: 2, int16: 2, ushort: 2, uint16: 2, int: 4, int32: 4, uint: 4, uint32: 4, float: 4, float32: 4, double: 8, float64: 8 };
  for (const e of elements) {
    if (!(e.n >= 0) || e.n > 20_000_000) return fail("The PLY file is too big for the viewer.");
    for (const p of e.props) if (!(p.type in SIZE) || (p.count !== undefined && !(p.count in SIZE))) return fail("The PLY file has a kind of value the viewer does not read.");
  }
  const view = new DataView(buffer);
  let pos = body;
  const tokens = ascii ? new TextDecoder().decode(bytes.subarray(body)).split(/\s+/).filter(Boolean) : [];
  let ti = 0;
  let over = false;
  const next = (type: string): number => {
    if (ascii) {
      const t = tokens[ti++];
      if (t === undefined) return (over = true), 0;
      return Number(t);
    }
    const size = SIZE[type]!;
    if (pos + size > bytes.length) return (over = true), 0;
    const at = pos;
    pos += size;
    switch (type) {
      case "char": case "int8": return view.getInt8(at);
      case "uchar": case "uint8": return view.getUint8(at);
      case "short": case "int16": return view.getInt16(at, le);
      case "ushort": case "uint16": return view.getUint16(at, le);
      case "int": case "int32": return view.getInt32(at, le);
      case "uint": case "uint32": return view.getUint32(at, le);
      case "float": case "float32": return view.getFloat32(at, le);
      default: return view.getFloat64(at, le);
    }
  };
  let vx: Float32Array | undefined;
  let vn: Float32Array | undefined;
  const tris: number[] = [];
  let vcount = 0;
  for (const e of elements) {
    const isVertex = e.name === "vertex";
    const isFace = e.name === "face";
    if (isVertex) {
      vcount = e.n;
      vx = new Float32Array(e.n * 3);
      if (e.props.some((p) => p.name === "nx")) vn = new Float32Array(e.n * 3);
    }
    for (let i = 0; i < e.n && !over; i++) {
      for (const p of e.props) {
        if (p.count !== undefined) {
          const c = next(p.count);
          if (!(c >= 0 && c < 1_000_000)) return fail("The PLY file is not readable.");
          const ids: number[] = [];
          for (let k = 0; k < c; k++) ids.push(next(p.type));
          if (isFace && (p.name === "vertex_indices" || p.name === "vertex_index")) {
            if (ids.some((id) => !Number.isInteger(id) || id < 0 || id >= vcount)) return fail("A face of the PLY file points past its vertices.");
            for (let k = 1; k + 1 < ids.length; k++) {
              tris.push(ids[0]!, ids[k]!, ids[k + 1]!);
              if (tris.length / 3 > MOST_TRIANGLES) return fail("This model has too many triangles for the viewer.");
            }
          }
        } else {
          const v = next(p.type);
          if (isVertex) {
            const at = "xyz".indexOf(p.name);
            if (at >= 0) vx![i * 3 + at] = v;
            const nat = ["nx", "ny", "nz"].indexOf(p.name);
            if (nat >= 0 && vn) vn[i * 3 + nat] = v;
          }
        }
      }
    }
    if (over) return fail("The PLY file is cut short.");
  }
  if (!vx || tris.length === 0) return fail("This PLY file has no faces (a cloud of points): there is nothing the viewer can draw.");
  const n = tris.length / 3;
  const positions = new Float32Array(n * 9);
  const normals = new Float32Array(n * 9);
  for (let t = 0; t < n; t++) {
    const tri = [0, 1, 2].map((k) => tris[t * 3 + k]!);
    const pts = tri.map((id) => [vx![id * 3]!, vx![id * 3 + 1]!, vx![id * 3 + 2]!]);
    const flat = normalOf(pts[0]!, pts[1]!, pts[2]!);
    for (let k = 0; k < 3; k++) {
      for (let c = 0; c < 3; c++) {
        positions[t * 9 + k * 3 + c] = pts[k]![c]!;
        normals[t * 9 + k * 3 + c] = vn ? vn[tri[k]! * 3 + c]! : flat[c]!;
      }
    }
  }
  return { positions, normals };
}

// ---- pictures the page makes from text ----

/** An SVG text made safe to show as a picture: its scripts, event handlers and `javascript:` addresses taken out (it
 * is only ever shown through an `<img>`, where none run, but what is saved or copied is clean too), its namespace and
 * size put in (a picture with neither does not load, or comes out tiny). None when it is not one whole `<svg>`. */
export function svgPicture(source: string): string | undefined {
  const start = source.search(/<svg[\s>]/i);
  const close = source.toLowerCase().lastIndexOf("</svg>");
  if (start < 0 || close < start) return undefined;
  let svg = source
    .slice(start, close + 6)
    .replace(/<!DOCTYPE[\s\S]*?>|<!ENTITY[\s\S]*?>/gi, "")
    .replace(/<script\b[\s\S]*?<\/script\s*>/gi, "")
    .replace(/<script\b[^>]*\/>/gi, "")
    .replace(/\s+on[a-z]+\s*=\s*("[^"]*"|'[^']*'|[^\s>]+)/gi, "")
    .replace(/(href\s*=\s*["'])\s*javascript:[^"']*/gi, "$1#");
  const open = /^<svg\b[^>]*>/i.exec(svg)![0];
  let head = open;
  if (!/\bxmlns\s*=/.test(head)) head = head.replace(/^<svg/i, '<svg xmlns="http://www.w3.org/2000/svg"');
  if (/xlink:/.test(svg) && !/xmlns:xlink/.test(head)) head = head.replace(/^<svg/i, '<svg xmlns:xlink="http://www.w3.org/1999/xlink"');
  const box = /\bviewBox\s*=\s*["']\s*[-\d.eE]+[\s,]+[-\d.eE]+[\s,]+([\d.eE]+)[\s,]+([\d.eE]+)/i.exec(head);
  const has = (a: string) => new RegExp(`\\s${a}\\s*=\\s*["'][^"']*\\d`, "i").test(head);
  if (box && !has("width") && !has("height")) head = head.replace(/^<svg/i, `<svg width="${Number(box[1])}" height="${Number(box[2])}"`);
  else if (!box && !has("width") && !has("height")) head = head.replace(/^<svg/i, '<svg width="300" height="150"');
  svg = head + svg.slice(open.length);
  return svg;
}

/** Whether a code block is a drawing to show: its fence says `svg`, or it is one whole `<svg>` element (any fence). */
export function isSvgBlock(lang: string, text: string): boolean {
  const t = text.trim();
  if (!/^<svg[\s>]/i.test(t) || !/<\/svg>$/i.test(t)) return false;
  return lang === "" || /^(?:svg|xml|html|image\/svg\+xml)$/i.test(lang);
}

/** The blob type a file is given by its name: the driver knows no PDF or model. */
export function blobType(name: string, mime?: string): string {
  const e = extOf(name);
  const table: Record<string, string> = { pdf: "application/pdf", svg: "image/svg+xml", glb: "model/gltf-binary", gltf: "model/gltf+json", stl: "model/stl", obj: "model/obj", ply: "application/octet-stream" };
  if (table[e]) return table[e]!;
  return mime && mime !== "application/octet-stream" ? mime : "application/octet-stream";
}

/** Bytes from base64 text; none when it is not. */
export function fromBase64(text: string): Uint8Array | undefined {
  return base64Bytes(text);
}

/** What a piece of text points at that the viewer can open. */
export interface Ref {
  /** A file of the project's (asked of the driver), a web address (opened in a tab: the page's policy loads no other
   * site's pictures), or the data itself. */
  how: "path" | "web" | "data";
  ref: string;
  name: string;
  kind: Kind;
}

const MADE = ".code-arena/media/";
const SHOWN = new Set<Kind>(["image", "video", "audio", "pdf", "model"]);

/** Every picture, clip, sound, PDF or 3D file a text (a tool's result, say) names: what a tool made under
 * `.code-arena/media/`, the addresses of markdown pictures and links, web addresses, and `data:` addresses. In the
 * order first said, each once, at most `most`. */
export function mediaIn(text: string, most = 12): Ref[] {
  const found: { at: number; r: Ref }[] = [];
  const put = (at: number, ref: string, how: Ref["how"], alt?: string) => {
    const name = how === "data" ? alt || "media" : alt && how !== "web" && kindOf(alt) !== "other" ? alt : fileName(ref);
    const mime = how === "data" ? /^data:([^;,]+)/i.exec(ref)?.[1] : undefined;
    const kind = kindOf(name, mime);
    if (!SHOWN.has(kind) || found.some((f) => f.r.ref === ref)) return;
    found.push({ at, r: { how, ref, name, kind } });
  };
  for (const sep of ["/", "\\"]) {
    const mark = MADE.replaceAll("/", sep);
    for (let at = text.indexOf(mark); at >= 0; at = text.indexOf(mark, at + 1)) {
      const name = /^[\w.-]+/.exec(text.slice(at + mark.length))?.[0]?.replace(/\.+$/, "") ?? "";
      if (name.includes(".") && !name.startsWith(".")) put(at, MADE + name, "path");
    }
  }
  for (const m of text.matchAll(/!?\[([^\]\n]*)\]\(\s*<?([^)\s>]+)>?(?:\s+"[^"]*")?\s*\)/g)) {
    const [alt, to] = [m[1]!, m[2]!];
    if (/^data:/i.test(to)) put(m.index!, to, "data", alt && kindOf(alt) !== "other" ? alt : undefined);
    else if (/^https?:\/\//i.test(to)) put(m.index!, to, "web");
    else if (!/^[a-z][a-z0-9+.-]*:/i.test(to) && !to.startsWith("/") && !to.includes("..")) put(m.index!, to.replace(/^\.\//, ""), "path", alt);
  }
  for (const m of text.matchAll(/data:(?:image|video|audio)\/[\w.+-]+;base64,[A-Za-z0-9+/=]+|data:application\/pdf;base64,[A-Za-z0-9+/=]+/g)) put(m.index!, m[0], "data");
  for (const m of text.matchAll(/https?:\/\/[^\s<>"')\]]+/g)) put(m.index!, m[0], "web");
  return found.sort((a, b) => a.at - b.at).slice(0, most).map((f) => f.r);
}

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
}

const IMAGES = ["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "ico", "svg"];
const VIDEOS = ["mp4", "webm", "mov", "m4v", "ogv"];
const AUDIOS = ["mp3", "wav", "ogg", "oga", "m4a", "flac", "opus", "aac"];
const MODELS = ["stl", "obj", "glb", "gltf", "ply", "3mf", "fbx"];
/** The 3D formats the viewer draws itself; the others are offered for download. */
export const DRAWN = ["stl", "obj"];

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

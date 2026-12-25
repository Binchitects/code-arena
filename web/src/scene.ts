// The small scene of the season in an empty page, without its drawing: what the driver says of it, where it stands, its
// steps and its movement. The same rules as the window's (crates/ca-native/src/scenes.rs; docs/scenes.md): at rest it is
// a still picture and no timer runs. No imports, so a test runs it as it is.

export type Kind = "build" | "color" | "light" | "release" | "fly" | "scatter";
export type Piece = { svg: string; x: number; y: number; w: number; h: number; tint?: string | null };
export type Moves = { kind: Kind; count?: number; speed: number; area?: [number, number, number, number]; color?: string | null; pieces?: number[]; reach?: [number, number] };
export type Art = { format: number; toy: Kind; canvas: { width: number; height: number }; pieces: Piece[]; steps: number[][]; still: number; move: Moves };
/** The driver's `scene`, when it has one. */
export type Scene = { day: string; id: string; name: string; art: Art; toy: boolean; chosen: boolean };

const WIDTH = 420;
const HEIGHT = 160;
/** What stays free between a scene and the words. */
const APART = 12;
/** The ticks (tenths of a second) it moves while the pointer is over it, and after a press. */
export const HOVER = 120;
export const PRESS = 20;
const ARRIVE = 5;
const FADE = 6;
export const TICK = 100;

/** The scene a `scene` message brings, or none: also for one this page cannot draw. */
export function sceneOf(m: any): Scene | undefined {
  const a = m?.art;
  const n = Array.isArray(a?.pieces) ? a.pieces.length : 0;
  const steps = Array.isArray(a?.steps) && a.steps.length > 0 && a.steps.every((s: unknown) => Array.isArray(s) && s.every((p) => Number.isInteger(p) && p >= 0 && p < n));
  if (typeof m?.id !== "string" || a?.format !== 1 || !n || !steps || !a.steps[a.still] || !a.move) return undefined;
  if (!(a.canvas?.width > 0 && a.canvas?.height > 0)) return undefined;
  if (!a.pieces.every((p: any) => typeof p?.svg === "string" && [p.x, p.y, p.w, p.h].every(Number.isFinite))) return undefined;
  return { day: String(m.day ?? ""), id: m.id, name: String(m.name ?? ""), art: a, toy: m.toy === true, chosen: m.chosen === true };
}

/** What the page asks with: its own day, hour, time zone and languages. */
export function asking(now: Date, zone: string, languages: readonly string[]) {
  const two = (n: number) => String(n).padStart(2, "0");
  const day = `${now.getFullYear()}-${two(now.getMonth() + 1)}-${two(now.getDate())}`;
  return { type: "scene_ask", day, hour: now.getHours(), zone, languages: languages.slice(0, 16) };
}

/** What the settings and the system say of motion and contrast. */
export type Wants = { less: boolean; plain: boolean };
/** Before the settings are known: as if both were asked for, so that nothing comes by itself that they keep away. */
export const UNKNOWN: Wants = { less: true, plain: true };

/** What a `settings` message says of them; the theme in force is asked apart (scene-view.tsx). A value that a
 * project's file set counts as asked for: what the person set for themselves is not known then, and a folder they
 * opened does not get to say that more may move or that less contrast will do. */
export function wantsOf(m: any): Wants {
  const own = (key: string) => {
    const from = m?.sources?.[key];
    return typeof from !== "string" || from === m?.files?.user || from === "flag" || from === "managed" || from.startsWith("env:");
  };
  const asks = (key: string, value: string) => m?.values?.[key] === value || !own(key);
  return { less: asks("workbench.reduceMotion", "on"), plain: asks("codeArena.accessibility.contrast", "more") };
}

/** Whether a scene is shown: not while the person wants none (`quiet`), and with less motion or more contrast wanted
 * only one they chose. */
export const shows = (s: Scene | undefined, w: Wants, quiet = false): s is Scene => !!s && !quiet && (s.chosen || !(w.less || w.plain));

/** Whether the person wants none on `day`: `not` is that day, or `told` (none until they say). */
export const quietOn = (not: string, day: string) => not === "told" || (not !== "" && not === day);

/** Whether a scene the driver says again is the one shown already: it then stays as it is, moving or at its step. */
export const same = (a: Scene | undefined, b: Scene | undefined) => a === b || (!!a && !!b && a.id === b.id && a.toy === b.toy && a.chosen === b.chosen && a.day === b.day);

/** What an answer of the driver depends on: asked again only when some of it is another. */
export function askedFor(m: { day: string; hour: number }, not: string, values: any): string {
  const set = ["show", "region", "days", "pick"].map((k) => values?.[`codeArena.scenes.${k}`] ?? null);
  return JSON.stringify([m.day, m.hour, not, set]);
}

export type Box = { x: number; y: number; width: number; height: number };
export type Strip = { x: number; y: number; share: number };

/** The smallest share of its own size a scene is drawn at, where the room is low. */
const SMALLEST = 0.6;

/** Where the scene stands in a place of this size whose words are at `words`: at the foot of the larger room over or
 * under them, in the middle, smaller where the room is narrow or low. None where neither has room for the smallest. */
export function stripIn(width: number, height: number, words?: Box): Strip | undefined {
  const above = words?.y ?? 0;
  const below = height - (words ? words.y + words.height : 0);
  const [room, foot] = below >= above ? [below, height] : [above, above - APART];
  if (width < 300) return undefined;
  const share = Math.floor(Math.min(1, width / WIDTH, (room - APART - 4) / HEIGHT) * 20 + 1e-9) / 20;
  if (share < SMALLEST) return undefined;
  return { x: Math.round((width - WIDTH * share) / 2), y: Math.round(foot - HEIGHT * share), share };
}

/** How far a movement is: ticks since it began, until it ends (0: at rest), since what the last press brought began to
 * come, and what is left of what a press gave. */
export type Run = { gone: number; left: number; came: number; press: number };
export const REST: Run = { gone: 0, left: 0, came: ARRIVE, press: 0 };

export function moved(r: Run, ticks: number, press: boolean): Run {
  const from = r.left === 0 ? REST : r;
  return { ...from, left: Math.max(from.left, ticks), ...(press ? { came: 0, press: ticks } : {}) };
}

export function ticked(r: Run): Run {
  if (r.left <= 1) return REST;
  return { gone: r.gone + 1, left: r.left - 1, came: Math.min(r.came + 1, ARRIVE), press: Math.max(0, r.press - 1) };
}

/** The pointer left it: only what a press began goes on. */
export const left = (r: Run): Run => (r.left <= r.press ? r : r.press === 0 ? REST : { ...r, left: r.press });

/** The step after `step`, the first after the last, and the pieces it brings. */
export function next(art: Art, step: number): { step: number; fresh: number[] } {
  const to = (step + 1) % art.steps.length;
  return { step: to, fresh: art.steps[to]!.filter((p) => !art.steps[step]!.includes(p)) };
}

const part = (n: number) => n - Math.floor(n);
const spread = (n: number) => part(n * 0.618033988749895);
const strength = (r: Run) => Math.min(r.gone, r.left, FADE) / FADE;

/** Where a piece is now, from its place, in the scene's own pixels. */
export function offset(art: Art, n: number, run: Run, fresh: readonly number[]): [number, number] {
  const p = art.pieces[n]!;
  const m = art.move;
  let [x, y] = [0, 0];
  if (run.left > 0 && run.came < ARRIVE && fresh.includes(n)) {
    // What is built is set down, what is let go rises; a colour and a light are there at once.
    const far = 1 - run.came / ARRIVE;
    y += far * far * (art.toy === "build" ? -12 : art.toy === "release" ? 22 : 0);
  }
  if (run.left > 0 && m.pieces?.includes(n)) {
    const [dx, dy] = sway(m, n, run.gone);
    x += dx * strength(run);
    y += dy * strength(run);
  }
  const within = (at: number, side: number, whole: number) => Math.min(Math.max(at, 0), whole - side);
  return [within(p.x + x, p.w, WIDTH) - p.x, within(p.y + y, p.h, HEIGHT) - p.y];
}

function sway(m: Moves, n: number, tick: number): [number, number] {
  const [x, y] = m.reach ?? [0, 0];
  if (m.kind === "fly") {
    const turn = 2 * Math.PI * ((tick * m.speed) / 100 + 0.37 * n);
    return [x * Math.sin(turn), y * Math.sin(turn * 2)];
  }
  if (m.kind === "light") {
    const beat = Math.floor((tick * m.speed) / 10) + 7 * n;
    const one = (k: number) => Math.round(spread(beat * 2 + k) * 2 - 1);
    return [x * one(0), y * one(1)];
  }
  return [0, 0];
}

export type Dot = { x: number; y: number; radius: number; seen: number };

/** The dots that fall or rise at a tick: none at rest, and the same ones each time. */
export function dots(art: Art, run: Run): Dot[] {
  const m = art.move;
  if (run.left === 0 || !m.area || (m.kind !== "scatter" && m.kind !== "release")) return [];
  const [x, y, w, h] = m.area;
  const seconds = run.gone / 10;
  return Array.from({ length: Math.min(m.count ?? 0, 40) }, (_, n) => {
    const gone = part(n * 0.5698402909980532 + (seconds * m.speed * (0.7 + 0.6 * spread(n))) / h);
    const radius = 1 + 0.8 * spread(n + 5);
    const side = 3 * Math.sin(seconds * 1.3 + n);
    const edge = Math.min(1, Math.min(gone, 1 - gone) * 8);
    return {
      x: Math.min(Math.max(x + part(n * 0.7548776662466927) * w + side, x + radius), x + w - radius),
      y: y + (m.kind === "release" ? 1 - gone : gone) * h,
      radius,
      seen: 0.75 * edge * strength(run),
    };
  });
}

/** A piece as a picture's address. */
export const address = (svg: string) => `data:image/svg+xml,${encodeURIComponent(svg)}`;

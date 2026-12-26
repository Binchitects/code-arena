// What a person may do with the row on the screen, and what is said where they may not: worked out of how the row is
// reached, what the computer serves this phone, what this phone may do there, and how an Arena chat stands.
import type { Row } from "./rows.ts";
import { clock } from "./when.ts";

export type Side = { known?: boolean; away?: boolean; since?: number; refused?: boolean; name?: string };
export type App = {
  computer: Side;
  arena: Side;
  computers: { id: string; name: string; shown?: boolean }[];
  can: string[];
  rights: string[];
  top?: string;
  whileWorking: "steer" | "queue";
  newer?: string;
  version: string;
};

export type ArenaState = { state: string; model?: string; by?: string; text?: string; write: boolean; again?: boolean; keep?: boolean };

/** How the open row is followed. */
export type Open = {
  row: string;
  /** `asked`: nothing came yet; `followed`: what happens in it is told; `read`: a page of it, once; `none`: nothing. */
  how: "asked" | "followed" | "read" | "none";
  /** Where what is shown came from. */
  way?: "computer" | "arena" | "kept";
  title?: string;
  folder?: string;
  write: boolean;
  why?: string;
  error?: string;
  /** When what is shown was read. */
  at?: number;
  /** The computer went away while it worked: since when. */
  lost?: number;
  arena?: ArenaState;
};

const RIGHTS = ["look", "answer", "work"];
/** Whether the phone has this right on the computer; each holds those before it. */
export const has = (app: Pick<App, "rights">, right: "look" | "answer" | "work"): boolean => app.rights.some((r) => RIGHTS.indexOf(r) >= RIGHTS.indexOf(right));

/** Whether the computer is there and serves this word. */
export const serves = (app: Pick<App, "computer" | "can">, word: string): boolean => app.computer.known === true && app.computer.away !== true && app.can.includes(word);

export const pcName = (app: Pick<App, "computer">): string => app.computer.name?.trim() || "the computer";
const first = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

/** Whether the row is told as it happens; else a page of it is read. */
export function follows(app: App, row: Pick<Row, "way" | "follow"> | undefined): boolean {
  if (row?.way === "arena") return true;
  return serves(app, "follow") && row?.way !== "kept" && row?.follow !== false;
}

export type Box = {
  /** The box is there: words can be written and are kept, whether they can go now or not. */
  there: boolean;
  /** They can go now. */
  goes: boolean;
  /** Why not, or by which way they go. */
  says?: string;
  /** The row's own queue can be used. */
  queue: boolean;
  stop: boolean;
};

const NO: Box = { there: false, goes: false, queue: false, stop: false };

/** The box under the open row. `through`: a chat is seen to go through Arena, so Arena has answered. */
export function boxOf(app: App, row: Row | undefined, open: Open | undefined, mode: string | undefined, through: boolean): Box {
  if (!open) return NO;
  const pc = first(pcName(app));
  const way = open.how === "followed" ? (open.way ?? row?.way) : row?.way;
  if (open.lost !== undefined) return { ...NO, there: true, says: `${pc} is away. What you write is kept here until it is back.` };
  if (way === "arena") {
    const a = open.arena;
    const synced = !!row?.folder;
    const says = a?.text || open.why || (synced ? "Through Arena: no files, no commands." : undefined);
    if (open.how !== "followed") return { ...NO, there: true, says };
    const goes = a ? a.write : open.write;
    return { there: goes || !!a?.again || !!a?.keep, goes, says, queue: true, stop: true };
  }
  if (way === "kept" || app.computer.away) {
    if (!app.computer.known && !app.arena.known) return NO;
    // That a chat is on the computer alone is known where Arena shows its chats and this is none of them, or where
    // there is no Arena here; with Arena away too, or not heard yet, only that the computer is away.
    const only = !app.arena.known || (through && !app.arena.away && !app.arena.refused);
    const where = !row?.folder ? "Arena is away" : only ? `This chat is on ${pcName(app)} only` : `${pc} is away`;
    return { ...NO, there: true, says: `${where}. What you write is kept here until it is back.` };
  }
  if (!app.can.includes("send")) return { ...NO, says: row?.write ? undefined : row?.why };
  const stop = has(app, "answer") && open.how === "followed";
  if (mode === "yolo") return { ...NO, stop, says: `This chat does everything without asking, so it is written in on ${pcName(app)} only.` };
  if (!has(app, "work")) return { ...NO, stop, says: `This phone may not write here. It can be changed on ${pcName(app)}, in Settings, Phones.` };
  if (row && !row.write && open.how !== "followed") return { ...NO, says: row.why ?? `This can only be read here. Write on ${pcName(app)}.` };
  if (open.how === "followed" && !open.write) return { ...NO, stop, says: open.why ?? `This can only be read here. Write on ${pcName(app)}.` };
  if (open.how !== "followed") return { ...NO, there: open.how === "asked" };
  return { there: true, goes: true, queue: app.can.includes("queue"), stop };
}

/** The state under a chat's title. */
export function stateLine(row: Row | undefined, open: Open, at: { running: boolean; words: string; waits: boolean }): string {
  if (open.lost !== undefined) return `No line since ${clock(open.lost)}; it goes on there`;
  if (at.waits) return "Waits for you";
  if (at.running) return `Working ${at.words}`;
  if (open.how === "read" && open.way === "kept") return "Kept on this phone";
  if (row?.state === "failed") return "Failed";
  if (row?.state === "interrupted") return "Interrupted";
  if (row?.state === "stopped") return "Stopped";
  // Whose turns are followed here is seen to rest, whatever the list last said.
  if (row?.state === "working") return open.how === "followed" ? "" : "Working";
  if (row?.state === "waiting") return "Waits for you";
  if (row?.state === "done") return "Done";
  return "";
}

/** The line at the top: what the engine says is wrong, and what of Arena follows from it. `through`: a chat is seen
 * to go through Arena, so Arena has answered: "through Arena" is promised only then, never while it was not heard yet. */
export function topLine(app: App, through: boolean): string | undefined {
  const arena = app.arena.known === true;
  if (!app.top) {
    // The engine names the computer's trouble and a key that is not taken; that Arena alone is away it does not say.
    if (!arena || !app.arena.away) return undefined;
    return app.arena.since === undefined ? "Arena is away." : `Arena is away since ${clock(app.arena.since)}.`;
  }
  if (!app.computer.known || !app.computer.away || /Arena/.test(app.top) || !arena) return app.top;
  if (app.arena.refused) return `${app.top} Arena does not take this phone's key any more.`;
  if (app.arena.away) return `${app.top} Arena does not answer either.`;
  return through ? `${app.top} Chats go through Arena.` : app.top;
}

/** What can be done about the line at the top: ask again for what is away, sign in where the key is not taken. */
export function topWays(app: App): { again: boolean; signIn: boolean } {
  const signIn = app.arena.known === true && app.arena.refused === true;
  const away = (app.computer.known === true && app.computer.away === true) || (app.arena.known === true && app.arena.away === true);
  return { again: away || !signIn, signIn };
}

/** Why words did not go, where the line over the box does not begin with the same words already. */
export const saidToo = (says: string | undefined, said: string | undefined): string | undefined =>
  said && !(says ?? "").startsWith(said.replace(/\.$/, "")) ? said : undefined;

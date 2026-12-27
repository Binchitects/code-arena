// The status bar's words and what the search is of: whom the phone is with, and only what was told of it.
import { type App, arenaAnswers, pcName } from "./may.ts";
import type { List } from "./rows.ts";
import { WITH } from "./signs.ts";

/** The first cell: the computer, that it is away, or Arena where the phone has no computer. */
export function cellOf(app: Pick<App, "computer" | "arena">): { sign: string; words: string; away: boolean } {
  const [name, away] = app.computer.known ? [app.computer.name || "The computer", app.computer.away === true] : ["Arena", app.arena.away === true];
  return { sign: away ? WITH.away : app.computer.known ? WITH.computer : WITH.arena, words: away ? `${name} away` : name, away };
}

/** Whether chats go through Arena because the computer is away. */
export const insteadArena = (app: Pick<App, "computer" | "arena">): boolean => app.computer.known === true && app.computer.away === true && arenaAnswers(app);

/** How many run and how many wait for the person; none of a list that is the kept copy. */
export function countsOf(app: Pick<App, "computer">, list: Pick<List, "there" | "old" | "rows">): { running: number; waits: number } {
  if (!list.there || list.old || app.computer.away) return { running: 0, waits: 0 };
  const of = (state: string) => list.rows.filter((r) => r.state === state).length;
  return { running: of("working"), waits: of("waiting") };
}

/** What the search looks through, as its field says it. Arena itself is not asked: of its chats the phone looks through
 * their names and what it keeps of them. */
export const searchWords = (app: Pick<App, "computer">): string => (app.computer.known && !app.computer.away ? `Search ${pcName(app)}` : "Search what is kept here");

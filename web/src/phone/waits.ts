// What is said of a message that waits, under its words: whose it is, and what of it is otherwise than when it was
// written. In words for somebody who never saw the program's own list (`queue.ts`), which has less room.
import { type Row, type Waiting, notesOf } from "../queue.ts";

/** `phone`: the paired phone it was written on, by its name; none: it was written on the computer `pc`. Two phones may
 * have one name, so none is called "this phone". An Arena chat's queue (`pc` undefined) is this phone's own. */
export function wordsOf(row: Row, item: Waiting | undefined, pc: string | undefined): string {
  const phone = typeof item?.phone === "string" ? item.phone.trim() : "";
  const whose = pc === undefined ? "" : `From ${phone || pc}`;
  return [whose, notesOf({ ...row, again: false }), row.again && "was cut off when Code Arena closed"].filter(Boolean).join(" · ");
}

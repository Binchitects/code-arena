// Whether the thread is followed to its end as it grows. No imports: a test reads it.

/** How near its end (in pixels) the thread is taken to be at it. */
const NEAR = 60;

/** Whether the thread is followed from now on, told at each scroll by how far its end is (`left`), how tall it was when it
 * was last put at its end (`put`) and how tall it is (`now`). Away from its end, it is the person who moved only while it
 * is as tall as then: a scroll is told a frame late, and what came or went meanwhile (a question's card, a picture, the
 * lines under each message as a turn begins) moves the end and the thread with nobody having touched it. */
export function follows(was: boolean, left: number, put: number, now: number): boolean {
  return left < NEAR || (was && put !== now);
}

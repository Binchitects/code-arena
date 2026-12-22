import assert from "node:assert/strict";
import test from "node:test";
import { IDLE_MS, InFront, type Times } from "./in-front.ts";

function clock() {
  let now = 0;
  let due: { at: number; f: () => void } | undefined;
  const times: Times = {
    now: () => now,
    setTimeout: (f, ms) => (due = { at: now + ms, f }),
    clearTimeout: () => (due = undefined),
  };
  const pass = (ms: number) => {
    const end = now + ms;
    while (due && due.at <= end) {
      const d = due;
      due = undefined;
      now = d.at;
      d.f();
    }
    now = end;
  };
  return { times, pass };
}

test("the session is told once when the person comes, goes, or uses the page no more", () => {
  const { times, pass } = clock();
  const said: boolean[] = [];
  const seat = new InFront((f) => said.push(f) > 0, true, times);
  seat.connected();
  assert.deepEqual(said, [true]);
  pass(IDLE_MS - 1);
  seat.used();
  pass(IDLE_MS - 1);
  assert.deepEqual(said, [true], "used meanwhile");
  pass(1);
  assert.deepEqual(said, [true, false], "nothing for two minutes");
  seat.used();
  seat.used();
  seat.window(false);
  assert.deepEqual(said, [true, false, true, false]);
  pass(10 * IDLE_MS);
  assert.equal(said.length, 4, "nothing ticks while they are away");
});

test("what could not be said is said once the session is connected", () => {
  const { times } = clock();
  const said: boolean[] = [];
  let open = false;
  const seat = new InFront((f) => open && said.push(f) > 0, false, times);
  seat.window(true);
  assert.deepEqual(said, []);
  open = true;
  seat.connected();
  assert.deepEqual(said, [true]);
  seat.connected();
  assert.deepEqual(said, [true, true], "another session is told too");
});

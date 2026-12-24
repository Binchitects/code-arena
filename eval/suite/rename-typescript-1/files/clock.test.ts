import assert from "node:assert/strict";
import { test } from "node:test";
import { fixedClock, ageInMinutes } from "./clock.ts";
import { recent } from "./feed.ts";
import { label } from "./label.ts";

const clock = fixedClock(600000);

test("minutes behind the clock", () => {
  assert.equal(clock.readNow(), 600000);
  assert.equal(ageInMinutes(clock, 480001), 1);
  assert.equal(label(clock, 480000), "2 minutes ago");
  assert.equal(label(clock, 599999), "just now");
});

test("the recent ones", () => {
  assert.deepEqual(recent(clock, [0, 540000, 590000, 700000], 5), [590000, 540000]);
});

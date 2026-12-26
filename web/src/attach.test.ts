import assert from "node:assert/strict";
import { test } from "node:test";
import {
  MOST_SENT,
  NO_LIMITS,
  PICTURES_ALONE,
  type Upload,
  attachmentsOf,
  base64,
  busy,
  limitsAfter,
  limitsOf,
  lineOf,
  offered,
  sightOf,
  sizeText,
  sizes,
  uploadsAfter,
  uploadsLost,
  uploadsOf,
  withPictures,
} from "./attach.ts";
import { fromStored, request } from "./thread.ts";

const up = (over: Partial<Upload> = {}): Upload => ({ key: "a-p1", name: "shot.png", size: 2048, thumb: "", pct: 0, ...over });

test("pictures are offered with Arena or where the session says so, and an older session offers none without it", () => {
  assert.equal(offered(NO_LIMITS), false);
  assert.equal(offered(limitsOf(undefined)), false);
  assert.equal(offered(limitsOf({ arena: false, most_bytes: 5 })), false);
  assert.equal(offered(limitsOf({ arena: true })), true);
  assert.equal(offered(limitsOf({ arena: false, pictures: true })), true);
  assert.deepEqual(limitsAfter(limitsOf({ arena: false, pictures: true }), { arena: false, most_bytes: 9 }), { arena: false, pictures: true, most: 9 });
});

test("an upload goes on by its own key's messages alone, and ends once", () => {
  const all = [up(), up({ key: "a-p2" })];
  assert.equal(uploadsAfter(all, { type: "attach_progress", key: "other", pct: 5 }), all);
  let now = uploadsAfter(all, { type: "attach_progress", key: "a-p1", pct: 40 });
  assert.equal(lineOf(now[0]!), "Uploading 40%");
  assert.equal(now[1], all[1]);
  now = uploadsAfter(now, { type: "attached_file", key: "a-p1", id: "f1" });
  assert.deepEqual([now[0]!.id, lineOf(now[0]!), busy(now[0]!), busy(now[1]!)], ["f1", "2 KB", false, true]);
  assert.equal(uploadsAfter(now, { type: "attached_file", key: "a-p1", error: "late" }), now);
  now = uploadsAfter(now, { type: "attached_file", key: "a-p2", error: "Larger than 5 MB." });
  assert.equal(lineOf(now[1]!), "Larger than 5 MB.");
  assert.equal(lineOf(up({ id: "x", smaller: true })), "2 KB, made smaller");
});

test("what was on its way when the session was lost says so; a session started anew holds none", () => {
  const all = [up({ id: "f1" }), up({ key: "b" }), up({ key: "c", error: "bad" })];
  assert.deepEqual(uploadsLost(all, false).map((u) => [u.id, u.error?.slice(0, 14)]), [["f1", undefined], [undefined, "The connection"], [undefined, "bad"]]);
  assert.deepEqual(uploadsLost(all, true).map((u) => u.error?.slice(0, 14)), ["The connection", "The connection", "bad"]);
});

test("a message names the pictures the session has, and has words when it is given none", () => {
  const all = [up({ id: "f1" }), up({ error: "bad" })];
  assert.deepEqual(withPictures("see", all, "k"), { type: "send", text: "see", attachments: ["f1"], key: "k" });
  assert.equal(withPictures("", all, "k").text, PICTURES_ALONE);
  assert.deepEqual(withPictures("see", [], "k"), { type: "send", text: "see" });
});

test("a message's files are kept with it, live and read again, and a small copy only when it is in the message", () => {
  const files = [
    { id: "f1", name: "shot.png", size: 9, kind: "image", thumb: "data:image/png;base64,AA" },
    { id: "f2", name: "b.png", size: 9, kind: "image", thumb: "https://x.dev/track.png" },
  ];
  assert.deepEqual(attachmentsOf(files)?.map((f) => f.thumb), ["data:image/png;base64,AA", ""]);
  assert.equal(attachmentsOf([]), undefined);
  const live = request("see", 1, false, null, files);
  assert.ok(live.kind === "user" && live.attachments?.length === 2);
  assert.deepEqual(fromStored([{ role: "user", text: "see", tools: [], q: 1, attachments: files }])[0], live);
  assert.deepEqual(request("see", 1), { kind: "user", text: "see", q: 1 });
});

test("a picture's sizes go down from no more than 2048 a side, and never to nothing", () => {
  assert.deepEqual(sizes(800, 600)[0], [800, 600]);
  assert.deepEqual(sizes(8192, 4096)[0], [2048, 1024]);
  assert.deepEqual(sizes(4000, 1).at(-1)![1], 1);
  assert.ok(sizes(8192, 8192).at(-1)![0] < 200);
});

test("base64 is as the platform's, whatever the length, and a line with the most sent is under 1 MiB", () => {
  for (const n of [0, 1, 2, 3, 0x6000 - 1, 0x6000, 0x6000 + 1, 100_000]) {
    const bytes = Uint8Array.from({ length: n }, (_, i) => (i * 7) & 255);
    assert.equal(base64(bytes), Buffer.from(bytes).toString("base64"));
  }
  assert.ok(JSON.stringify({ type: "attach", key: "k".repeat(40), name: "n".repeat(500), mime: "image/jpeg", data: "A".repeat(Math.ceil(MOST_SENT / 3) * 4) }).length < 1024 * 1024);
});

test("a size is said short", () => {
  assert.deepEqual([512, 2458, 20 * 1024 * 1024].map(sizeText), ["512 B", "2.4 KB", "20 MB"]);
});

test("a line is said of a model that takes no pictures, and of one whose list says so, and of no other", () => {
  assert.deepEqual(
    [{ id: "m", vision: false }, { id: "m", vision: false, vision_unsaid: true, vision_listed: false }].map(sightOf),
    ["m cannot see images: it gets their names only.", "m's list says it does not see images. They are sent to find out."],
  );
  assert.deepEqual([{ id: "m", vision: false, vision_unsaid: true }, { id: "m", vision: true }, { id: "m" }, undefined].map(sightOf), ["", "", "", ""]);
});

test("a question's files go back in the box as the session has them, to be sent with its words changed", () => {
  const file = { id: "f1", name: "shot.png", size: 2048, kind: "image", thumb: "" };
  const back = uploadsOf([file, { ...file, id: "" }], () => "a-p9");
  assert.deepEqual(back.map((u) => [u.key, lineOf(u), busy(u)]), [["a-p9", "2 KB", false]]);
  assert.deepEqual(withPictures("again", back, "k").attachments, [{ id: "f1", name: "shot.png", size: 2048, kind: "image" }], "named whole, for a session started since");
});

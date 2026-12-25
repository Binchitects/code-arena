import assert from "node:assert/strict";
import { test } from "node:test";
import { themeRows } from "./theme-rows.ts";

test("following the system first, then light, dark and high contrast, yours after them", () => {
  const rows = themeRows(
    [
      { name: "Mine", kind: "dark", from: "/home/me/themes/mine.json" },
      { name: "Nord", kind: "dark" },
      { name: "Light High Contrast", kind: "hcLight" },
      { name: "Nord Light", kind: "light" },
    ],
    "",
  );
  assert.deepEqual(rows.map((r) => [r.label, r.group]), [
    ["Follow the System", ""],
    ["Nord Light", "light themes"],
    ["Nord", "dark themes"],
    ["Light High Contrast", "high contrast themes"],
    ["Mine", "your dark themes"],
  ]);
  assert.equal(rows[0]!.name, undefined);
  assert.deepEqual(themeRows([{ name: "Nord", kind: "dark" }], " NOR").map((r) => r.label), ["Nord"]);
});

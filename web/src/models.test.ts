import assert from "node:assert/strict";
import { test } from "node:test";
import { listedModels } from "./models.ts";

test("a message's model list is taken; one that lists none keeps the list there was", () => {
  assert.deepEqual(listedModels({ models: ["qwen", "local:m1"] }), ["qwen", "local:m1"]);
  assert.deepEqual(listedModels({ models: ["qwen", 3, ""] }), ["qwen"]);
  for (const m of [{}, { models: [] }, { models: "qwen" }, { models: [null] }]) assert.equal(listedModels(m), undefined);
});

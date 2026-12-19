import assert from "node:assert/strict";
import { test } from "node:test";
import { FORM, NO_ACCOUNT, accountOf, codeMessage, keyWords, providerMessage, providerReply, providersOf, signInAfter, signInMessage, signedOutWords } from "./account.ts";

test("the account as the driver says it", () => {
  assert.deepEqual(accountOf({ type: "account", signed_in: true, name: "Ali", user: "ali", host: "arena.example", url: "https://arena.example/", admin: true, problem: null }), {
    signedIn: true,
    name: "Ali",
    user: "ali",
    host: "arena.example",
    url: "https://arena.example/",
    admin: true,
    problem: "",
  });
  assert.deepEqual(accountOf({ signed_in: false }), { ...NO_ACCOUNT });
  assert.equal(accountOf({ signed_in: true, problem: "Arena refused the key: x" }).problem, "Arena refused the key: x");
  assert.deepEqual(accountOf(undefined), NO_ACCOUNT);
});

test("the sign-in line needs an address, a user and a password, and trims the first two only", () => {
  const ok = signInMessage(" https://arena.example ", " ali ", " pass word ");
  assert.ok(ok.ok);
  assert.deepEqual(ok.msg, { type: "sign_in", url: "https://arena.example", user: "ali", password: " pass word " });
  assert.ok(!signInMessage("", "a", "b").ok);
  assert.ok(!signInMessage("u", " ", "b").ok);
  assert.ok(!signInMessage("u", "a", "").ok);
  const code = codeMessage(" 123456 ");
  assert.ok(code.ok);
  assert.deepEqual(code.msg, { type: "sign_in_code", code: "123456" });
  assert.ok(!codeMessage("  ").ok);
});

test("the sign-in follows the driver's answers", () => {
  const asked = { ...FORM, step: "working" as const, url: "https://a.example", user: "ali" };
  const two = signInAfter(asked, { type: "sign_in", status: "2fa", error: null, url: "https://a.example/", user: "ali" });
  assert.equal(two.step, "code");
  assert.equal(two.error, "");
  // A wrong code: another may be tried.
  const wrong = signInAfter(two, { type: "sign_in", status: "2fa", error: "That code did not work.", url: "https://a.example/", user: "ali" });
  assert.deepEqual([wrong.step, wrong.error], ["code", "That code did not work."]);
  const bad = signInAfter(asked, { type: "sign_in", status: "error", error: "Wrong user name or password.", url: "https://a.example/", user: "ali" });
  assert.deepEqual([bad.step, bad.error, bad.done], ["form", "Wrong user name or password.", false]);
  const ok = signInAfter(two, { type: "sign_in", status: "ok", error: null, url: "https://a.example/", user: "ali" });
  assert.deepEqual([ok.step, ok.done, ok.error], ["form", true, ""]);
  // Anything else leaves it.
  assert.equal(signInAfter(asked, { type: "notice", text: "x" }), asked);
});

test("a sign-in refused while a turn runs is said, and the form is given back", () => {
  const asked = { ...FORM, step: "working" as const };
  const r = signInAfter(asked, { type: "refused", of: "sign_in", reason: "sign in" });
  assert.equal(r.step, "form");
  assert.match(r.error, /Wait for the answer, or stop it, to sign in/);
  assert.equal(signInAfter({ ...FORM, step: "working" }, { type: "refused", of: "sign_in_code", reason: "sign in" }).step, "code");
  // A refusal of something else is not the sign-in's.
  assert.equal(signInAfter(asked, { type: "refused", of: "rewind" }), asked);
});

test("sign-out words", () => {
  assert.match(signedOutWords({ revoked: true }), /revoked/);
  assert.match(signedOutWords({ revoked: false }), /forgotten on this computer/);
  assert.equal(signedOutWords({ revoked: false, error: "Arena did not take it." }), "Arena did not take it.");
});

const listed = {
  type: "providers",
  allowed: true,
  items: [
    { name: "anthropic", kind: "anthropic", url: "https://api.anthropic.com", key: "env", key_env: "ANTHROPIC_API_KEY", models: ["a", "b"], more: 3 },
    { name: "mine", kind: "openai", url: "http://localhost:8000/v1", key: "none", models: [], more: 0 },
  ],
  known: [{ name: "anthropic", kind: "anthropic", url: "https://api.anthropic.com", key_env: "ANTHROPIC_API_KEY", about: "Claude" }],
};

test("providers are read, with where each key comes from and never a key", () => {
  const p = providersOf(listed);
  assert.equal(p.allowed, true);
  assert.equal(p.items.length, 2);
  assert.equal(keyWords(p.items[0]), "key read from ANTHROPIC_API_KEY");
  assert.equal(keyWords(p.items[1]), "no key");
  assert.equal(providersOf({ allowed: false }).allowed, false);
  assert.deepEqual(providersOf(null).items, []);
});

test("provider_add: a known one may go without a key; its key goes under api_key; another needs an address and an API", () => {
  const { known } = providersOf(listed);
  const a = providerMessage("anthropic", "", "", "sk-ant-secret", known);
  assert.ok(a.ok);
  assert.deepEqual(a.msg, { type: "provider_add", name: "anthropic", api_key: "sk-ant-secret" });
  assert.equal("key" in a.msg, false);
  const noKey = providerMessage("anthropic", "", "", "", known);
  assert.ok(noKey.ok);
  assert.deepEqual(noKey.msg, { type: "provider_add", name: "anthropic" });
  const own = providerMessage("local", "openai", " http://localhost:11434/v1 ", "k", known);
  assert.ok(own.ok);
  assert.deepEqual(own.msg, { type: "provider_add", name: "local", url: "http://localhost:11434/v1", kind: "openai", api_key: "k" });
  assert.ok(!providerMessage("local", "openai", "", "k", known).ok);
  assert.ok(!providerMessage("local", "", "http://x", "k", known).ok);
  assert.ok(!providerMessage("", "openai", "http://x", "", known).ok);
  assert.ok(!providerMessage("bad name!", "openai", "http://x", "", known).ok);
});

test("the answers to adding and removing a provider say no key", () => {
  assert.deepEqual(providerReply({ type: "provider_added", name: "local", ok: true, models: 3 }), { ok: true, text: "local was added: 3 models." });
  assert.deepEqual(providerReply({ type: "provider_added", name: "local", ok: false, error: "it did not list its models" }), { ok: false, text: "local was not added: it did not list its models" });
  assert.deepEqual(providerReply({ type: "provider_removed", name: "local", ok: true }), { ok: true, text: "local was removed with its key." });
  assert.equal(providerReply({ type: "notice" }), null);
});

// The person's accounts, with no page in it: the Arena signed in to (`account`, `sign_in`, `sign_in_code`, `sign_out`)
// and the providers of their own (`providers`, `provider_add`, `provider_remove`). `account-view.tsx` draws it.
//
// The driver's sign-in is Arena's own: a user name and password, then the authenticator's code when the account has a
// second factor. There is no device-code flow. A password, a code or a key is only ever in a field of the form until the
// line is sent: it is not kept in a store, a signal, a notice or a log, and the driver never says it back.

export type Account = { signedIn: boolean; name: string; user: string; host: string; url: string; admin: boolean; problem: string };

export const NO_ACCOUNT: Account = { signedIn: false, name: "", user: "", host: "", url: "", admin: false, problem: "" };

const str = (v: unknown): string => (typeof v === "string" ? v : "");

export function accountOf(m: unknown): Account {
  const x = (m ?? {}) as Record<string, unknown>;
  return { signedIn: x.signed_in === true, name: str(x.name), user: str(x.user), host: str(x.host), url: str(x.url), admin: x.admin === true, problem: str(x.problem) };
}

/** Where the sign-in stands. `working`: a line was sent and no answer has come. */
export type SignIn = { step: "form" | "code" | "working"; error: string; url: string; user: string; done: boolean };

export const FORM: SignIn = { step: "form", error: "", url: "", user: "", done: false };

/** The page's sign-in after a line of the driver's: the answer to a sign-in, a refusal of one, a sign-out. */
export function signInAfter(was: SignIn, m: unknown): SignIn {
  const x = (m ?? {}) as { type?: unknown; status?: unknown; error?: unknown; url?: unknown; user?: unknown; of?: unknown; reason?: unknown };
  if (x.type === "sign_in") {
    const url = str(x.url) || was.url;
    const user = str(x.user) || was.user;
    if (x.status === "ok") return { step: "form", error: "", url, user, done: true };
    if (x.status === "2fa") return { step: "code", error: str(x.error), url, user, done: false };
    return { step: "form", error: str(x.error) || "Arena did not sign you in.", url, user, done: false };
  }
  // Said while a turn runs: the sign-in did not start, and nothing is waiting for a code.
  if (x.type === "refused" && typeof x.of === "string" && /^sign_(in|in_code|out)$/.test(x.of)) {
    return { ...was, step: was.step === "working" ? (x.of === "sign_in_code" ? "code" : "form") : was.step, error: str(x.reason) ? `Wait for the answer, or stop it, to ${str(x.reason)}.` : "Not now: a turn is running." };
  }
  return was;
}

/** The `sign_in` line, or what is missing from the form. The password is given to this and not kept. */
export function signInMessage(url: string, user: string, password: string): { ok: true; msg: Record<string, unknown> } | { ok: false; error: string } {
  if (!url.trim()) return { ok: false, error: "Say which Arena: its address." };
  if (!user.trim()) return { ok: false, error: "A user name is needed." };
  if (!password) return { ok: false, error: "A password is needed." };
  return { ok: true, msg: { type: "sign_in", url: url.trim(), user: user.trim(), password } };
}

export function codeMessage(code: string): { ok: true; msg: Record<string, unknown> } | { ok: false; error: string } {
  const c = code.trim();
  if (!c) return { ok: false, error: "Type the code from your authenticator, or a recovery code." };
  return { ok: true, msg: { type: "sign_in_code", code: c } };
}

/** What is said of a sign-out. */
export function signedOutWords(m: unknown): string {
  const x = (m ?? {}) as { revoked?: unknown; error?: unknown };
  if (typeof x.error === "string" && x.error) return x.error;
  return x.revoked === true ? "Signed out. Arena revoked this computer's key." : "Signed out. The key is forgotten on this computer.";
}

// ---- Providers ----------------------------------------------------------------------------------------------------

export type Known = { name: string; kind: string; url: string; key_env: string; about: string };
export type ProviderRow = { name: string; kind: string; url: string; key: "here" | "env" | "none"; key_env: string; models: string[]; more: number };
export type Providers = { allowed: boolean; items: ProviderRow[]; known: Known[] };

export const NO_PROVIDERS: Providers = { allowed: true, items: [], known: [] };

export function providersOf(m: unknown): Providers {
  const x = (m ?? {}) as { allowed?: unknown; items?: unknown; known?: unknown };
  const list = (v: unknown): Record<string, unknown>[] => (Array.isArray(v) ? v.filter((e): e is Record<string, unknown> => typeof e === "object" && e !== null) : []);
  return {
    allowed: x.allowed !== false,
    items: list(x.items).map((p) => ({
      name: str(p.name),
      kind: str(p.kind),
      url: str(p.url),
      key: p.key === "here" || p.key === "env" ? p.key : "none",
      key_env: str(p.key_env),
      models: Array.isArray(p.models) ? p.models.filter((s): s is string => typeof s === "string") : [],
      more: typeof p.more === "number" ? p.more : 0,
    })),
    known: list(x.known).map((k) => ({ name: str(k.name), kind: str(k.kind), url: str(k.url), key_env: str(k.key_env), about: str(k.about) })),
  };
}

/** What "where the key comes from" says in a row. */
export function keyWords(p: ProviderRow): string {
  if (p.key === "here") return "key kept on this computer";
  if (p.key === "env") return p.key_env ? `key read from ${p.key_env}` : "key read from a variable";
  return p.key_env ? `no key (set ${p.key_env}, or add one)` : "no key";
}

/** The `provider_add` line. The key goes under `api_key` (the driver says `key` back); a known provider may go without one. */
export function providerMessage(name: string, kind: string, url: string, apiKey: string, known: Known[]): { ok: true; msg: Record<string, unknown> } | { ok: false; error: string } {
  const n = name.trim();
  if (!n) return { ok: false, error: "Name the provider." };
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(n)) return { ok: false, error: "A provider's name is letters, digits, dots, dashes and underscores." };
  const isKnown = known.some((k) => k.name === n);
  const msg: Record<string, unknown> = { type: "provider_add", name: n };
  if (!isKnown) {
    if (!url.trim()) return { ok: false, error: "Give the provider's address (its API's base URL)." };
    if (kind !== "anthropic" && kind !== "openai") return { ok: false, error: "Say which API it speaks: the Messages API or chat completions." };
    msg.url = url.trim();
    msg.kind = kind;
  }
  if (apiKey) msg.api_key = apiKey;
  return { ok: true, msg };
}

/** How a `provider_added` or `provider_removed` is said. */
export function providerReply(m: unknown): { ok: boolean; text: string } | null {
  const x = (m ?? {}) as { type?: unknown; name?: unknown; ok?: unknown; error?: unknown; models?: unknown };
  if (x.type !== "provider_added" && x.type !== "provider_removed") return null;
  const name = str(x.name);
  if (x.ok !== true) return { ok: false, text: `${name || "The provider"} was not ${x.type === "provider_added" ? "added" : "removed"}: ${str(x.error) || "it was refused"}` };
  if (x.type === "provider_removed") return { ok: true, text: `${name} was removed with its key.` };
  return { ok: true, text: typeof x.models === "number" ? `${name} was added: ${x.models} model${x.models === 1 ? "" : "s"}.` : `${name} was added.` };
}

/** The link the sign-in form starts from: the Arena the account says, else what the program's About names, else none. */
export function startUrl(account: Account, last: string): string {
  return last || account.url || "";
}

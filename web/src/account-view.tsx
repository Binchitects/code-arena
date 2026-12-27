// Sign-in and the person's own providers, in the same panel family as the goal's. The driver's sign-in is Arena's user
// name and password, then a code when the account has a second factor; the providers are listed, added with a key and
// removed. A password, a code and a key live in the field until the line is sent, are wiped from the field at that
// moment, and are never put in a signal, a store or the thread. `account.ts` has the logic.
import { For, Show, createEffect, createSignal } from "solid-js";
import { Frame } from "./frame";
import { FORM, NO_ACCOUNT, NO_PROVIDERS, type Account, type Providers, type SignIn, accountOf, codeMessage, keyWords, providerMessage, providerReply, providersOf, signInAfter, signInMessage, signedOutWords } from "./account";
import { listen, send, session } from "./stream";
import { panel, togglePanel } from "./panel-store";

const [account, setAccount] = createSignal<Account>(NO_ACCOUNT);
const [signIn, setSignIn] = createSignal<SignIn>(FORM);
const [providers, setProviders] = createSignal<Providers>(NO_PROVIDERS);
const [said, setSaid] = createSignal<{ ok: boolean; text: string } | null>(null);

let heard = false;
let askedFor = "";

/** The account and the providers are asked for once for each session the page sees (not at every `state`). */
export function hearAccount(): void {
  if (heard) return;
  heard = true;
  listen((m) => {
    switch (m.type) {
      case "state":
        if (m.session !== askedFor) {
          askedFor = String(m.session);
          send({ type: "account" });
          send({ type: "providers" });
        }
        break;
      case "account":
        setAccount(accountOf(m));
        break;
      case "providers":
        setProviders(providersOf(m));
        break;
      case "sign_in":
      case "refused": {
        const next = signInAfter(signIn(), m);
        setSignIn(next);
        if (m.type === "sign_in" && m.status === "ok") setSaid({ ok: true, text: "Signed in." });
        break;
      }
      case "signed_out":
        setSaid({ ok: !m.error, text: signedOutWords(m) });
        break;
      case "provider_added":
      case "provider_removed": {
        const r = providerReply(m);
        if (r) setSaid(r);
        break;
      }
    }
  });
}

/** The status line's account item: who is signed in, or "Sign in". */
export function AccountButton() {
  hearAccount();
  const label = () => (account().signedIn ? account().name || account().user || "Signed in" : "Sign in");
  return (
    <button
      type="button"
      class="quiet small account-button"
      aria-expanded={panel()?.id === "account"}
      aria-controls="account-panel"
      title={account().signedIn ? `Signed in to ${account().host || "Arena"}` : "Sign in to Arena, or add a provider of your own"}
      onClick={() => {
        setSaid(null);
        send({ type: "account" });
        send({ type: "providers" });
        togglePanel("account");
      }}
    >
      {label()}
    </button>
  );
}

export function AccountPanel() {
  hearAccount();
  return (
    <Frame title="Account" id="account-panel">
      <Show when={said()}>
        <p classList={{ problem: said()?.ok === false, muted: said()?.ok !== false }} role="status">{said()?.text}</p>
      </Show>
      <Show when={account().signedIn} fallback={<SignInForm />}>
        <div class="view-block">
          <h3>Arena</h3>
          <p>
            Signed in<Show when={account().name || account().user}>{(who) => <> as <strong>{who()}</strong></>}</Show> on <strong>{account().host}</strong>
            {account().admin ? " (can manage people)" : ""}.
          </p>
          <Show when={account().problem}>
            <p class="problem" role="alert">{account().problem}</p>
          </Show>
          <div class="view-actions">
            <button
              type="button"
              class="small"
              disabled={session.running}
              onClick={() => {
                setSignIn(FORM);
                send({ type: "sign_out" });
              }}
            >
              Sign out
            </button>
          </div>
        </div>
      </Show>
      <ProvidersBlock />
    </Frame>
  );
}

function SignInForm() {
  let url!: HTMLInputElement;
  let user!: HTMLInputElement;
  let password!: HTMLInputElement;
  let code!: HTMLInputElement;
  const [error, setError] = createSignal("");
  createEffect(() => {
    // A second factor asked for: the code's field takes the focus.
    if (signIn().step === "code") queueMicrotask(() => code?.focus());
  });
  const start = (e: Event) => {
    e.preventDefault();
    const r = signInMessage(url.value, user.value, password.value);
    if (!r.ok) {
      setError(r.error);
      return;
    }
    setError("");
    setSignIn({ ...signIn(), step: "working", error: "", url: url.value.trim(), user: user.value.trim(), done: false });
    const sent = send(r.msg);
    // The password goes with the line and is gone from the field either way.
    password.value = "";
    delete (r.msg as { password?: string }).password;
    if (!sent) {
      setSignIn({ ...signIn(), step: "form" });
      setError("Code Arena is not connected.");
    }
  };
  const verify = (e: Event) => {
    e.preventDefault();
    const r = codeMessage(code.value);
    if (!r.ok) {
      setError(r.error);
      return;
    }
    setError("");
    setSignIn({ ...signIn(), step: "working" });
    const sent = send(r.msg);
    code.value = "";
    if (!sent) setSignIn({ ...signIn(), step: "code" });
  };
  return (
    <div class="view-block">
      <h3>Sign in to Arena</h3>
      <Show when={signIn().step !== "code" && signIn().step !== "working"} fallback={null}>
        <p class="muted">Sign in with your Arena user name and password. Code Arena keeps a key made for this computer, not your password.</p>
      </Show>
      <form class="view-form" onSubmit={start} hidden={signIn().step === "code"} autocomplete="off">
        <label>
          <span>Arena address</span>
          <input ref={url} type="text" inputmode="url" spellcheck={false} autocomplete="off" placeholder="https://arena.example.com" value={signIn().url || account().url} />
        </label>
        <label>
          <span>User name</span>
          <input ref={user} type="text" spellcheck={false} autocomplete="username" value={signIn().user || account().user} />
        </label>
        <label>
          <span>Password</span>
          <input ref={password} type="password" autocomplete="current-password" />
        </label>
        <div class="view-actions">
          <button type="submit" class="primary small" disabled={!session.connected || signIn().step === "working" || session.running}>
            {signIn().step === "working" ? "Signing in…" : "Sign in"}
          </button>
        </div>
      </form>
      <Show when={signIn().step === "code"}>
        <form class="view-form" onSubmit={verify}>
          <p>This account has a second factor. Type the code from your authenticator app, or a recovery code.</p>
          <label>
            <span>Code</span>
            <input ref={code} type="password" inputmode="numeric" autocomplete="one-time-code" spellcheck={false} />
          </label>
          <div class="view-actions">
            <button type="submit" class="primary small" disabled={session.running}>Verify</button>
            <button type="button" class="small" onClick={() => setSignIn({ ...FORM, url: signIn().url, user: signIn().user })}>
              Back
            </button>
          </div>
        </form>
      </Show>
      <Show when={error() || signIn().error}>
        <p class="problem" role="alert">{error() || signIn().error}</p>
      </Show>
    </div>
  );
}

function ProvidersBlock() {
  let key!: HTMLInputElement;
  let name!: HTMLInputElement;
  let url!: HTMLInputElement;
  let kind!: HTMLSelectElement;
  const [pick, setPick] = createSignal("");
  const [error, setError] = createSignal("");
  const own = () => pick() === "";
  const submit = (e: Event) => {
    e.preventDefault();
    const n = own() ? name.value : pick();
    const r = providerMessage(n, own() ? kind.value : "", own() ? url.value : "", key.value, providers().known);
    if (!r.ok) {
      setError(r.error);
      return;
    }
    setError("");
    setSaid({ ok: true, text: `Checking ${n}: its models are listed with that key…` });
    const sent = send(r.msg);
    // Gone from the field, and from the line once sent.
    key.value = "";
    delete (r.msg as { api_key?: string }).api_key;
    if (!sent) setError("Code Arena is not connected.");
  };
  return (
    <div class="view-block">
      <h3>Providers of your own</h3>
      <Show when={providers().allowed} fallback={<p class="muted">Arena's admins do not let Code Arena use other providers: only Arena's models are offered.</p>}>
        <Show when={providers().items.length} fallback={<p class="muted">None yet. A provider adds its models to the model menu.</p>}>
          <ul class="plain">
            <For each={providers().items}>
              {(p) => (
                <li>
                  <div>
                    <strong>{p.name}</strong> <span class="muted">{p.kind} · {p.url}</span>
                  </div>
                  <div class="muted">
                    {keyWords(p)}
                    {p.models.length ? ` · ${p.models.join(", ")}${p.more ? ` and ${p.more} more` : ""}` : ""}
                  </div>
                  <Show when={p.key !== "env"}>
                    <button type="button" class="small" onClick={() => send({ type: "provider_remove", name: p.name })}>
                      Remove {p.name}
                    </button>
                  </Show>
                </li>
              )}
            </For>
          </ul>
        </Show>
        <form class="view-form" onSubmit={submit} autocomplete="off">
          <h4>Add a provider</h4>
          <label>
            <span>Provider</span>
            <select value={pick()} onChange={(e) => setPick(e.currentTarget.value)}>
              <For each={providers().known}>{(k) => <option value={k.name}>{k.name}{k.about ? `: ${k.about}` : ""}</option>}</For>
              <option value="">Another (give its address)</option>
            </select>
          </label>
          <Show when={own()}>
            <label>
              <span>Its name</span>
              <input ref={name} type="text" spellcheck={false} />
            </label>
            <label>
              <span>Its address (base URL)</span>
              <input ref={url} type="text" inputmode="url" spellcheck={false} placeholder="http://localhost:11434/v1" />
            </label>
            <label>
              <span>The API it speaks</span>
              <select ref={kind}>
                <option value="openai">Chat completions</option>
                <option value="anthropic">Messages</option>
              </select>
            </label>
          </Show>
          <label>
            <span>API key {pick() && providers().known.find((k) => k.name === pick())?.key_env ? `(or leave empty to use ${providers().known.find((k) => k.name === pick())!.key_env})` : ""}</span>
            <input ref={key} type="password" autocomplete="off" spellcheck={false} />
          </label>
          <Show when={error()}>
            <p class="problem" role="alert">{error()}</p>
          </Show>
          <div class="view-actions">
            <button type="submit" class="primary small" disabled={!session.connected}>Add provider</button>
          </div>
        </form>
      </Show>
    </div>
  );
}


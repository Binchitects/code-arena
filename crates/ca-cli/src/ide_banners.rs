//! What the window says across its top: no model, not signed in, Arena's broadcasts; and Arena's settings as
//! they change.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver (its messages and their turn rules, its
//! fields in `state` and `tasks`, its part around a turn).
//!
//! - `state` gains `no_model` (the session has no model to ask: the editor, the terminal, git and the tasks work,
//!   a message is `refused` by its key, so that its words go back into the box, with a notice that says what to do), `signed_out` (no Arena and no provider of
//!   one's own), `no_model_text` (why there is none, in words for the person; null while there is one) and
//!   `broadcasts`, as below. `status` has the first three too.
//! - `broadcasts` [T] → `broadcasts{items: [{id, level, text}]}`, the newest first (`level`: `info`, `warning`,
//!   `critical`). It is also said by itself once a minute when Arena's list changed (asked of Arena by
//!   `ca_arena::broadcasts`, managed edition only). A `key` the request carries is said again.
//! - `broadcast_dismiss{id}` [T]: hidden for the person (a critical one stays), the list said again at once and
//!   Arena told (`POST …/broadcasts/{id}/dismiss`); Arena's refusal is a notice.
//! - Arena's settings: `session::watch_settings` (the terminal's 30 s stamp poll of `GET /settings`) reads Arena's
//!   skills again when the stamp moves; between turns (`_arena_settings`) the account is then asked again (below),
//!   `library` (the skills as they are now) said, and a notice.
//! - The account: the session starts from the models and Arena's word on the account as they were kept
//!   (`session::Account`), so `state` needs no answer from the network. [`ask_account`] asks them again in the
//!   background (Arena's word on the person's providers as soon as it is said, then the whole); between turns
//!   (`_account`) they are kept, taken into the session (`session::take_account`), and, when the gateway listed
//!   models other than those the faces have, `settings_changed{models, model_info}` is said; then `status` (the
//!   model, the window, and `no_model`/`signed_out` as `state` has them). A provider added or removed is taken the
//!   same way ([`answered`]). A message sent while the models are still being asked is told so.
//! - `models` [L]: a face looks at the models (its menu opened): they are asked again as above, unless they were a
//!   moment ago. They are also asked again after a turn and every few minutes, and when the person's providers change
//!   in their file (`_models`), so that a model served with another window is that for the open session too.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ca_arena::broadcasts::{Broadcast, Level};
use serde_json::{Value, json};

use crate::ide_ext::{Area, Ctx, Rule, Sent, Shared, kind, send};

/// How often the models are asked again by themselves: in a window left open, after a turn, and when a face looks at
/// them (the model's menu opened).
const EVERY: Duration = Duration::from_secs(300);
const AFTER_TURN: Duration = Duration::from_secs(60);
const LOOKED: Duration = Duration::from_secs(3);

/// This area in the driver.
pub struct Here;

/// What this area keeps for the driver's life: its background work (ended when it begins again), the broadcasts
/// last read, and the account being asked.
#[derive(Default)]
struct Kept {
    work: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    list: Mutex<Vec<Broadcast>>,
    /// The account being asked (let go when it is asked again), and its answer, until `_account` takes it: Arena's
    /// word on the providers as soon as it is said, then the whole.
    asking: Mutex<Option<tokio::task::JoinHandle<()>>>,
    account: Mutex<Option<crate::session::Told>>,
    /// When it was asked last.
    asked: Mutex<Option<Instant>>,
    /// The models are not listed yet (the compaction point may still be asked after them).
    listing: AtomicBool,
    /// They were asked for and nobody said them (no connection, a key refused): which are there is not known.
    silent: AtomicBool,
    /// They are being asked again ([`ask_again`]), which no message waits for.
    again: AtomicBool,
    /// The messages that wait for the models, or for Arena's word on the person's providers, each with the session
    /// it was sent in. The faces show them as `queued`.
    held: Mutex<Vec<(String, Value)>>,
}

/// The models the pickers offer for a session: those it was prepared with, else its own model alone (none when it
/// has none).
pub fn offered(p: &crate::session::Prepared) -> Vec<String> {
    let ids =
        if p.listed.is_empty() { vec![p.agent.model.clone()] } else { p.listed.iter().map(|m| m.id.clone()).collect() };
    ids.into_iter().filter(|m| !m.is_empty()).collect()
}

/// The account asked again in the background: the gateway's models, and in the Managed edition Arena's word on the
/// person's providers and on when to compact. Taken between turns (`_account`); one asked before is let go.
pub fn ask_account(app: &crate::app::App, drv: &crate::ide_ext::Driver) {
    ask(app, drv, false);
}

/// [`ask_account`]; `again`: the session has what was said before, and works on with it meanwhile.
fn ask(app: &crate::app::App, drv: &crate::ide_ext::Driver, again: bool) {
    // An earlier ask, and an answer it had already given, are an earlier account's (a key since changed keeps the
    // same Arena; one signed out of has none to ask).
    let kept = drv.kept.of::<Kept>();
    let_go(&kept);
    let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
    let Ok(gateway) = app.gateway() else { return };
    let of = crate::session::Account::of(&app.connection);
    let providers = crate::session::Account::kept(&app.paths.data, &of).providers;
    let arena = drv.arena.clone().filter(|_| app.edition() == ca_settings::Edition::Managed);
    let compact = !app.settings.given(&ca_settings::schema::COMPACT_AT);
    let theirs = gateway.providers().next().is_some();
    let (kept2, post) = (kept.clone(), drv.post.clone());
    if again { &kept.again } else { &kept.listing }.store(true, Ordering::Release);
    *lock(&kept.asked) = Some(Instant::now());
    let asking = rt.spawn(async move {
        let put = |told: crate::session::Told| {
            let mut slot = lock(&kept2.account);
            match slot.as_mut() {
                Some(had) => had.merge(told),
                None => *slot = Some(told),
            }
            let _ = post.send(json!({"type": "_account"}));
        };
        // Arena's word on the providers is taken as soon as it is said: a turn on a provider's model is not sent
        // while the models are still being listed.
        let allows = |a: bool| put(crate::session::Told { of: of.clone(), providers: Some(a), ..Default::default() });
        let compacting = arena.clone().filter(|_| compact);
        // Without providers of the person's, Arena's chat config is asked for its levels of thinking alone: beside the
        // models, which do not wait for it.
        let configuring = arena.clone().filter(|_| !theirs);
        let listed = async {
            let told = crate::session::ask_account(of.clone(), arena, gateway, false, providers, false, allows).await;
            kept2.silent.store(told.listed.is_none(), Ordering::Release);
            kept2.listing.store(false, Ordering::Release);
            kept2.again.store(false, Ordering::Release);
            put(told);
        };
        // Beside the models, which do not wait for it.
        let compacted = async {
            let Some(a) = compacting else { return };
            if let Some(c) = crate::session::ask_compact_at(&a).await {
                put(crate::session::Told { of: of.clone(), compact_at: Some(c), ..Default::default() });
            }
        };
        let levels = async {
            let Some(a) = configuring else { return };
            let said = crate::session::arena_config(&a).await;
            if let Some(t) = said.as_ref().and_then(ca_llm::thinking::Arena::from_config) {
                put(crate::session::Told { of: of.clone(), thinking: Some(t), ..Default::default() });
            }
        };
        tokio::join!(listed, compacted, levels);
    });
    *lock(&kept.asking) = Some(asking);
}

/// The models asked again, when they were not in the last `least` and are not being asked: what their server says of
/// them may be something else by now.
fn ask_again(ctx: &Ctx<'_>, least: Duration) {
    let kept = ctx.sh.kept.of::<Kept>();
    let lately = lock(&kept.asked).is_some_and(|at| at.elapsed() < least);
    let asking = kept.listing.load(Ordering::Acquire) || kept.again.load(Ordering::Acquire);
    if !lately && !asking && !signed_out(ctx.sh) {
        ask(ctx.app, ctx.drv, true);
    }
}

/// An account answered outside the background ask (a provider added or removed): the one being asked is let go,
/// this one being newer, and it is taken as [`took`] takes an answer.
pub fn answered(ctx: &mut Ctx<'_>, told: crate::session::Told) {
    let_go(&ctx.sh.kept.of::<Kept>());
    took(ctx, told);
    release(ctx);
}

/// A fresh answer kept, taken into the session (`session::take_account`) and told. Only what changed is said: the
/// faces' list (when the models were answered), then the model, the window and the banner.
fn took(ctx: &mut Ctx<'_>, told: crate::session::Told) {
    // The compaction point or Arena's levels of thinking alone, come after the models: only the window's moves (not
    // the tools or the notes' room), and the models' levels.
    if let (None, None) = (&told.listed, told.providers) {
        let (said, thinking) = (told.compact_at, told.thinking.clone());
        told.keep(&ctx.app.paths.data);
        let was = crate::ide::status(ctx.p, ctx.sh);
        if let Some(said) = said {
            crate::session::take_compact_at(ctx.app, ctx.p, said);
        }
        if let Some(t) = thinking {
            crate::session::take_thinking(ctx.p, t);
            let listed = ctx.p.listed.clone();
            let infos = ctx.sh.kept.of::<crate::ide_chat::pickers::Infos>().all();
            if !listed.is_empty() && listed != infos {
                tell_models(ctx, listed);
            }
        }
        let now = crate::ide::status(ctx.p, ctx.sh);
        if now != was {
            send(&ctx.sh.out, now);
        }
        return;
    }
    let fresh = told.listed.is_some();
    if fresh {
        ctx.sh.kept.of::<Kept>().silent.store(false, Ordering::Release);
    }
    // Held off while Arena had not said, they are still the person's: a no is said.
    let had = ctx.p.agent.gateway.providers().next().is_some() || unsaid(ctx.app);
    let account = told.keep(&ctx.app.paths.data);
    let was = crate::ide::status(ctx.p, ctx.sh);
    crate::session::take_account(ctx.app, ctx.p, &account);
    if had && ctx.p.agent.gateway.providers().next().is_none() {
        ctx.sh.say(crate::session::NO_PROVIDERS);
    }
    // As the session has them: each with the levels of thinking it offers.
    let listed = ctx.p.listed.clone();
    let ids: Vec<String> = listed.iter().map(|m| m.id.clone()).collect();
    let infos = ctx.sh.kept.of::<crate::ide_chat::pickers::Infos>().all();
    if fresh && (ids != ctx.drv.models || listed != infos) {
        tell_models(ctx, listed);
    }
    let now = crate::ide::status(ctx.p, ctx.sh);
    if now != was {
        send(&ctx.sh.out, now);
    }
}

/// Arena has never said whether the person's own providers may be used.
fn unsaid(app: &crate::app::App) -> bool {
    app.edition() == ca_settings::Edition::Managed
        && crate::session::Account::kept(&app.paths.data, &crate::session::Account::of(&app.connection))
            .providers
            .is_none()
        && !app.providers().is_empty()
}

/// Whether a message now would be sent before the session has a model, or to one of the person's providers before
/// Arena has said it may, both still being asked.
fn must_wait(ctx: &Ctx<'_>) -> bool {
    asking(ctx.app, ctx.p, ctx.sh)
}

fn asking(app: &crate::app::App, p: &crate::session::Prepared, sh: &Shared) -> bool {
    let kept = sh.kept.of::<Kept>();
    if !kept.listing.load(Ordering::Acquire) || signed_out(sh) {
        return false;
    }
    let model = &p.agent.model;
    let provider = |name: &str| model.strip_prefix(name).is_some_and(|rest| rest.starts_with(':'));
    model.is_empty() || unsaid(app) && app.providers().iter().any(|(p, _)| provider(&p.name))
}

/// Why no message can be sent now, for the queue: it does not take one out to have it answered with this.
pub fn hinders(
    app: &crate::app::App,
    p: &crate::session::Prepared,
    sh: &Shared,
) -> Option<crate::ide_chat::queue::Hinders> {
    use crate::ide_chat::queue::Hinders;
    if asking(app, p, sh) {
        Some(Hinders::Asking)
    } else if modelless(&p.agent.model, sh.edition) {
        Some(Hinders::Never(no_model_text(why_none(sh), on_host())))
    } else {
        None
    }
}

/// The ask is over, Arena did not say and nothing was kept: the providers held off meanwhile (and by a session
/// prepared since) may be used.
pub fn give_back(ctx: &mut Ctx<'_>) {
    let over = !ctx.sh.kept.of::<Kept>().listing.load(Ordering::Acquire);
    if over && unsaid(ctx.app) && ctx.p.agent.gateway.providers().next().is_none() {
        ctx.p.agent.gateway.set_providers(ctx.app.providers());
    }
    // The person's provider apps, held off the same way, too.
    let of = crate::session::Account::of(&ctx.app.connection);
    if over && crate::session::Account::kept(&ctx.app.paths.data, &of).providers.is_none() {
        crate::session::refresh_app_refusal(ctx.app, ctx.p, None, false);
    }
}

/// The messages that waited, sent now that they need not: those of a session since left are not.
fn release(ctx: &mut Ctx<'_>) {
    give_back(ctx);
    if must_wait(ctx) {
        return;
    }
    let held = std::mem::take(&mut *lock(&ctx.sh.kept.of::<Kept>().held));
    for (session, m) in held {
        if session == ctx.p.session && ctx.drv.later.keep(m.clone(), false) {
        } else if crate::ide_chat::queue::due(ctx.sh, &m).is_some() {
            crate::ide_chat::queue::said(ctx.sh, None);
            let text = m["text"].as_str().unwrap_or("");
            ctx.sh.say(&format!("A message that waited for the models was not sent; send it again: {text}"));
        }
    }
}

/// The account being asked let go, with an answer it had already given: an earlier account's.
fn let_go(kept: &Kept) {
    if let Some(was) = lock(&kept.asking).take() {
        was.abort();
    }
    kept.listing.store(false, Ordering::Release);
    kept.again.store(false, Ordering::Release);
    lock(&kept.account).take();
}

/// The driver's models replaced by those given, and the faces told (`settings_changed`).
fn tell_models(ctx: &mut Ctx<'_>, models: Vec<ca_llm::ModelInfo>) {
    let mut now = ctx.sh.clone();
    ctx.drv.models = models.iter().map(|m| m.id.clone()).collect();
    ctx.sh.kept.of::<crate::ide_chat::pickers::Infos>().set(models);
    now.models = Arc::new(ctx.drv.models.clone());
    let mut v = json!({"type": "settings_changed", "models": now.models.as_slice()});
    crate::ide_chat::pickers::state(&now, &mut v);
    send(&ctx.sh.out, json!({"type": "settings_changed", "models": v["models"], "model_info": v["model_info"]}));
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Why a session has no model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoModel {
    /// Neither an Arena nor a provider is there to ask.
    SignedOut,
    /// They are being asked for.
    Asking,
    /// They could not be asked for.
    Silent,
    /// The gateway answered with none.
    Listed,
}

/// Who asks the models in a window on another computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Host {
    /// This computer, the host, itself.
    Itself,
    /// The window's computer, for it.
    Through,
    /// Nobody: the person wants no models there.
    Shut,
}

fn why_none(sh: &Shared) -> NoModel {
    let kept = sh.kept.of::<Kept>();
    if signed_out(sh) {
        NoModel::SignedOut
    } else if kept.listing.load(Ordering::Acquire) {
        NoModel::Asking
    } else if kept.silent.load(Ordering::Acquire) {
        NoModel::Silent
    } else {
        NoModel::Listed
    }
}

/// None: the session is on the person's own computer.
fn on_host() -> Option<Host> {
    use crate::remote_way::{To, Way, way_to};
    let host = crate::remote_face::serving() && !crate::remote_face::editor() && !crate::remote_face::quiet();
    (host && !crate::remote_face::phone()).then(|| match way_to(To::Gateway) {
        Way::Straight => Host::Itself,
        // (Shut to the gateway and not to all: providers of the person's own are asked, or the door did not open.)
        Way::Shut if crate::remote_face::given_door().is_some_and(|d| d.as_object().is_none_or(|d| d.is_empty())) => {
            Host::Shut
        }
        Way::Door(_) | Way::Shut => Host::Through,
    })
}

/// The words in place of an answer when the session has no model. On a host they say which of the two computers it is
/// about, and name what the window has for it, not a command to type.
fn no_model_text(why: NoModel, host: Option<Host>) -> String {
    const WORKS: &str = "the editor, terminal, git and tasks work, the agent has no model.";
    const OTHER_WAY: &str = "Model for This Host... in the status bar says who asks the models.";
    match (why, host) {
        (_, Some(Host::Shut)) => format!("You chose no models for this host: {WORKS} {OTHER_WAY}"),
        (NoModel::Asking, _) => format!("The models are being asked for: {WORKS}"),
        (NoModel::SignedOut, None) => format!(
            "Not signed in to an Arena: {WORKS} Sign in with code-arena login --url https://YOUR-ARENA, or give a \
             provider of your own with code-arena login --provider NAME, and open the IDE again."
        ),
        (NoModel::SignedOut, Some(_)) => format!(
            "Not signed in to an Arena, on your computer or on this host: {WORKS} Sign in with the button at the top of \
             this window. Signed in on your computer, the host needs no sign-in of its own."
        ),
        (NoModel::Silent, None) => format!(
            "The gateway could not be asked for its models: {WORKS} Look at your network or VPN, and whether your key \
             still holds, then send a message: they are asked for again first."
        ),
        (NoModel::Silent, Some(Host::Through)) => format!(
            "Your computer, which asks the models for this host, could not ask the gateway: {WORKS} Look at its network \
             or VPN, then send a message: it asks again first. {OTHER_WAY}"
        ),
        (NoModel::Silent, Some(_)) => format!(
            "This host could not ask the gateway for its models: {WORKS} It is the host that could not, not your \
             computer. {OTHER_WAY}"
        ),
        (NoModel::Listed, _) => format!(
            "The gateway lists no model for your key: {WORKS} Ask your Arena's admin for a model, or set one with \
             code-arena config set model NAME."
        ),
    }
}

/// Why a message is not sent, with its words where the face it came from cannot give them back: it finds them by the
/// message's key, and lets them go once the message was in the queue.
fn refusal(why: &str, m: &Value) -> String {
    let words = m["text"].as_str().unwrap_or("").trim();
    let found = m["key"].is_string() && !m["queued"].is_u64();
    if found || words.is_empty() { why.into() } else { format!("{why}\n\nNot sent: {words}") }
}

/// `no_model`, why, and `signed_out`, for a session whose model is `model`.
fn say_of(sh: &Shared, model: &str, v: &mut Value) {
    let none = modelless(model, sh.edition);
    v["no_model"] = json!(none);
    v["no_model_text"] = json!(none.then(|| no_model_text(why_none(sh), on_host())));
    // (Where the person wants no models on a host, a sign-in is not what is missing.)
    v["signed_out"] = json!(signed_out(sh) && on_host() != Some(Host::Shut));
}

/// The `broadcasts` message for this list (and the key of the request it answers).
fn listed(list: &[Broadcast], key: Option<&Value>) -> Value {
    let mut v = json!({"type": "broadcasts", "items": list});
    if let Some(k) = key.filter(|k| k.is_string() || k.is_number()) {
        v["key"] = k.clone();
    }
    v
}

/// The list without the one dismissed; a critical one stays. None: there was nothing to take away.
fn without(list: &[Broadcast], id: &str) -> Option<Vec<Broadcast>> {
    let at = list.iter().position(|b| b.id == id && b.level != Level::Critical)?;
    let mut rest = list.to_vec();
    rest.remove(at);
    Some(rest)
}

fn signed_out(sh: &Shared) -> bool {
    sh.edition == ca_settings::Edition::None
}

/// The session has no model to ask: none was found, or there is nothing to ask one of (a model named by `--model`,
/// the settings or a session taken up is no model when no Arena and no provider is there to answer).
fn modelless(model: &str, edition: ca_settings::Edition) -> bool {
    model.is_empty() || edition == ca_settings::Edition::None
}

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("broadcasts", Rule::Turn),
        ("broadcast_dismiss", Rule::Turn),
        ("_arena_settings", Rule::Latest),
        ("_account", Rule::Latest),
        ("models", Rule::Latest),
        ("_models", Rule::Latest),
    ];

    fn start(sh: &Shared) {
        let kept = sh.kept.of::<Kept>();
        let mut work = lock(&kept.work);
        work.drain(..).for_each(|w| w.abort());
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            let sh = sh.clone();
            work.push(rt.spawn(async move {
                loop {
                    tokio::time::sleep(EVERY).await;
                    sh.post(json!({"type": "_models"}));
                }
            }));
        }
        let Some(arena) = sh.arena.clone().filter(|_| sh.edition == ca_settings::Edition::Managed) else { return };
        let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
        // The broadcasts: now, then once a minute, said when they are other than those said last.
        let (out, kept2, arena2) = (sh.out.clone(), kept.clone(), arena.clone());
        work.push(rt.spawn(async move {
            loop {
                if let Ok(now) = arena2.broadcasts().await {
                    let changed = {
                        let mut list = lock(&kept2.list);
                        let changed = *list != now;
                        *list = now.clone();
                        changed
                    };
                    if changed {
                        send(&out, listed(&now, None));
                    }
                }
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            }
        }));
        // Arena's settings: once its skills are read again, the rest between turns (the account asked again).
        let sh2 = sh.clone();
        let changed = move || sh2.post(json!({"type": "_arena_settings"}));
        let builtin = sh.settings.bool(&ca_settings::schema::BUILTIN_SKILLS);
        work.push(crate::session::watch_settings(arena, sh.paths.data.clone(), builtin, sh.notices.clone(), changed));
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        let kept = sh.kept.of::<Kept>();
        match kind(m) {
            "broadcasts" => {
                let list = lock(&kept.list).clone();
                send(&sh.out, listed(&list, Some(&m["key"])));
                true
            }
            "broadcast_dismiss" => {
                let id = m["id"].as_str().map(str::to_string).unwrap_or_else(|| m["id"].to_string());
                let rest = {
                    let mut list = lock(&kept.list);
                    let rest = without(&list, &id);
                    if let Some(r) = &rest {
                        list.clone_from(r);
                    }
                    rest
                };
                let Some(rest) = rest else { return true };
                let mut reply = listed(&rest, None);
                reply["id"] = json!(id);
                send(&sh.out, reply);
                if let (Some(arena), Ok(rt)) = (sh.arena.clone(), tokio::runtime::Handle::try_current()) {
                    let out = sh.out.clone();
                    rt.spawn(async move {
                        if let Err(e) = arena.dismiss_broadcast(&id).await {
                            crate::ide_ext::say(&out, &format!("The broadcast could not be dismissed in Arena: {e}"));
                        }
                    });
                }
                true
            }
            _ => false,
        }
    }

    async fn idle(ctx: &mut Ctx<'_>, m: &Value) -> bool {
        if kind(m) == "_account" {
            let account = lock(&ctx.sh.kept.of::<Kept>().account).take();
            // Asked for an account signed out of since: not this session's.
            if let Some(account) = account.filter(|a| a.of == crate::session::Account::of(&ctx.app.connection)) {
                took(ctx, account);
            }
            release(ctx);
            // Why there is none is another thing once they were asked for.
            if modelless(&ctx.p.agent.model, ctx.sh.edition) {
                send(&ctx.sh.out, crate::ide::status(ctx.p, ctx.sh));
            }
            return true;
        }
        match kind(m) {
            "models" => {
                ask_again(ctx, LOOKED);
                return true;
            }
            // The person's providers were written by hand, or by another Code Arena: read again first.
            "_models" => {
                if m["providers"] == true {
                    crate::ide_account::providers::read_again(ctx);
                }
                ask_again(ctx, Duration::ZERO);
                return true;
            }
            "_arena_settings" => {}
            _ => return false,
        }
        // The models as Arena allows them now, asked of the gateway as the person is signed in now (not the one the
        // driver began with), told once they are listed.
        ask_account(ctx.app, ctx.drv);
        crate::ide_chat::library::asked(ctx.sh, &Value::Null);
        ctx.sh.say("Arena's settings changed: its models and skills are read again, and used from your next message.");
        true
    }

    /// A message that would go out before the models, or Arena's word on the providers, are there waits for them.
    /// A message to a session with no model is answered here, with what to do; a `/command` or a `!command` is
    /// left to the areas that run them.
    async fn command(ctx: &mut Ctx<'_>, sent: &mut Sent) {
        let text = sent.shown.trim_start();
        if sent.done || text.starts_with('/') || text.starts_with('!') {
            return;
        }
        if must_wait(ctx) {
            // As a message that waits for a turn's end: numbered, so that the person may change it or take it back.
            let mut kept = sent.msg.clone();
            kept["late"] = json!(true);
            crate::ide_chat::queue::wait(ctx.sh, sent, true);
            kept["queued"] = sent.fields["id"].clone();
            lock(&ctx.sh.kept.of::<Kept>().held).push((ctx.p.session.clone(), kept));
            send(&ctx.sh.out, sent.with_fields(json!({"type": "queued", "text": sent.shown, "later": true})));
            // Told as queued, not as taken: it is when its turn begins.
            (sent.done, sent.took) = (true, true);
        } else if modelless(&ctx.p.agent.model, ctx.sh.edition) {
            let why = why_none(ctx.sh);
            // They could not be asked for: once more, and the message waits for it. Its own second coming, once that
            // is over, asks no more.
            if why == NoModel::Silent && sent.msg["late"] != true {
                ask_account(ctx.app, ctx.drv);
                // Whether it was asked at all, not whether it is still being asked: an answer that is here already
                // is taken after this message, and releases it then.
                if lock(&ctx.sh.kept.of::<Kept>().asking).is_some() {
                    // Not in the queue: a message that leaves it is forgotten by the box it came from, and this one
                    // may have to go back there.
                    let mut kept = sent.msg.clone();
                    kept["late"] = json!(true);
                    lock(&ctx.sh.kept.of::<Kept>().held).push((ctx.p.session.clone(), kept));
                    ctx.sh.say("The gateway is asked for its models once more. Your message waits for that.");
                    (sent.done, sent.took) = (true, true);
                    return;
                }
            }
            // Its words go back into the box, where the person has them once there is a model.
            crate::ide_ext::refuse(&ctx.sh.out, &sent.msg, &refusal(&no_model_text(why, on_host()), &sent.msg));
            crate::screen::back(ctx.sh, &sent.msg);
            (sent.done, sent.took) = (true, true);
        }
    }

    /// What a model's server says of it is looked at again now and then while the session works.
    async fn after_turn(ctx: &mut Ctx<'_>, _end: &crate::ide_ext::TurnEnd) {
        ask_again(ctx, AFTER_TURN);
    }

    fn state(sh: &Shared, p: Option<&crate::session::Prepared>, v: &mut Value) {
        let model = p.map_or(sh.was.model.as_str(), |p| p.agent.model.as_str());
        say_of(sh, model, v);
        v["broadcasts"] = json!(*lock(&sh.kept.of::<Kept>().list));
    }

    /// As `state` says them: a model chosen once the gateway listed its models clears the banner.
    fn status(sh: &Shared, p: Option<&crate::session::Prepared>, v: &mut Value) {
        let model = p.map_or(sh.was.model.as_str(), |p| p.agent.model.as_str());
        say_of(sh, model, v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ide_ext::rule;

    fn b(id: &str, level: Level) -> Broadcast {
        Broadcast { id: id.into(), level, text: format!("about {id}"), at: String::new() }
    }

    #[test]
    fn a_broadcast_is_dismissed_by_its_id_and_a_critical_one_stays() {
        let list = vec![b("a", Level::Critical), b("b", Level::Warning), b("c", Level::Info)];
        assert_eq!(without(&list, "b").expect("dismissed"), [b("a", Level::Critical), b("c", Level::Info)]);
        assert_eq!(without(&list, "a"), None, "a critical one stays");
        assert_eq!(without(&list, "x"), None);
    }

    #[test]
    fn the_list_is_said_with_the_key_it_answers() {
        let v = listed(&[b("a", Level::Warning)], Some(&json!(7)));
        assert_eq!(
            v,
            json!({"type": "broadcasts", "items": [{"id": "a", "level": "warning", "text": "about a"}], "key": 7})
        );
        assert!(listed(&[], Some(&Value::Null)).get("key").is_none());
    }

    #[test]
    fn a_session_has_no_model_without_one_or_without_anything_to_ask() {
        use ca_settings::Edition;
        assert!(modelless("", Edition::Managed));
        assert!(modelless("qwen", Edition::None), "a model named in the settings, signed out");
        assert!(!modelless("qwen", Edition::Managed));
        assert!(!modelless("gpt", Edition::Standalone));
    }

    #[test]
    fn its_messages_are_answered_by_their_rules() {
        assert_eq!(rule("broadcasts"), Some(Rule::Turn));
        assert_eq!(rule("broadcast_dismiss"), Some(Rule::Turn));
        assert_eq!(rule("_arena_settings"), Some(Rule::Latest));
        assert_eq!(rule("_account"), Some(Rule::Latest));
        let here = |why| no_model_text(why, None);
        assert!(
            here(NoModel::SignedOut).starts_with("Not signed in to an Arena: the editor, terminal, git and tasks work")
        );
        assert!(here(NoModel::Listed).contains("the agent has no model"));
    }

    #[test]
    fn why_there_is_no_model_is_said_of_the_computer_it_is_about() {
        let all = [NoModel::SignedOut, NoModel::Asking, NoModel::Silent, NoModel::Listed];
        let hosts = [None, Some(Host::Itself), Some(Host::Through), Some(Host::Shut)];
        for why in all {
            for host in hosts {
                let said = no_model_text(why, host);
                assert!(said.contains("the agent has no model."), "{said}");
                assert!(!said.contains("  "), "{said}");
                // Only a gateway that answered can be said to list none.
                let lists = why == NoModel::Listed && host != Some(Host::Shut);
                assert_eq!(said.starts_with("The gateway lists no model"), lists, "{said}");
                // In a window on a host the person has buttons, and no terminal of theirs to type a login in.
                assert!(host.is_none() || !said.contains("code-arena login"), "{said}");
            }
        }
        let silent = |h| no_model_text(NoModel::Silent, Some(h));
        assert!(silent(Host::Itself).contains("the host that could not, not your computer"));
        assert!(silent(Host::Through).starts_with("Your computer, which asks the models"));
    }
}

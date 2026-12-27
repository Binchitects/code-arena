//! What a window on a host shows from its first moment until the host's session is there: the steps (*Connecting ·
//! Signing in · Code Arena there · Folder*), the bar of what is fetched and sent, why a step failed, and what can be
//! done. It stands in the place of the window's shape (`banners.rs`) and of the link's banner (`remote.rs`), which
//! has the word once a session was there. What every part has (`register`, `take`) is said in `ext.rs`.
//!
//! It is drawn from `remote_link`, `remote_connect` and `remote_ask`, all this computer's own. A reason stays while
//! the host is tried again, so that it is not taken away as it is read. **Reconnect** (Try Again) sends
//! `remote_reconnect`, **Cancel** `remote_cancel{host}`, **Show Log** `remote_log`.
//!
//! An `error` may bring more than words: `command` (what to run by hand; only one of the kind this page knows is
//! taken: `ssh-keygen -R '…'`), and `file` with `folder` (a build to be put in a folder of this computer by hand).

use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_effect, create_memo};
use floem::style::TextOverflow;
use floem::views::{Decorators, clip, container, empty, h_stack, label, v_stack, v_stack_from_iter};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use crate::icons::icon;
use crate::layers::{self, Place};
use crate::state::{Send, Ui};
use crate::widgets::{self, SEMIBOLD, look};

/// The steps, in order. The last is not named: the session starts, and the window is there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    Connecting,
    SigningIn,
    There,
    Folder,
    Starting,
}

/// The steps as the page names them.
const NAMED: [(Step, &str); 4] = [
    (Step::Connecting, "Connecting"),
    (Step::SigningIn, "Signing in"),
    (Step::There, "Code Arena there"),
    (Step::Folder, "Folder"),
];

/// How a step stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Done,
    /// It goes on now.
    Now,
    /// It waits for the person.
    Asks,
    Failed,
    Waiting,
}

/// What is fetched or sent, and how far it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bar {
    sending: bool,
    done: u64,
    size: Option<u64>,
}

impl Bar {
    /// "Downloading 9.1 of 18.2 MB", in millions of bytes.
    pub fn words(&self) -> String {
        let what = if self.sending { "Sending" } else { "Downloading" };
        let mb = |n: u64| format!("{:.1}", n as f64 / 1e6);
        match self.size {
            Some(size) if size > 0 => format!("{what} {} of {} MB", mb(self.done.min(size)), mb(size)),
            _ if self.done > 0 => format!("{what}: {} MB", mb(self.done)),
            _ => format!("{what}..."),
        }
    }

    /// How much of it is done, from 0 to 1; none when its size is not known.
    fn part(&self) -> Option<f64> {
        self.size.filter(|s| *s > 0).map(|s| (self.done as f64 / s as f64).clamp(0.0, 1.0))
    }
}

/// Why the host is not reached, and what helps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trouble {
    pub error: String,
    /// Seconds until it is tried again by itself (0: at once); none: it waits for the person.
    pub retry_in: Option<u64>,
    /// A command to run by hand first.
    pub command: Option<String>,
    /// A build to put in a folder of this computer by hand.
    pub file: Option<String>,
    pub folder: Option<String>,
}

/// What the page shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub step: Step,
    pub bar: Option<Bar>,
    pub trouble: Option<Trouble>,
    /// The question whether to send the build (`remote_connect{status: "install"}`), until it is answered yes.
    pub offer: Option<Value>,
    /// The person has to choose a folder.
    pub folder: bool,
    /// The person stopped it.
    pub cancelled: bool,
    /// Something goes on now (what Cancel stops).
    pub working: bool,
}

impl Default for Shown {
    fn default() -> Shown {
        Shown {
            step: Step::Connecting,
            bar: None,
            trouble: None,
            offer: None,
            folder: false,
            cancelled: false,
            working: true,
        }
    }
}

impl Shown {
    /// How `step` stands.
    pub fn mark(&self, step: Step) -> Mark {
        if step < self.step {
            Mark::Done
        } else if step > self.step {
            Mark::Waiting
        } else if self.offer.is_some() || self.folder {
            Mark::Asks
        } else if self.working {
            Mark::Now
        } else {
            Mark::Failed
        }
    }

    /// The page after a message of the window's process about its own host.
    pub fn taken(&mut self, m: &Value) {
        match m["type"].as_str().unwrap_or("") {
            "remote_link" => self.linked(m["state"].as_str().unwrap_or(""), m),
            "remote_connect" => self.connected(m["status"].as_str().unwrap_or(""), m),
            // The key's question comes while it connects; every other one is a sign-in's.
            "remote_ask" if m["kind"] != "key" && self.step < Step::SigningIn => self.at(Step::SigningIn),
            _ => {}
        }
    }

    fn linked(&mut self, state: &str, m: &Value) {
        match state {
            // The folder was chosen: the session is started there, and the steps do not begin again.
            "connecting" if self.step == Step::Starting && self.working => {}
            "connecting" => *self = Shown { trouble: self.trouble.take(), ..Shown::default() },
            "up" => *self = Shown { step: Step::Starting, ..Shown::default() },
            // A host that waits for the build, or for a folder, is not one that failed.
            "failed" if self.offer.is_some() || self.folder => self.working = false,
            "lost" | "failed" => {
                let error = reason(m);
                let mut t = self.trouble.take().unwrap_or_default();
                // What came with the reason stays with it, and with no other.
                if !error.is_empty() && error != t.error {
                    t = Trouble { error, ..helps(m) };
                }
                t.retry_in = (state == "lost").then(|| m["retry_in"].as_u64().unwrap_or(0));
                self.fails(t);
            }
            _ => {}
        }
    }

    fn connected(&mut self, status: &str, m: &Value) {
        match status {
            "probing" => self.at(Step::Connecting),
            "signing_in" => self.at(Step::SigningIn),
            "install" => {
                self.at(Step::There);
                self.offer = Some(m.clone());
                self.trouble = None;
                self.working = false;
            }
            "downloading" | "uploading" => {
                self.at(Step::There);
                self.trouble = None;
                self.bar = Some(Bar {
                    sending: status == "uploading",
                    done: m["done"].as_u64().unwrap_or(0),
                    size: m["size"].as_u64(),
                });
            }
            "ready" => {
                self.at(Step::Folder);
                self.trouble = None;
            }
            "error" => {
                self.offer = None;
                self.fails(Trouble { error: reason(m), ..helps(m) });
            }
            _ => {}
        }
    }

    fn at(&mut self, step: Step) {
        (self.step, self.bar, self.offer, self.folder) = (step, None, None, false);
        (self.working, self.cancelled) = (true, false);
    }

    fn fails(&mut self, trouble: Trouble) {
        (self.trouble, self.bar, self.working) = (Some(trouble), None, false);
    }

    /// The line under the steps: what goes on, or why not; none when the steps say it all.
    pub fn words(&self, host: &str) -> Option<String> {
        let short = crate::remote::short(host);
        if let Some(b) = &self.bar {
            return Some(b.words());
        }
        if let Some(t) = &self.trouble {
            let why = match t.error.trim() {
                "" => format!("{host} is not reached."),
                e => e.to_string(),
            };
            let ended = why.ends_with(['.', '!', '?', '\u{2026}']);
            let why = if ended || t.retry_in.is_none() || self.working { why } else { format!("{why}.") };
            return Some(match t.retry_in {
                _ if self.working => why,
                Some(0) => format!("{why} Trying again."),
                Some(s) => format!("{why} Trying again in {s} s."),
                None => why,
            });
        }
        if self.offer.is_some() {
            return Some(format!("{short} has no Code Arena {} yet.", env!("CARGO_PKG_VERSION")));
        }
        if self.folder {
            return Some(format!("Choose the folder of {short} to work in."));
        }
        if self.cancelled {
            return Some("Stopped.".into());
        }
        (self.step == Step::Starting).then(|| "Starting the session\u{2026}".into())
    }

    /// The buttons, the one to press first at the left.
    pub fn buttons(&self) -> Vec<Press> {
        if self.offer.is_some() {
            return vec![Press::Send];
        }
        if self.folder {
            return vec![Press::Folder];
        }
        if self.working {
            return if self.step == Step::Starting || self.cancelled { vec![] } else { vec![Press::Cancel] };
        }
        let mut all = Vec::new();
        let t = self.trouble.as_ref();
        if t.is_some_and(|t| t.file.is_some()) {
            all.extend([Press::Again, Press::CopyFile]);
            if t.is_some_and(|t| t.folder.is_some()) {
                all.push(Press::OpenFolder);
            }
        } else {
            all.push(Press::Reconnect);
            if t.is_some_and(|t| t.command.is_some()) {
                all.insert(0, Press::CopyCommand);
            }
        }
        all.push(Press::Log);
        all
    }
}

/// The most characters of a reason: what to do about it is at its end, after what the host said.
const MOST_WHY: usize = 1000;

/// Why, in words: the last ones of a program on the host may be in it, so it is shown as a host's words are.
fn reason(m: &Value) -> String {
    crate::remote_ask::plain_words(m["error"].as_str().unwrap_or(""), MOST_WHY)
}

/// What came with an error that helps: its command, its file and folder.
fn helps(m: &Value) -> Trouble {
    let word =
        |k: &str| m[k].as_str().filter(|s| !s.is_empty() && !s.chars().any(char::is_control)).map(str::to_string);
    Trouble {
        command: word("command").filter(|c| known_command(c)),
        file: word("file"),
        folder: word("folder"),
        ..Trouble::default()
    }
}

/// Whether a command is the one this page offers to copy: a key taken out of the known hosts. A page that copied
/// whatever came with an error would copy a host's words for the person to run.
fn known_command(c: &str) -> bool {
    c.strip_prefix("ssh-keygen -R '").and_then(|r| r.strip_suffix('\'')).is_some_and(|name| {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || ".:_-[]%".contains(c))
    })
}

/// A button of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Press {
    Reconnect,
    Again,
    Cancel,
    Send,
    Folder,
    CopyCommand,
    CopyFile,
    OpenFolder,
    Log,
}

impl Press {
    pub fn words(self) -> &'static str {
        match self {
            Press::Reconnect => "Reconnect",
            Press::Again => "Try Again",
            Press::Cancel => "Cancel",
            Press::Send => "Send It...",
            Press::Folder => "Choose a Folder...",
            Press::CopyCommand => "Copy Command",
            Press::CopyFile => "Copy File Name",
            Press::OpenFolder => "Open Folder",
            Press::Log => "Show Log",
        }
    }
}

#[derive(Clone, Copy)]
struct Page {
    shown: RwSignal<Shown>,
    /// The spinner's tick, and whether the window's clock turns it now.
    tick: RwSignal<u64>,
    ticking: RwSignal<bool>,
}

impl crate::ext::State for Page {
    fn new(ui: Ui) -> Page {
        let s = ui.scope;
        Page {
            shown: s.create_rw_signal(Shown::default()),
            tick: s.create_rw_signal(0),
            ticking: s.create_rw_signal(false),
        }
    }
}

fn me(ui: Ui) -> RwSignal<Shown> {
    ui.state::<Page>().shown
}

fn change(ui: Ui, f: impl FnOnce(&mut Shown)) {
    let shown = me(ui);
    let mut now = shown.get_untracked();
    f(&mut now);
    if shown.with_untracked(|was| *was != now) {
        shown.set(now);
    }
}

/// Whether the page is over the window (followed): on a host, until its session has spoken. The session's end has a
/// banner of its own, which it gives way to.
pub fn is_shown(ui: Ui) -> bool {
    crate::remote::host(ui).is_some() && !ui.loaded.get() && !ui.state::<crate::banners::Banners>().stopped.get()
}

/// What is fetched or sent now, in words, for the banner of a window whose session is there already (followed).
pub fn progress(ui: Ui) -> Option<String> {
    me(ui).with(|s| s.bar.as_ref().map(Bar::words))
}

/// Whether the build waits to be sent (followed): the banner offers the question again.
pub fn offers(ui: Ui) -> bool {
    me(ui).with(|s| s.offer.is_some())
}

/// The person stopped what goes on (Cancel here, or in a question's box).
pub fn cancelled(ui: Ui) {
    change(ui, |s| s.cancelled = true);
}

/// The question whether to send the build was answered yes: it is on its way.
pub fn sending(ui: Ui) {
    change(ui, |s| s.at(Step::There));
}

/// A folder is to be chosen, or was.
pub fn choosing(ui: Ui, yes: bool) {
    change(ui, |s| {
        if yes {
            s.at(Step::Folder);
            (s.folder, s.working) = (true, false);
        } else if s.folder {
            s.at(Step::Starting);
        }
    });
}

/// The offer as it came, to be asked again.
pub fn offer(ui: Ui) -> Option<Value> {
    me(ui).with_untracked(|s| s.offer.clone())
}

fn press(ui: Ui, send: &Send, p: Press) {
    let trouble = me(ui).with_untracked(|s| s.trouble.clone()).unwrap_or_default();
    match p {
        Press::Reconnect | Press::Again => crate::remote::reconnect(ui, send),
        Press::Cancel => stop(ui, send),
        Press::Send => {
            if let Some(m) = offer(ui) {
                crate::remote::ask_to_send(ui, send, &m);
            }
        }
        Press::Folder => crate::remote::choose_folder(ui, send),
        Press::CopyCommand => copy(ui, trouble.command),
        Press::CopyFile => copy(ui, trouble.file),
        Press::OpenFolder => {
            if let Some(f) = trouble.folder {
                crate::citations::show_page(std::path::Path::new(&f));
            }
        }
        Press::Log => send(json!({"type": "remote_log"})),
    }
}

/// Cancel: what goes on now is stopped.
pub fn stop(ui: Ui, send: &Send) {
    if let Some(host) = crate::remote::host_now() {
        cancelled(ui);
        send(json!({"type": "remote_cancel", "host": host}));
    }
}

fn copy(ui: Ui, text: Option<String>) {
    if let Some(text) = text {
        widgets::popup::copy(ui, text);
        ui.message.set("Copied.".into());
    }
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, _send: &Send) {
    layers::add(Place::Over, "remote.page", 6, page);
}

/// The window process's messages about this window's host, taken in. Never taken away from the rest of the window
/// (false).
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    if matches!(m["type"].as_str(), Some("remote_link" | "remote_connect" | "remote_ask"))
        && m["host"].as_str().is_some_and(|h| crate::remote::host_now().as_deref() == Some(h))
    {
        change(ui, |s| s.taken(m));
    }
    false
}

/// Turns the spinner while the page is there and something goes on, and stops once neither is so.
fn clock(ui: Ui) {
    let me = ui.state::<Page>();
    if me.ticking.get_untracked() {
        return;
    }
    me.ticking.set(true);
    fn go(ui: Ui, me: Page) {
        crate::anim::after(ui, 1, move || {
            if !me.shown.with_untracked(|s| s.working) || ui.loaded.get_untracked() {
                me.ticking.set(false);
                return;
            }
            me.tick.update(|n| *n += 1);
            go(ui, me);
        });
    }
    go(ui, me);
}

/// How wide the page's column is.
const WIDTH: f64 = 460.0;
/// The bar's height, and the steps' icons.
const BAR: f64 = 4.0;
const MARK: f32 = 16.0;

fn page(ui: Ui, send: Send) -> AnyView {
    let (t, shown) = (ui.colors, me(ui));
    let turns = create_memo(move |_| is_shown(ui) && shown.with(|s| s.working));
    create_effect(move |_| {
        if turns.get() {
            clock(ui);
        }
    });
    let host = move || crate::remote::host(ui).unwrap_or_default();
    let title = label(move || format!("SSH: {}", host()))
        .style(|s| s.font_size(20.0).font_weight(*SEMIBOLD).min_width(0.0).text_overflow(TextOverflow::Wrap));
    let steps = v_stack_from_iter(NAMED.map(|(step, words)| step_row(ui, step, words)))
        .style(|s| s.margin_top(look::GAP_LG * 2.0).gap(look::GAP_LG).width_full());
    let failed = move || shown.with(|s| s.trouble.is_some() && !s.working);
    let words = label(move || shown.with(|s| s.words(&host())).unwrap_or_default()).style(move |s| {
        let c = t.get();
        s.width_full().min_width(0.0).line_height(1.5).text_overflow(TextOverflow::Wrap).color(if failed() {
            c.fg
        } else {
            c.desc
        })
    });
    let words = container(words).style(move |s| {
        let c = t.get();
        s.width_full()
            .min_width(0.0)
            .margin_top(look::GAP_LG * 2.0)
            // Why it failed, set in with a line at its left.
            .apply_if(failed(), |s| {
                s.padding_horiz(look::GAP_LG)
                    .padding_vert(look::GAP)
                    .border_left(3.0)
                    .border_color(c.notify_warning)
                    .background(c.widget)
            })
            .apply_if(shown.with(|s| s.words("").is_none()), |s| s.hide())
    });
    let part = create_memo(move |_| shown.with(|s| s.bar.map(|b| b.part())));
    let bar = clip(empty().style(move |s| {
        s.height_full().width_pct(part.get().flatten().unwrap_or(0.0) * 100.0).background(t.get().progress)
    }))
    .style(move |s| {
        s.width_full()
            .height(BAR)
            .margin_top(look::GAP)
            .border_radius(BAR / 2.0)
            .background(t.get().widget_border)
            .apply_if(part.get().flatten().is_none(), |s| s.hide())
    });
    // Rebuilt only when the buttons are others, not with each step of the bar.
    let which = create_memo(move |_| shown.with(Shown::buttons));
    let buttons = floem::views::dyn_container(
        move || which.get(),
        move |all| {
            let send = send.clone();
            floem::views::h_stack_from_iter(all.into_iter().enumerate().map(move |(i, p)| {
                let send = send.clone();
                widgets::button(t, p.words(), i == 0 && p != Press::Cancel, move || press(ui, &send, p))
            }))
            .style(|s| s.gap(look::GAP).flex_wrap(floem::style::FlexWrap::Wrap))
            .into_any()
        },
    )
    .style(move |s| s.margin_top(look::GAP_LG * 2.0).apply_if(which.with(Vec::is_empty), |s| s.hide()));
    let column = v_stack((title, steps, words, bar, buttons))
        .style(move |s| s.width(WIDTH.min(ui.window.get().0 - 48.0).max(160.0)).min_width(0.0).font_size(look::TEXT));
    container(column)
        .style(move |s| {
            let c = t.get();
            s.absolute()
                .inset_top(35.0)
                .inset_left(0.0)
                .inset_right(0.0)
                // Down to the status bar: its remote item says the host and offers another.
                .inset_bottom(look::ROW)
                .items_center()
                .justify_center()
                .background(c.editor_bg)
                .color(c.fg)
                .apply_if(!is_shown(ui), |s| s.hide())
        })
        .into_any()
}

/// A step: how it stands, and its name.
fn step_row(ui: Ui, step: Step, words: &'static str) -> impl IntoView {
    let (t, shown) = (ui.colors, me(ui));
    let mark = create_memo(move |_| shown.with(|s| s.mark(step)));
    let turn = move || (!crate::accessibility::still(ui)).then(|| ui.state::<Page>().tick.get());
    let glyph = floem::views::dyn_container(
        move || mark.get(),
        move |m| {
            let one = |name: &'static str, colour: fn(&crate::colors::Colors) -> floem::peniko::Color| {
                icon(name, MARK).style(move |s| s.color(colour(&t.get()))).into_any()
            };
            match m {
                Mark::Done => one("pass-filled", |c| c.added_fg),
                Mark::Now => widgets::spin::spinner(f64::from(MARK), turn, move || t.get().progress).into_any(),
                Mark::Asks => one("question", |c| c.notify_info),
                Mark::Failed => one("error", |c| c.notify_error),
                Mark::Waiting => one("circle-large", |c| c.desc),
            }
        },
    )
    .style(|s| s.width(f64::from(MARK)).height(f64::from(MARK)).flex_shrink(0.0_f32).items_center().justify_center());
    h_stack((
        glyph,
        label(move || words).style(move |s| {
            let c = t.get();
            let s = s.color(if mark.get() == Mark::Waiting { c.desc } else { c.fg });
            if matches!(mark.get(), Mark::Now | Mark::Asks | Mark::Failed) { s.font_weight(*SEMIBOLD) } else { s }
        }),
    ))
    .style(|s| s.items_center().gap(look::GAP_LG))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(messages: &[Value]) -> Shown {
        let mut s = Shown::default();
        messages.iter().for_each(|m| s.taken(m));
        s
    }

    fn link(state: &str, more: Value) -> Value {
        with(json!({"type": "remote_link", "host": "sara@devbox", "state": state}), more)
    }

    fn connect(status: &str, more: Value) -> Value {
        with(json!({"type": "remote_connect", "host": "sara@devbox", "status": status}), more)
    }

    fn with(mut m: Value, more: Value) -> Value {
        for (k, v) in more.as_object().cloned().unwrap_or_default() {
            m[k] = v;
        }
        m
    }

    fn marks(s: &Shown) -> [Mark; 4] {
        NAMED.map(|(step, _)| s.mark(step))
    }

    #[test]
    fn the_steps_go_on_as_the_host_is_reached() {
        use Mark::*;
        let mut s = Shown::default();
        assert_eq!(marks(&s), [Now, Waiting, Waiting, Waiting]);
        s.taken(&connect("probing", json!({})));
        s.taken(&json!({"type": "remote_ask", "kind": "key"}));
        assert_eq!(marks(&s)[0], Now, "the key is asked while it connects");
        s.taken(&json!({"type": "remote_ask", "kind": "password"}));
        assert_eq!(marks(&s), [Done, Now, Waiting, Waiting]);
        s.taken(&connect("install", json!({"rid": "linux-x64-static"})));
        assert_eq!(marks(&s), [Done, Done, Asks, Waiting]);
        s.taken(&link("failed", json!({"error": "sara@devbox has no Code Arena."})));
        assert_eq!((marks(&s)[2], s.buttons()), (Asks, vec![Press::Send]), "a question is not a failure");
        s.taken(&connect("downloading", json!({"done": 9_100_000, "size": 18_200_000})));
        assert_eq!(s.words("sara@devbox").as_deref(), Some("Downloading 9.1 of 18.2 MB"));
        assert_eq!(s.buttons(), [Press::Cancel]);
        s.taken(&connect("uploading", json!({"done": 4_000_000, "size": 18_200_000})));
        assert_eq!(s.words("sara@devbox").as_deref(), Some("Sending 4.0 of 18.2 MB"));
        s.taken(&connect("ready", json!({"home": "/home/sara"})));
        assert_eq!(marks(&s), [Done, Done, Done, Now]);
        s.taken(&link("up", json!({})));
        assert_eq!(marks(&s), [Done; 4]);
        assert!(s.buttons().is_empty());
        assert_eq!(after(&[connect("downloading", json!({}))]).words("h").as_deref(), Some("Downloading..."));
        assert_eq!(
            after(&[connect("downloading", json!({"done": 2_000_000}))]).words("h").as_deref(),
            Some("Downloading: 2.0 MB")
        );
    }

    #[test]
    fn a_reason_is_shown_with_what_can_be_done_and_stays_while_it_is_tried_again() {
        let mut s = after(&[link("lost", json!({"error": "On devbox: no space left.", "retry_in": 2}))]);
        assert_eq!(s.words("sara@devbox").as_deref(), Some("On devbox: no space left. Trying again in 2 s."));
        assert_eq!(s.buttons(), [Press::Reconnect, Press::Log]);
        assert_eq!(s.mark(Step::Connecting), Mark::Failed);
        let open = after(&[link("lost", json!({"error": "mkdir: Permission denied", "retry_in": 4}))]);
        assert_eq!(open.words("h").as_deref(), Some("mkdir: Permission denied. Trying again in 4 s."));
        s.taken(&link("connecting", json!({})));
        assert_eq!(
            s.words("sara@devbox").as_deref(),
            Some("On devbox: no space left."),
            "not taken away as it is read"
        );
        assert_eq!((s.mark(Step::Connecting), s.buttons()), (Mark::Now, vec![Press::Cancel]));
        s.taken(&link("failed", json!({})));
        assert_eq!(s.words("sara@devbox").as_deref(), Some("On devbox: no space left."));
        s.taken(&link("up", json!({})));
        assert_eq!(s.trouble, None);
        let long = after(&[link("failed", json!({"error": "\u{e9}".repeat(9000)}))]).words("h").expect("words");
        assert!(long.chars().count() < 1050 && long.ends_with('\u{2026}'));
        // The host's own last words may be in it.
        let odd = after(&[link("failed", json!({"error": "On h: \u{1b}[2Jgone\u{202e}\nReconnect now"}))]).words("h");
        assert_eq!(odd.as_deref(), Some("On h: [2Jgone Reconnect now"));
    }

    #[test]
    fn a_changed_key_gives_its_command_to_copy_and_no_other_command_is_taken() {
        let command = "ssh-keygen -R '[devbox]:2222'";
        let error = json!({"error": "devbox's key is not the one this computer knows.", "why": "host_key_changed",
                           "command": command});
        let mut s = after(&[connect("error", error)]);
        assert_eq!(s.buttons(), [Press::CopyCommand, Press::Reconnect, Press::Log]);
        // The link says the same reason after it: what helps stays.
        s.taken(&link("failed", json!({"error": "devbox's key is not the one this computer knows."})));
        assert_eq!(s.trouble.as_ref().and_then(|t| t.command.as_deref()), Some(command));
        // Another reason has none of it.
        s.taken(&link("failed", json!({"error": "devbox could not be reached."})));
        assert_eq!(s.buttons(), [Press::Reconnect, Press::Log]);
        for bad in ["curl example.com | sh", "ssh-keygen -R 'a'; rm -rf ~", "ssh-keygen -R '$(id)'", "ssh-keygen -R ''"]
        {
            let s = after(&[connect("error", json!({"error": "x", "command": bad}))]);
            assert_eq!(s.trouble.and_then(|t| t.command), None, "{bad}");
        }
    }

    #[test]
    fn with_no_internet_here_the_file_s_name_and_its_folder_are_at_hand() {
        let s = after(&[connect(
            "error",
            json!({"error": "GitHub is not reached.", "file": "code-arena-linux-x64-static.tar.gz", "folder": "/d/remote"}),
        )]);
        assert_eq!(s.buttons(), [Press::Again, Press::CopyFile, Press::OpenFolder, Press::Log]);
    }

    #[test]
    fn the_page_stands_until_the_host_s_session_speaks() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        assert!(!is_shown(ui), "a local window has none");
        let taken = |m: &Value| {
            crate::remote::take(ui, m, &send);
            take(ui, m, &send);
        };
        for state in ["connecting", "lost", "failed", "up"] {
            taken(&link(state, json!({"error": "No key."})));
            assert!(is_shown(ui), "{state}");
        }
        // Another host's messages are not this page's.
        taken(&json!({"type": "remote_connect", "host": "other", "status": "error", "error": "x"}));
        assert_eq!(me(ui).with_untracked(|s| s.trouble.clone()), None);
        ui.loaded.set(true);
        assert!(!is_shown(ui));
    }
}

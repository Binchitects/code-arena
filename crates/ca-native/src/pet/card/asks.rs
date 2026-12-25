//! The questions that wait for the person, at the top of the PET's card: the turn's calls to allow, the agent's own
//! questions, a virtual machine's sign-in, a fix to be pushed, and the jobs'. Each can be opened in the window. Allow
//! once and Deny are there only where a yes can be trusted to be the person's:
//!
//! - this is the IDE's own PET, not the card of the process that stays: that one has Open alone, on every system, which
//!   shows the question whole in a window of its own.
//! - the card's window is not X11's ([`trusted`]): there any program can put keys and presses into any window, so a yes
//!   on it says nothing. Under XWayland it is the same.
//! - all of what the yes would let run is shown ([`Shown::whole`]): nothing is cut, and nothing in it can turn the words
//!   around it. What is not known to be whole counts as cut.
//! - it was pressed with the pointer, never with a key, and not before the questions stood still for [`STILL`]: a press
//!   meant for what was there before is not a yes to what came.
//!
//! There is no "always" here, whatever the session offers.

use std::time::{Duration, Instant};

use floem::kurbo::Point;
use floem::reactive::{Memo, RwSignal, SignalGet, SignalTrack, SignalUpdate, SignalWith, create_effect, create_memo};
use floem::style::TextOverflow;
use floem::views::{Decorators, dyn_stack, h_stack, label, scroll, v_stack};
use floem::{AnyView, IntoView};
use serde_json::{Value, json};

use super::by_pointer;
use crate::agent::ask::Asked;
use crate::icons::icon;
use crate::jobs::Job;
use crate::notify::{What, said};
use crate::state::{Send, Ui};
use crate::widgets::{MONO_FONT, form};

/// How long the questions have been as they are before an answer is taken.
pub const STILL: Duration = Duration::from_millis(600);
/// The most lines of a call that are shown, and the most characters of each: more is cut, and then not answered here.
/// How high the questions are at most, and at least where the card has less room for them.
const MOST_HIGH: f64 = 200.0;
const LEAST_HIGH: f64 = 44.0;
const LINES: usize = 14;
const LINE: usize = 240;

/// Whether a yes given on this desktop's windows is the person's: not on X11, where any program can press any button.
/// `wayland`: what `WAYLAND_DISPLAY` says, which is how the window library chooses.
pub fn trusted(os: &str, wayland: Option<std::ffi::OsString>) -> bool {
    match os {
        "windows" | "macos" => true,
        os => super::super::on_wayland(os == "linux", wayland),
    }
}

/// Whether an answer pressed at `now` is taken, the questions being as they are since `since`.
pub fn live(since: Option<Instant>, now: Instant) -> bool {
    since.is_some_and(|s| now.checked_duration_since(s).is_some_and(|d| d >= STILL))
}

/// What a call was asked with, as lines, and whether that is all of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub lines: Vec<String>,
    pub whole: bool,
}

/// A character that ends a line's sense or turns it around: what stands beside it may not be what it reads as.
fn turns(c: char) -> bool {
    (c.is_control() && c != '\t')
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{61c}')
}

impl Shown {
    /// Nothing is known of what it would do.
    fn unknown() -> Shown {
        Shown { lines: Vec::new(), whole: false }
    }

    fn of(all: Vec<String>, mut whole: bool) -> Shown {
        whole &= !all.is_empty() && all.len() <= LINES;
        let more = all.len().saturating_sub(LINES);
        let mut lines = Vec::new();
        for l in all.into_iter().take(LINES) {
            whole &= !l.chars().any(turns);
            let l: String = l.chars().map(|c| if turns(c) { '\u{fffd}' } else { c }).collect();
            if l.chars().count() > LINE {
                whole = false;
                lines.push(l.chars().take(LINE).chain(['…']).collect());
            } else {
                lines.push(l);
            }
        }
        if more > 0 {
            lines.push(format!("… {more} more lines"));
        }
        Shown { lines, whole }
    }

    /// Arguments by their names, a text on the lines after its name.
    fn arguments(v: &Value) -> Vec<String> {
        let a = crate::agent::calls::asked(v);
        let mut lines: Vec<String> = a.short.iter().map(|(k, v)| format!("{k}: {v}")).collect();
        for (k, text) in &a.code {
            lines.push(format!("{k}:"));
            // By line feeds alone, so that a lone carriage return is seen for what it is.
            lines.extend(text.split('\n').map(|l| format!("  {}", l.strip_suffix('\r').unwrap_or(l))));
        }
        lines.extend(a.rest.iter().flat_map(|r| r.lines().map(str::to_string)));
        lines
    }

    /// Of the turn's question (`ask`): of an edit the lines it would change, and every argument they do not show; else
    /// all its arguments.
    pub fn of_ask(m: &Value) -> Shown {
        let asked = Asked::of(m);
        if asked.arguments.is_null() {
            return Shown::unknown();
        }
        if asked.change.is_empty() {
            // A change that is not understood is not shown as its arguments either: the window has it.
            let none = m["change"].as_array().is_none_or(Vec::is_empty);
            return Shown::of(Shown::arguments(&asked.arguments), none);
        }
        let mut lines = match asked.arguments["path"].as_str() {
            Some(path) => vec![format!("path: {path}")],
            None => Vec::new(),
        };
        if let Value::Object(mut more) = asked.more() {
            more.remove("path");
            if !more.is_empty() {
                lines.extend(Shown::arguments(&Value::Object(more)));
            }
        }
        let mut whole = true;
        for (c, raw) in asked.change.iter().zip(m["change"].as_array().into_iter().flatten()) {
            // A note says what is not as it seems: not compared, not shown, one of several files.
            whole &= c.diff.more == 0 && !c.diff.named && raw["note"].is_null();
            lines.extend(c.heads.iter().cloned());
            let mut changed = 0;
            for l in &c.diff.lines {
                match l.op {
                    '+' | '-' => {
                        changed += 1;
                        lines.push(format!("{}{}", l.op, l.text));
                    }
                    ' ' => lines.push(format!(" {}", l.text)),
                    // Lines between two changes that are as they were.
                    '…' => lines.push("…".into()),
                    _ => whole = false,
                }
            }
            whole &= changed == c.diff.added + c.diff.removed;
        }
        Shown::of(lines, whole)
    }

    /// Of a job's question: what the driver gave of it, which says itself where it cut.
    pub fn of_job(j: &Job) -> Shown {
        if j.change.is_empty() {
            return if j.arguments.is_null() {
                Shown::unknown()
            } else {
                Shown::of(Shown::arguments(&j.arguments), true)
            };
        }
        let cut = |l: &String| {
            l.starts_with("… and ")
                || (l.contains(" … ") && l.ends_with(" more characters"))
                || l.trim_end().ends_with('…')
        };
        let whole = !j.change.iter().any(cut);
        Shown::of(j.change.clone(), whole)
    }
}

/// What a call is about, in a line: the first of its subject, and that it goes on.
fn about(subject: &str) -> String {
    const MOST: usize = 100;
    let mut lines = subject.lines().filter(|l| !l.trim().is_empty());
    let first = lines.next().unwrap_or("").trim();
    if first.chars().count() <= MOST && lines.next().is_none() {
        return first.to_string();
    }
    first.chars().take(MOST).chain(['…']).collect()
}

/// A question that waits, as its row has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Wait {
    /// The number its message has in the window's count of questions (`notify.rs`); none: a job's.
    n: Option<u64>,
    pub title: String,
    pub detail: String,
    pub shown: Shown,
    /// What answers it, yes and no; none: it is answered in the window (words, a password, a choice).
    answers: Option<(Value, Value)>,
    /// The job whose question it is.
    job: Option<Job>,
}

impl Wait {
    /// The session's message, when it is a question.
    fn of(m: &Value) -> Option<Wait> {
        let (what, title, detail) = said(m)?;
        let n = match what {
            What::Waiting { call: n } | What::Asks { id: n } => n,
            What::Ready | What::Failed => return None,
        };
        let mut w = Wait { n: Some(n), title, detail, shown: Shown::unknown(), answers: None, job: None };
        if m["type"] == "ask" {
            w.shown = Shown::of_ask(m);
            let asked = Asked::of(m);
            // All of it stands under this, line for line: said twice, a long call is twice as far from its answers.
            if !w.shown.lines.is_empty() {
                w.detail = about(&w.detail);
            }
            // How it waits and how it was read belong to what is allowed.
            let also = asked.waits().map(str::to_string).into_iter().chain(asked.risk.map(|r| r.line()));
            w.detail = std::iter::once(w.detail).chain(also).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
            let answer = |a: &str| json!({"type": "answer", "id": n, "answer": a});
            w.answers = Some((answer("yes"), answer("no")));
        }
        Some(w)
    }

    fn of_job(j: &Job) -> Wait {
        let title = if j.title.is_empty() { "A job waits for you".to_string() } else { j.title.clone() };
        let answers = crate::automation::answer_message(j, true).zip(crate::automation::answer_message(j, false));
        let detail = j.question.clone().unwrap_or_default();
        Wait { n: None, title, detail, shown: Shown::of_job(j), answers, job: Some(j.clone()) }
    }

    /// Yes and no, where they are offered: on a window whose presses are the person's, with all of it shown.
    pub fn offered(&self, trusted: bool) -> Option<(Value, Value)> {
        self.answers.clone().filter(|_| trusted && self.shown.whole)
    }

    fn key(&self) -> String {
        format!("{self:?}")
    }
}

/// The questions of the session, and since when what is shown is as it is.
#[derive(Clone, Copy)]
pub struct Asks {
    list: RwSignal<Vec<Wait>>,
    since: RwSignal<Option<Instant>>,
    session: RwSignal<String>,
}

impl crate::ext::State for Asks {
    fn new(ui: Ui) -> Self {
        Asks {
            list: ui.scope.create_rw_signal(Vec::new()),
            since: ui.scope.create_rw_signal(None),
            session: ui.scope.create_rw_signal(String::new()),
        }
    }
}

impl Asks {
    /// What is shown moved or is another: an answer counts from now.
    pub fn changed(self) {
        self.since.set(Some(Instant::now()));
    }

    fn over(self, n: u64) {
        if self.list.with_untracked(|l| l.iter().any(|w| w.n == Some(n))) {
            self.list.update(|l| l.retain(|w| w.n != Some(n)));
        }
    }
}

/// The session's word taken in: never taken away from the parts after.
pub fn take(ui: Ui, m: &Value) {
    let s = ui.state::<Asks>();
    if m["replay"] == true {
        return;
    }
    if let Some(n) = crate::notify::closes(m) {
        s.over(n);
    }
    match m["type"].as_str().unwrap_or("") {
        "state" => {
            let session = m["session"].as_str().unwrap_or("").to_string();
            if s.session.with_untracked(|had| *had != session) {
                let another = !s.session.with_untracked(String::is_empty);
                s.session.set(session);
                if another && !s.list.with_untracked(Vec::is_empty) {
                    s.list.set(Vec::new());
                }
            }
        }
        // What a turn asked goes with it; a watch's question is no turn's, nor is a sign-in.
        "turn_end" if s.list.with_untracked(|l| l.iter().any(|w| crate::notify::of_a_turn(w.n))) => {
            s.list.update(|l| l.retain(|w| !crate::notify::of_a_turn(w.n)));
        }
        _ => {}
    }
    if let Some(w) = Wait::of(m) {
        // Said again to a face that came back: the one there stays as it is.
        if !s.list.with_untracked(|l| l.contains(&w)) {
            s.list.update(|l| {
                l.retain(|x| x.n != w.n);
                l.push(w);
            });
        }
    }
}

/// All that waits: the session's own, then the jobs'.
pub fn waiting(ui: Ui, busy: Memo<Vec<Job>>) -> Memo<Vec<Wait>> {
    let s = ui.state::<Asks>();
    create_memo(move |_| {
        let mut all = s.list.get();
        busy.with(|jobs| all.extend(jobs.iter().filter(|j| j.state == "waiting").map(Wait::of_job)));
        all
    })
}

/// An answer sent, when it may be: the questions stood still long enough.
fn answer(ui: Ui, send: &Send, m: &Value, now: Instant) -> bool {
    let ok = live(ui.state::<Asks>().since.get_untracked(), now);
    if ok {
        send(m.clone());
    }
    ok
}

fn row(ui: Ui, send: Send, w: Wait, trusted: bool) -> AnyView {
    let t = ui.colors;
    let small = |s: floem::style::Style| {
        s.font_size(12.0).line_height(1.4).width_full().min_width(0.0).text_overflow(TextOverflow::Wrap)
    };
    let offered = w.offered(trusted);
    let (title, detail, shown) = (w.title.clone(), w.detail.clone(), w.shown.lines.join("\n"));
    let (no_detail, no_shown) = (detail.is_empty(), shown.is_empty());
    let why = match (w.answers.is_some(), w.shown.whole, trusted) {
        (true, false, _) => "Not all of it is shown here: open it to answer.",
        (true, true, false) if super::super::face::is_card() => {
            "Open it to answer: it is asked in a window of its own."
        }
        (true, true, false) => "Answer it in the window: on this desktop another program could press a button here.",
        _ => "",
    };
    let mut buttons: Vec<AnyView> = Vec::new();
    if let Some((yes, no)) = offered {
        let (s1, s2) = (send.clone(), send.clone());
        buttons.push(by_pointer(ui, "Allow once", true, move || {
            answer(ui, &s1, &yes, Instant::now());
        }));
        buttons.push(by_pointer(ui, "Deny", false, move || {
            answer(ui, &s2, &no, Instant::now());
        }));
    }
    let job = w.job;
    let open = move || match &job {
        Some(j) => super::open_job(ui, &send, j),
        None => super::show_main(ui),
    };
    let open = form::button(ui, || "Open".into(), false, || true, open).into_any();
    // With no answers here Open is all there is to press: beside the title, so that it is in sight however little room
    // the question has. Beside answers it comes after them, under all of what they answer.
    let beside = if buttons.is_empty() {
        open
    } else {
        buttons.push(open);
        floem::views::empty().into_any()
    };
    let no_answers = buttons.is_empty();
    v_stack((
        h_stack((
            icon("bell", 14.0).style(move |s| s.color(t.get().warning)),
            label(move || title.clone())
                .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_width(0.0).text_overflow(TextOverflow::Ellipsis)),
            beside,
        ))
        .style(|s| s.gap(6.0).items_center().width_full()),
        label(move || detail.clone()).style(move |s| small(s).apply_if(no_detail, |s| s.hide())),
        label(move || shown.clone())
            .style(move |s| small(s).font_family(MONO_FONT.clone()).apply_if(no_shown, |s| s.hide())),
        label(move || why).style(move |s| small(s).color(t.get().desc).apply_if(why.is_empty(), |s| s.hide())),
        floem::views::h_stack_from_iter(buttons)
            .style(move |s| s.gap(6.0).padding_top(2.0).apply_if(no_answers, |s| s.hide())),
    ))
    .style(move |s| {
        let c = t.get();
        s.width_full().gap(3.0).padding_horiz(10.0).padding_vert(6.0).border_bottom(1.0).border_color(c.widget_border)
    })
    .into_any()
}

/// The questions, no room taken while none waits. It takes no focus and has no default button.
pub fn view(ui: Ui, send: Send, all: Memo<Vec<Wait>>) -> AnyView {
    let s = ui.state::<Asks>();
    let trusted = !super::super::face::is_card() && trusted(std::env::consts::OS, std::env::var_os("WAYLAND_DISPLAY"));
    create_effect(move |_| {
        all.track();
        s.changed();
    });
    let rows = dyn_stack(move || all.get(), Wait::key, move |w| row(ui, send.clone(), w, trusted));
    // Another question at the top is read from its head, not from where the one before it was left.
    let head = create_memo(move |_| all.with(|l| l.first().map(Wait::key)));
    scroll(rows.style(|s| s.flex_col().width_full()))
        // Scrolled, another button may be under the pointer than a moment ago.
        .on_scroll(move |_| s.changed())
        .scroll_to(move || {
            head.track();
            Some(Point::ZERO)
        })
        // Given another place or less room by what is around it, the same.
        .on_resize(move |_| s.changed())
        .on_move(move |_| s.changed())
        .style(move |st| {
            // It gives way to what must stay in sight under it (an answer's first lines, the task about to be started
            // with its Start): the card's window has one size.
            st.width_full()
                .max_height(MOST_HIGH)
                .min_height(LEAST_HIGH)
                .flex_shrink(1.0_f32)
                .border_bottom(1.0)
                .border_color(ui.colors.get().widget_border)
                .apply_if(all.with(Vec::is_empty), |s| s.hide())
        })
        .into_any()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    fn ask(arguments: Value) -> Value {
        json!({"type": "ask", "id": 3, "tool": "run_shell", "subject": "ls", "always": "ls", "arguments": arguments})
    }

    #[test]
    fn a_call_is_said_in_one_line_above_all_of_it() {
        assert_eq!(about("ls -la"), "ls -la");
        assert_eq!(about("make\ncargo test"), "make…");
        assert_eq!(about(&"x".repeat(300)).chars().count(), 101);
        let w = Wait::of(&json!({"type": "ask", "id": 3, "tool": "run_shell", "subject": "make\ncargo test",
                                 "arguments": {"command": "make\ncargo test"}}))
        .expect("a question");
        assert_eq!(w.detail, "make…");
        assert_eq!(w.shown.lines, ["command:", "  make", "  cargo test"]);
        // Nothing of it can be shown here: what it is about stays whole, as the notice has it.
        let w = Wait::of(&json!({"type": "ask", "id": 3, "tool": "run_shell", "subject": "make\ncargo test"}))
            .expect("a question");
        assert_eq!(w.detail, "make\ncargo test");
    }

    #[test]
    fn a_yes_is_offered_only_where_no_other_program_can_press_it() {
        let some = |s: &str| Some(std::ffi::OsString::from(s));
        assert!(trusted("windows", None) && trusted("macos", None) && trusted("linux", some("wayland-0")));
        // X11, XWayland (the variable is taken away or empty then), and what is not known.
        assert!(!trusted("linux", None) && !trusted("linux", some("")) && !trusted("freebsd", some("wayland-0")));
        // A name the window library cannot read leaves it with X11's windows: no yes is taken there.
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            assert!(!trusted("linux", Some(std::ffi::OsString::from_vec(vec![b'w', 0xff]))));
        }
        let w = Wait::of(&ask(json!({"command": "ls"}))).expect("a question");
        assert!(w.offered(true).is_some() && w.offered(false).is_none());
    }

    #[test]
    fn what_is_cut_or_not_understood_or_turns_its_words_around_is_only_opened() {
        let whole = |a: Value| Shown::of_ask(&ask(a)).whole;
        assert!(whole(json!({"command": "ls -la\ncat a", "cwd": "."})));
        assert!(!whole(json!({"command": "x\n".repeat(LINES)})), "too many lines");
        assert!(!whole(json!({"command": "x".repeat(LINE + 1)})), "too long a line");
        assert!(!whole(json!({"command": "ls \u{202e}ab"})), "turned around");
        assert!(!whole(json!({"command": "rm a\rls  "})), "written over");
        assert!(!whole(Value::Null) && !whole(json!({})));
        // The driver's own cut is far past the card's.
        assert!(!whole(json!({"command": format!("{}…", "x".repeat(8_000))})));
    }

    #[test]
    fn an_edit_is_whole_when_every_line_it_changes_is_there_and_none_is_only_told_of() {
        let edit = |change: Value| {
            let args = json!({"path": "a.rs", "old_string": "one", "new_string": "two"});
            Shown::of_ask(&json!({"type": "ask", "id": 3, "tool": "edit_file", "arguments": args, "change": change}))
        };
        let lines = json!([["-", 1, 0, "one"], ["+", 0, 1, "two"], [" ", 2, 2, "three"]]);
        let ok = edit(json!([{"path": "a.rs", "added": 1, "removed": 1, "lines": lines, "more": 0}]));
        assert_eq!(
            ok,
            Shown { lines: ["path: a.rs", "-one", "+two", " three"].map(String::from).to_vec(), whole: true }
        );
        for bad in [
            json!([{"path": "a.rs", "added": 9, "removed": 1, "lines": lines, "more": 8}]),
            json!([{"path": "a.rs", "added": 9, "removed": 1, "lines": lines, "more": 0}]),
            json!([{"path": "a.rs", "added": 1, "removed": 1, "lines": lines, "more": 0, "note": "not compared"}]),
            json!([{"path": "", "added": 0, "removed": 0, "lines": [["…", 0, 0, ""]], "more": 0, "note": "2 more"}]),
            json!([{"path": "a.rs", "added": 1, "removed": 1}]),
            json!([{"path": "a.rs", "added": 1, "removed": 1, "more": 0,
                    "lines": [["-", 1, 0, "one"], ["?", 0, 1, "two"]]}]),
        ] {
            assert!(!edit(bad.clone()).whole, "{bad}");
        }
    }

    #[test]
    fn a_job_s_question_is_whole_unless_its_lines_say_that_they_are_cut() {
        let job = |change: &[&str]| Job {
            state: "waiting".into(),
            ask: Some(1),
            arguments: json!({"path": "a"}),
            change: change.iter().map(|s| s.to_string()).collect(),
            ..Job::default()
        };
        assert!(Shown::of_job(&job(&["-one", "+two"])).whole);
        assert!(Shown::of_job(&job(&[])).whole, "its arguments");
        for cut in ["… and 3 more lines", "+xxx … 12 more characters", "… and 2 more files"] {
            assert!(!Shown::of_job(&job(&["-one", cut])).whole, "{cut}");
        }
        assert!(
            !Shown::of_job(&Job { state: "waiting".into(), ask: Some(1), ..Job::default() }).whole,
            "nothing known"
        );
    }

    #[test]
    fn an_answer_is_that_one_call_s_and_is_taken_only_once_the_questions_stood_still() {
        let ui = Ui::new();
        let sent = Rc::new(RefCell::new(Vec::new()));
        let to = sent.clone();
        let send: Send = Rc::new(move |v| to.borrow_mut().push(v));
        let m = ask(json!({"command": "ls"}));
        take(ui, &m);
        let (yes, no) = ui.state::<Asks>().list.get_untracked()[0].offered(true).expect("offered");
        assert_eq!(yes, json!({"type": "answer", "id": 3, "answer": "yes"}));
        assert_eq!(no["answer"], "no");
        // The session offers an "always": the card never does.
        assert!(![&yes, &no].iter().any(|m| m.to_string().contains("always")));
        let now = Instant::now();
        assert!(!answer(ui, &send, &yes, now), "nothing was drawn yet");
        ui.state::<Asks>().since.set(Some(now));
        assert!(!answer(ui, &send, &yes, now + STILL - Duration::from_millis(1)));
        assert!(sent.borrow().is_empty());
        assert!(answer(ui, &send, &yes, now + STILL));
        assert_eq!(*sent.borrow(), [yes]);
        // Moved: it counts from there again.
        ui.state::<Asks>().changed();
        assert!(!answer(ui, &send, &no, now + STILL));
    }

    #[test]
    fn every_question_is_listed_and_goes_once_it_is_answered_anywhere_or_its_turn_ends() {
        let ui = Ui::new();
        let names =
            || -> Vec<String> { ui.state::<Asks>().list.get_untracked().iter().map(|w| w.detail.clone()).collect() };
        let m = ask(json!({"command": "ls"}));
        take(ui, &m);
        take(ui, &m);
        take(ui, &json!({"type": "question", "id": 4, "questions": [{"question": "Which?"}]}));
        take(ui, &json!({"type": "vm_login", "id": 1, "vm": "win", "hypervisor": "kvm"}));
        take(ui, &json!({"type": "pr_watch", "id": 1, "state": "question", "proposal": {"asks": "Push?"}}));
        assert_eq!(names().len(), 4);
        // Words, a password and a push are the window's: there is nothing to press here but Open.
        assert_eq!(ui.state::<Asks>().list.get_untracked().iter().filter(|w| w.offered(true).is_some()).count(), 1);
        take(ui, &json!({"type": "answered", "id": 3, "answer": "yes"}));
        assert_eq!(names()[0], "Which?");
        take(ui, &json!({"type": "turn_end", "ok": true}));
        assert_eq!(names().last().map(String::as_str), Some("Push?"));
        assert_eq!(names().len(), 1, "the sign-in is the turn's, as its bubble is");
        take(ui, &json!({"type": "pr_watch", "id": 1, "state": "pushing"}));
        assert!(names().is_empty());
        // Another session's questions are not this one's.
        take(ui, &json!({"type": "state", "session": "a"}));
        take(ui, &m);
        take(ui, &json!({"type": "state", "session": "a"}));
        assert_eq!(names().len(), 1);
        take(ui, &json!({"type": "state", "session": "b"}));
        assert!(names().is_empty());
    }
}

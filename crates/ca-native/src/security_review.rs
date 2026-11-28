//! Arena's security review in the Problems view: its findings are the `security` source's problems (the store's,
//! see `problems`); this part keeps what else the driver says of the review and shows it.
//!
//! - The line under the filter: "Security review of group/project at branch: 3 open findings, 2026-11-02" and its
//!   "in Arena" link (the review's page), or why there is none (not signed in, no review yet…).
//! - In the view's title, Read the security review again (`codeArena.securityReview.refresh`, also in the palette),
//!   spinning while Arena is asked.
//! - Fix with Code Arena on a finding gives the agent Arena's own words for it: the weakness, its path, its data
//!   flow and the references (`fix_words`).
//!
//! The driver is asked once for each folder and branch the session says (`security_review{}`); the button asks it
//! to read Arena again (`security_review{refresh: true}`). Each answer is `problems{source: "security", items,
//! review: {name, url, at, count} | {said}}`, each item with its `fix`.

use std::collections::HashMap;
use std::rc::Rc;

use floem::IntoView;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, h_stack, label};
use serde_json::{Value, json};

use crate::commands::{self, command};
use crate::ext::State;
use crate::icons::icon;
use crate::problems::Problem;
use crate::state::{Send, Ui};
use crate::widgets::tip::tooltip;

/// The source its findings are said by.
pub const SOURCE: &str = "security";
/// Read the security review again.
pub const REFRESH: &str = "codeArena.securityReview.refresh";
const REFRESH_TITLE: &str = "Read the security review again";

/// What the driver said of the review.
#[derive(Clone, Debug, PartialEq)]
enum Review {
    /// The review read: `name` ("group/project at branch"), its page, when it ended, its open findings.
    Read { name: String, url: String, at: String, count: usize },
    /// Why there is none to show.
    Said(String),
}

/// A finding as the agent is asked about it: its file, line and message.
type Key = (String, usize, String);

#[derive(Clone, Copy)]
struct Kept {
    review: RwSignal<Option<Review>>,
    fixes: RwSignal<Rc<HashMap<Key, String>>>,
    asking: RwSignal<bool>,
    /// The folder and branch the driver was asked for last.
    asked: RwSignal<(String, String)>,
}

impl State for Kept {
    fn new(ui: Ui) -> Kept {
        Kept {
            review: ui.scope.create_rw_signal(None),
            fixes: ui.scope.create_rw_signal(Rc::new(HashMap::new())),
            asking: ui.scope.create_rw_signal(false),
            asked: ui.scope.create_rw_signal((String::new(), String::new())),
        }
    }
}

fn kept(ui: Ui) -> Kept {
    ui.state::<Kept>()
}

fn review_of(v: &Value) -> Option<Review> {
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    if let Some(said) = v["said"].as_str().filter(|s| !s.is_empty()) {
        return Some(Review::Said(said.to_string()));
    }
    let name = s("name");
    (!name.is_empty()).then(|| Review::Read {
        name,
        url: s("url"),
        at: s("at"),
        count: v["count"].as_u64().unwrap_or(0) as usize,
    })
}

/// The line's words (without the link).
fn line_text(r: &Review) -> String {
    match r {
        Review::Said(said) => said.clone(),
        Review::Read { name, at, count, .. } => {
            let findings = if *count == 1 { "finding" } else { "findings" };
            let day = at.get(..10).filter(|d| d.len() == 10).map(|d| format!(", {d}")).unwrap_or_default();
            format!("Security review of {name}: {count} open {findings}{day}")
        }
    }
}

fn key_of(p: &Problem) -> Key {
    (p.path.clone(), p.line, p.message.clone())
}

/// The fixes of a `problems` message's items, by finding, each item read as the store reads it.
fn fixes_of(m: &Value, folder: &str) -> HashMap<Key, String> {
    let items = m["items"].as_array().map(Vec::as_slice).unwrap_or_default();
    items
        .iter()
        .filter_map(|i| {
            let fix = i["fix"].as_str().filter(|f| !f.is_empty())?;
            let p = crate::problems::read(&json!({"items": [i]}), folder).pop()?;
            Some((key_of(&p), fix.to_string()))
        })
        .collect()
}

/// What asks the agent to fix these problems, when a finding of the review is among them: Arena's words for each
/// finding, and the rest as `plain` says them. None: no finding of the review is among them.
pub fn fix_words(
    ui: Ui,
    problems: &[(String, Problem)],
    plain: impl Fn(&[(String, Problem)]) -> String,
) -> Option<String> {
    let fixes = kept(ui).fixes.get_untracked();
    let (asks, rest): (Vec<_>, Vec<_>) = problems
        .iter()
        .map(|(s, p)| (s, p, (s == SOURCE).then(|| fixes.get(&key_of(p)).cloned()).flatten()))
        .partition(|(_, _, f)| f.is_some());
    if asks.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = asks.into_iter().filter_map(|(_, _, f)| f).collect();
    let rest: Vec<(String, Problem)> = rest.into_iter().map(|(s, p, _)| (s.clone(), p.clone())).collect();
    if !rest.is_empty() {
        parts.push(plain(&rest));
    }
    Some(parts.join("\n\n---\n\n"))
}

/// Arena asked again for the review.
fn refresh(ui: Ui, send: &Send) {
    let k = kept(ui);
    if !k.asking.get_untracked() {
        k.asking.set(true);
    }
    send(json!({"type": "security_review", "refresh": true}));
}

/// The line under the filter: the review, or why there is none; nothing before the driver said.
pub fn line(ui: Ui) -> impl IntoView {
    let t = ui.colors;
    let k = kept(ui);
    let review = create_memo(move |_| k.review.get());
    let words = label(move || review.with(|r| r.as_ref().map(line_text).unwrap_or_default())).style(move |s| {
        s.color(t.get().desc).text_overflow(TextOverflow::Wrap).min_width(0.0).flex_grow(1.0_f32).flex_basis(0.0)
    });
    let url = move || review.with(|r| if let Some(Review::Read { url, .. }) = r { url.clone() } else { String::new() });
    let link = h_stack((label(|| "in Arena"), icon("link-external", 12.0)))
        .on_click_stop(move |_| {
            let u = url();
            if !u.is_empty() {
                crate::citations::browse(&u);
            }
        })
        .style(move |s| {
            let c = t.get();
            s.gap(2.0)
                .flex_shrink(0.0_f32)
                .items_center()
                .color(c.link)
                .cursor(CursorStyle::Pointer)
                .apply_if(url().is_empty(), |s| s.hide())
        });
    h_stack((icon("shield", 14.0).style(|s| s.flex_shrink(0.0_f32).margin_top(1.0)), words, link)).style(move |s| {
        s.gap(6.0)
            .items_start()
            .padding_horiz(20.0)
            .padding_vert(3.0)
            .font_size(12.0)
            .color(t.get().desc)
            .apply_if(review.with(Option::is_none), |s| s.hide())
    })
}

/// Read the security review again, in the view's title.
pub fn action(ui: Ui, send: Send) -> impl IntoView {
    let t = ui.colors;
    let k = kept(ui);
    let asking = create_memo(move |_| k.asking.get());
    let button = crate::widgets::action_dim(
        t,
        "refresh",
        move || asking.get(),
        move || {
            if !k.asking.get_untracked() {
                refresh(ui, &send);
            }
        },
    );
    tooltip(button, || label(|| REFRESH_TITLE))
}

/// What it adds to the window's registries, once at start: Read the security review again in the palette.
pub fn register(ui: Ui, _send: &Send) {
    let _ = kept(ui);
    commands::add(command(REFRESH, "Code Arena", REFRESH_TITLE, refresh));
}

/// The session's messages that are this part's, taken in; none is taken away from the parts after it.
pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    let k = kept(ui);
    match m["type"].as_str().unwrap_or("") {
        "state" => {
            let now = (m["folder"].as_str().unwrap_or("").to_string(), m["branch"].as_str().unwrap_or("").to_string());
            if !now.0.is_empty() && k.asked.with_untracked(|a| *a != now) {
                let refresh = k.asked.with_untracked(|a| a.0 == now.0);
                k.asked.set(now);
                send(json!({"type": "security_review", "refresh": refresh}));
            }
        }
        "problems" if m["source"].as_str() == Some(SOURCE) => {
            let review = review_of(&m["review"]);
            if k.review.with_untracked(|r| *r != review) {
                k.review.set(review);
            }
            let fixes = fixes_of(m, &ui.folder.get_untracked());
            if k.fixes.with_untracked(|f| **f != fixes) {
                k.fixes.set(Rc::new(fixes));
            }
            if k.asking.get_untracked() {
                k.asking.set(false);
            }
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::decor::Severity;

    fn answer() -> Value {
        json!({"type": "problems", "source": "security", "items": [
            {"path": "src/db.rs", "line": 4, "col": 0, "severity": "error", "code": "CWE-89",
             "message": "SQL injection", "fix": "Fix this security weakness in src/db.rs at line 4: CWE-89"},
            {"path": "src/a.rs", "line": 1, "col": 0, "severity": "info", "code": "CWE-1", "message": "Low", "fix": ""}],
            "review": {"name": "pay/api at main", "url": "https://arena.test/code/security/s", "at": "2026-11-02T10:00:00Z",
                       "count": 2}})
    }

    #[test]
    fn the_review_is_said_on_its_line() {
        let r = review_of(&answer()["review"]).expect("in the test");
        assert_eq!(line_text(&r), "Security review of pay/api at main: 2 open findings, 2026-11-02");
        let one = Review::Read { name: "g/p".into(), url: String::new(), at: String::new(), count: 1 };
        assert_eq!(line_text(&one), "Security review of g/p: 1 open finding");
        assert_eq!(review_of(&json!({"said": "Not signed in"})), Some(Review::Said("Not signed in".into())));
        assert_eq!(review_of(&Value::Null), None);
    }

    #[test]
    fn fix_gives_the_agent_arenas_words_for_a_finding() {
        let ui = Ui::new();
        let sent = Rc::new(RefCell::new(Vec::<Value>::new()));
        let s2 = sent.clone();
        let send: Send = Rc::new(move |v| s2.borrow_mut().push(v));
        assert!(!take(ui, &answer(), &send));
        let p = |path: &str, line: usize, msg: &str| Problem {
            path: path.into(),
            line,
            col: 0,
            end_line: None,
            end_col: None,
            severity: Severity::Error,
            code: "CWE-89".into(),
            message: msg.into(),
        };
        let plain = |ps: &[(String, Problem)]| format!("plain {}", ps.len());
        let finding = (SOURCE.to_string(), p("src/db.rs", 4, "SQL injection"));
        let words = fix_words(ui, std::slice::from_ref(&finding), plain).expect("in the test");
        assert!(words.starts_with("Fix this security weakness in src/db.rs"));
        let other = ("check".to_string(), p("src/db.rs", 4, "SQL injection"));
        let both = fix_words(ui, &[finding, other.clone()], plain).expect("in the test");
        assert!(both.ends_with("\n\n---\n\nplain 1"));
        assert_eq!(fix_words(ui, &[other], plain), None);
        // No fix of its own: the plain words.
        assert_eq!(fix_words(ui, &[(SOURCE.into(), p("src/a.rs", 1, "Low"))], plain), None);
    }

    #[test]
    fn the_driver_is_asked_once_per_folder_and_again_for_another_branch() {
        let ui = Ui::new();
        let sent = Rc::new(RefCell::new(Vec::<Value>::new()));
        let s2 = sent.clone();
        let send: Send = Rc::new(move |v| s2.borrow_mut().push(v));
        let state = |b: &str| json!({"type": "state", "folder": "/w", "branch": b});
        take(ui, &state("main"), &send);
        take(ui, &state("main"), &send);
        take(ui, &state("dev"), &send);
        let asked: Vec<bool> = sent.borrow().iter().map(|v| v["refresh"].as_bool().expect("in the test")).collect();
        assert_eq!(asked, vec![false, true]);
        refresh(ui, &send);
        assert!(kept(ui).asking.get_untracked());
        take(ui, &answer(), &send);
        assert!(!kept(ui).asking.get_untracked());
    }
}

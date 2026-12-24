//! The plan as a file: `.code-arena/plans/<slug>.md`, written after each change to the plan and read back when the
//! person has edited it. The plan kept with the session stays the source of truth: the file is its readable copy,
//! and what the person changes in it is applied to the plan by a reload (`/plan reload`) or by their approval.
//!
//! The file is front matter, then the steps:
//!
//! ```text
//! ---
//! title: Make the parser stream
//! goal: Parse a file without holding it whole.
//! review: proposed
//! session: 1f3a9c
//! updated: 2026-12-22T10:00:00Z
//! ---
//!
//! - [x] 1. Read the parser
//!   check: the entry points are known
//! - [/] 2. Write the stream reader
//!   check: cargo test -p parser
//!   files: src/stream.rs, src/lib.rs
//!   after: 1
//!   notes: keep the old reader until the tests pass
//!     a second line of notes is indented four spaces
//! - [ ] 3. Remove the old reader
//!   after: 2
//! ```
//!
//! A step's mark is `[ ]` to do, `[/]` doing, `[x]` done, `[!]` blocked. What the file does not hold (the symbols
//! of a step, what a check printed, its impact) stays with the plan and is kept by step number when the file is read.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::{BLOCKED, DOING, DONE, MOST_STEPS, Plan, PlanBook, Step, TODO, cut};

/// Where plans are kept, below the folder's root; always written with `/`.
pub const DIR: &str = ".code-arena/plans";
/// The longest a plan's file may be read at (a larger one is refused: nobody writes a plan that long).
const MOST_BYTES: u64 = 1_000_000;
const MOST_FILES: usize = 50;

/// What time it is, as the `updated` line says it: injected, so that nothing depends on the clock.
pub type Clock = Arc<dyn Fn() -> String + Send + Sync>;

/// The system's time, to the second.
pub fn system_clock() -> Clock {
    Arc::new(super::chrono_now)
}

/// A line of the file that cannot be read: `line` counts from 1 (0: the file as a whole).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line == 0 { f.write_str(&self.message) } else { write!(f, "line {}: {}", self.line, self.message) }
    }
}

fn bad<T>(line: usize, message: impl Into<String>) -> Result<T, ParseError> {
    Err(ParseError { line, message: message.into() })
}

/// What the file says of the plan, as the person left it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edited {
    pub title: String,
    pub goal: Option<String>,
    pub review: Option<String>,
    pub session: Option<String>,
    pub updated: Option<String>,
    pub steps: Vec<EditedStep>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditedStep {
    /// The line of its first row in the file.
    pub line: usize,
    /// Its number; none: the person added it with no number.
    pub number: Option<u32>,
    pub status: &'static str,
    pub title: String,
    pub check: Option<String>,
    pub reproduce: Option<String>,
    pub files: Vec<String>,
    pub after: Vec<u32>,
    pub notes: Option<String>,
}

fn mark(status: &str) -> char {
    match status {
        DOING => '/',
        DONE => 'x',
        BLOCKED => '!',
        _ => ' ',
    }
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `key: first line`, the others indented by `indent` spaces.
fn field(out: &mut String, lead: &str, key: &str, value: &str, indent: usize) {
    let mut lines = value.lines();
    out.push_str(lead);
    out.push_str(key);
    out.push(':');
    let first = lines.next().unwrap_or("").trim_end();
    if !first.is_empty() {
        out.push(' ');
        out.push_str(first);
    }
    out.push('\n');
    for l in lines {
        out.push_str(&" ".repeat(indent));
        out.push_str(l.trim_end());
        out.push('\n');
    }
}

/// The plan as the file says it. `session` and `updated` are said in the front matter when they are not empty.
pub fn render(plan: &Plan, session: &str, updated: &str) -> String {
    let mut o = String::from("---\n");
    field(&mut o, "", "title", &one_line(&plan.title), 2);
    if let Some(g) = plan.goal.as_deref().filter(|g| !g.trim().is_empty()) {
        field(&mut o, "", "goal", g.trim(), 2);
    }
    if let Some(r) = &plan.review {
        field(&mut o, "", "review", r, 2);
    }
    if !session.is_empty() {
        field(&mut o, "", "session", &one_line(session), 2);
    }
    if !updated.is_empty() {
        field(&mut o, "", "updated", &one_line(updated), 2);
    }
    o.push_str("---\n\n");
    for s in &plan.steps {
        o.push_str(&format!("- [{}] {}. {}\n", mark(&s.status), s.number, one_line(&s.title)));
        if let Some(c) = s.check.as_deref().filter(|c| !c.trim().is_empty()) {
            field(&mut o, "  ", "check", c.trim(), 4);
        }
        if let Some(c) = s.reproduce.as_deref().filter(|c| !c.trim().is_empty()) {
            field(&mut o, "  ", "reproduce", c.trim(), 4);
        }
        if !s.files.is_empty() {
            let files: Vec<String> = s.files.iter().map(|f| f.replace('\\', "/")).collect();
            field(&mut o, "  ", "files", &files.join(", "), 4);
        }
        if !s.depends_on.is_empty() {
            let after: Vec<String> = s.depends_on.iter().map(u32::to_string).collect();
            field(&mut o, "  ", "after", &after.join(", "), 4);
        }
        if let Some(n) = s.notes.as_deref().filter(|n| !n.trim().is_empty()) {
            field(&mut o, "  ", "notes", n.trim(), 4);
        }
    }
    o
}

/// A step's first row: `- [ ] 3. title` (the number is optional).
fn step_row(line: usize, row: &str) -> Result<EditedStep, ParseError> {
    let Some(rest) = row.strip_prefix("- [") else { return bad(line, "a step starts with - [ ]") };
    let mut chars = rest.chars();
    let (m, close) = (chars.next(), chars.next());
    let status = match (m, close) {
        (Some(' '), Some(']')) => TODO,
        (Some('/'), Some(']')) => DOING,
        (Some('x' | 'X'), Some(']')) => DONE,
        (Some('!'), Some(']')) => BLOCKED,
        _ => return bad(line, "a step's mark is [ ] to do, [/] doing, [x] done or [!] blocked"),
    };
    let text = chars.as_str().trim();
    let digits = text.chars().take_while(char::is_ascii_digit).count();
    let (number, title) = match text[digits..].strip_prefix('.') {
        Some(after) if digits > 0 && (after.is_empty() || after.starts_with(char::is_whitespace)) => {
            let n: u32 = match text[..digits].parse() {
                Ok(n) if n > 0 => n,
                _ => return bad(line, "steps count from 1"),
            };
            (Some(n), after.trim())
        }
        _ => (None, text),
    };
    if title.is_empty() {
        return bad(line, "a step needs a title");
    }
    Ok(EditedStep {
        line,
        number,
        status,
        title: cut(title, 300),
        check: None,
        reproduce: None,
        files: vec![],
        after: vec![],
        notes: None,
    })
}

fn numbers(line: usize, value: &str) -> Result<Vec<u32>, ParseError> {
    let mut out = Vec::new();
    for w in value.split([',', ' ']).map(|w| w.trim().trim_start_matches('#')).filter(|w| !w.is_empty()) {
        match w.parse::<u32>() {
            Ok(n) => out.push(n),
            Err(_) => return bad(line, format!("after: names steps by number, not \"{w}\"")),
        }
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

/// The text of a value with continuation lines: the first, then the others (a blank line kept between them).
fn joined(first: &str, rest: &[String]) -> Option<String> {
    let mut all = vec![first.trim().to_string()];
    all.extend(rest.iter().cloned());
    while all.last().is_some_and(String::is_empty) {
        all.pop();
    }
    let text = all.join("\n");
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// Reads the file. A line it cannot read is named by its number, and nothing of the file is taken.
pub fn parse(text: &str) -> Result<Edited, ParseError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.lines().enumerate().map(|(i, l)| (i + 1, l.trim_end()));
    let Some((first_no, first)) = lines.by_ref().find(|(_, l)| !l.trim().is_empty()) else {
        return bad(0, "the file is empty");
    };
    if first != "---" {
        return bad(first_no, "the file starts with front matter: a line of three dashes, then title: and the rest");
    }
    // The front matter: `key: value`, a value's other lines indented.
    let mut keys: Vec<(String, Vec<String>, usize)> = Vec::new();
    let mut blanks = 0usize;
    let mut closed = false;
    for (no, l) in lines.by_ref() {
        if l == "---" {
            closed = true;
            break;
        }
        if l.trim().is_empty() {
            blanks += 1;
            continue;
        }
        if l.starts_with([' ', '\t']) {
            let Some(last) = keys.last_mut() else { return bad(no, "a line of the front matter is key: value") };
            for _ in 0..blanks {
                last.1.push(String::new());
            }
            blanks = 0;
            last.1.push(l.strip_prefix("  ").unwrap_or(l.trim_start()).to_string());
            continue;
        }
        blanks = 0;
        let Some((k, v)) = l.split_once(':') else { return bad(no, "a line of the front matter is key: value") };
        keys.push((k.trim().to_ascii_lowercase(), vec![v.trim().to_string()], no));
    }
    if !closed {
        return bad(first_no, "the front matter is not closed by a line of three dashes");
    }
    let mut edited = Edited::default();
    for (k, v, _) in &keys {
        let value = joined(&v[0], &v[1..]);
        match k.as_str() {
            "title" => edited.title = cut(&one_line(value.as_deref().unwrap_or("")), 200),
            "goal" => edited.goal = value.map(|g| cut(&g, 4000)),
            "review" => edited.review = value,
            "session" => edited.session = value,
            "updated" => edited.updated = value,
            _ => {}
        }
    }
    // The steps.
    #[derive(PartialEq, Clone, Copy)]
    enum In {
        Nothing,
        Check,
        Reproduce,
        Notes,
    }
    struct Open {
        step: EditedStep,
        check: Option<(String, Vec<String>)>,
        reproduce: Option<(String, Vec<String>)>,
        notes: Option<(String, Vec<String>)>,
    }
    fn finish(o: Open, into: &mut Vec<EditedStep>) {
        let mut s = o.step;
        s.check = o.check.and_then(|(f, r)| joined(&f, &r)).map(|c| cut(&c, 1000));
        s.reproduce = o.reproduce.and_then(|(f, r)| joined(&f, &r)).map(|c| cut(&c, 1000));
        s.notes = o.notes.and_then(|(f, r)| joined(&f, &r)).map(|n| cut(&n, 4000));
        into.push(s);
    }
    let mut steps: Vec<EditedStep> = Vec::new();
    let mut open: Option<Open> = None;
    let mut within = In::Nothing;
    let mut blanks = 0usize;
    for (no, l) in lines {
        if l.trim().is_empty() {
            blanks += 1;
            continue;
        }
        let pending = std::mem::take(&mut blanks);
        if l.starts_with('#') {
            continue;
        }
        if l.starts_with("- [") {
            if let Some(o) = open.take() {
                finish(o, &mut steps);
            }
            if steps.len() >= MOST_STEPS {
                return bad(no, format!("a plan holds at most {MOST_STEPS} steps"));
            }
            let step = step_row(no, l)?;
            if let Some(n) = step.number
                && steps.iter().any(|s| s.number == Some(n))
            {
                return bad(no, format!("step {n} is there twice"));
            }
            open = Some(Open { step, check: None, reproduce: None, notes: None });
            within = In::Nothing;
            continue;
        }
        let Some(o) = open.as_mut() else {
            return bad(no, "a step is a line like - [ ] 1. title");
        };
        let indent = l.len() - l.trim_start().len();
        if within != In::Nothing && indent >= 4 {
            let more = match within {
                In::Check => o.check.as_mut(),
                In::Reproduce => o.reproduce.as_mut(),
                _ => o.notes.as_mut(),
            };
            if let Some((_, rest)) = more {
                for _ in 0..pending {
                    rest.push(String::new());
                }
                rest.push(l.strip_prefix("    ").unwrap_or(l.trim_start()).to_string());
            }
            continue;
        }
        if indent == 0 {
            return bad(
                no,
                "a step is a line like - [ ] 1. title (its check:, reproduce:, files:, after: and notes: are indented)",
            );
        }
        let Some((k, v)) = l.trim_start().split_once(':') else {
            return bad(no, "a step's lines are check:, reproduce:, files:, after: or notes:");
        };
        within = In::Nothing;
        let key = k.trim().to_ascii_lowercase();
        match key.as_str() {
            "check" | "reproduce" | "notes" => {
                let (slot, now) = match key.as_str() {
                    "check" => (&mut o.check, In::Check),
                    "reproduce" => (&mut o.reproduce, In::Reproduce),
                    _ => (&mut o.notes, In::Notes),
                };
                if slot.is_some() {
                    return bad(no, format!("{key}: is there twice in step {}", o.step.number.unwrap_or(0)));
                }
                *slot = Some((v.trim().to_string(), vec![]));
                within = now;
            }
            "files" => {
                if !o.step.files.is_empty() {
                    return bad(no, "files: is there twice");
                }
                o.step.files = v
                    .split(',')
                    .map(|f| f.trim().replace('\\', "/"))
                    .filter(|f| !f.is_empty())
                    .map(|f| cut(&f, 300))
                    .take(MOST_FILES)
                    .collect();
            }
            "after" => {
                if !o.step.after.is_empty() {
                    return bad(no, "after: is there twice");
                }
                o.step.after = numbers(no, v)?;
            }
            other => {
                return bad(
                    no,
                    format!("\"{other}:\" is not a line of a step (check:, reproduce:, files:, after:, notes:)"),
                );
            }
        }
    }
    if let Some(o) = open.take() {
        finish(o, &mut steps);
    }
    edited.steps = steps;
    Ok(edited)
}

/// What a reload changed in the plan, by step number.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    pub added: Vec<u32>,
    pub removed: Vec<u32>,
    pub changed: Vec<u32>,
    /// Said besides: a step that was doing and is to do again.
    pub notes: Vec<String>,
    /// The title or goal changed.
    pub head: bool,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty() && !self.head
    }

    /// In words, for the person.
    pub fn words(&self) -> String {
        if self.is_empty() {
            return "The file holds the plan as it is: nothing changed.".into();
        }
        let list = |v: &[u32]| v.iter().map(u32::to_string).collect::<Vec<_>>().join(", ");
        let mut parts = Vec::new();
        if self.head {
            parts.push("title or goal changed".to_string());
        }
        if !self.added.is_empty() {
            parts.push(format!("added step {}", list(&self.added)));
        }
        if !self.removed.is_empty() {
            parts.push(format!("removed step {}", list(&self.removed)));
        }
        if !self.changed.is_empty() {
            parts.push(format!("changed step {}", list(&self.changed)));
        }
        let mut said = format!("The plan is read from the file: {}.", parts.join("; "));
        for n in &self.notes {
            said.push(' ');
            said.push_str(n);
        }
        said
    }
}

/// The plan with what the person changed in the file: its title and goal; steps by number (a step the file lacks is
/// removed, one it adds is added, a title, check, files, after and notes taken as written); a step with no number
/// is added at the end. A step's status is taken only where the person changed it: `baseline` is what the file said
/// when it was last written (none: the plan's own statuses). The review stays as it is (a proposed plan stays
/// proposed until it is approved), and what the file does not hold stays with the step.
pub fn apply_edit(plan: &Plan, edited: &Edited, baseline: Option<&Edited>) -> Result<(Plan, Changes), ParseError> {
    let mut changes = Changes::default();
    // The numbers: the file's own, and the next ones for the steps added with none.
    let mut next =
        plan.steps.iter().map(|s| s.number).chain(edited.steps.iter().filter_map(|s| s.number)).max().unwrap_or(0);
    let numbered: Vec<(u32, &EditedStep)> = edited
        .steps
        .iter()
        .map(|s| {
            let n = s.number.unwrap_or_else(|| {
                next += 1;
                next
            });
            (n, s)
        })
        .collect();
    let have: Vec<u32> = numbered.iter().map(|(n, _)| *n).collect();
    let mut steps: Vec<Step> = Vec::new();
    let mut begun: Vec<u32> = Vec::new();
    for (n, e) in &numbered {
        if let Some(d) = e.after.iter().find(|d| !have.contains(d) || *d == n) {
            return bad(
                e.line,
                if d == n {
                    format!("step {n} waits for itself")
                } else {
                    format!("step {n} waits for step {d}, which the file does not have")
                },
            );
        }
        let old = plan.steps.iter().find(|s| s.number == *n);
        let mut step = old.cloned().unwrap_or_else(|| Step::new(*n));
        step.title = e.title.clone();
        if step.check != e.check {
            step.check = e.check.clone();
            step.clear_check();
        }
        step.show_with(e.reproduce.as_deref());
        step.files = e.files.clone();
        step.depends_on = e.after.clone();
        step.notes = e.notes.clone();
        // A status is the person's only where the file differs from what it said before.
        match old {
            None => {
                step.status = e.status.to_string();
                if e.status == DOING {
                    begun.push(*n);
                }
            }
            Some(o) => {
                let said = baseline
                    .and_then(|b| b.steps.iter().find(|b| b.number == Some(*n)))
                    .map_or(o.status.as_str(), |b| b.status);
                if said != e.status && o.status != e.status {
                    if e.status == DOING {
                        step.clear_check();
                        begun.push(*n);
                    }
                    step.status = e.status.to_string();
                }
            }
        }
        match old {
            None => changes.added.push(*n),
            Some(o) if *o != step => changes.changed.push(*n),
            Some(_) => {}
        }
        steps.push(step);
    }
    changes.removed = plan.steps.iter().filter(|s| !have.contains(&s.number)).map(|s| s.number).collect();
    // One step is doing at a time: the one the person began (the last, if several).
    let doing: Vec<u32> = steps.iter().filter(|s| s.status == DOING).map(|s| s.number).collect();
    if doing.len() > 1 {
        let keep = begun.last().copied().filter(|n| doing.contains(n)).unwrap_or(doing[doing.len() - 1]);
        for s in steps.iter_mut().filter(|s| s.status == DOING && s.number != keep) {
            s.status = TODO.into();
            changes.notes.push(format!("Step {} is to do again, as step {keep} is doing.", s.number));
            if !changes.changed.contains(&s.number) && !changes.added.contains(&s.number) {
                changes.changed.push(s.number);
            }
        }
    }
    steps.sort_by_key(|s| s.number);
    changes.changed.sort_unstable();
    let title = if edited.title.trim().is_empty() { plan.title.clone() } else { edited.title.clone() };
    changes.head = title != plan.title || edited.goal != plan.goal;
    let made = Plan {
        title,
        goal: edited.goal.clone(),
        steps,
        review: plan.review.clone(),
        critique: plan.critique.clone(),
        file: plan.file.clone(),
    };
    made.validate().map_err(|e| ParseError { line: 0, message: e.0 })?;
    Ok((made, changes))
}

/// The file's name from the plan's title: lowercase letters, digits and dashes.
pub fn slug(title: &str) -> String {
    let mut out = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let out: String = out.trim_matches('-').chars().take(48).collect();
    let out = out.trim_matches('-').to_string();
    if out.is_empty() { "plan".into() } else { out }
}

/// Whether a stored path is one of ours: below the plans folder, one name, `/` only, no way out.
pub fn is_plan_path(rel: &str) -> bool {
    rel.strip_prefix(DIR).and_then(|r| r.strip_prefix('/')).and_then(|r| r.strip_suffix(".md")).is_some_and(|n| {
        !n.is_empty() && !n.starts_with('.') && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    })
}

/// The file's text without its `updated:` line: what tells a changed file from a rewritten one.
fn without_time(text: &str) -> String {
    text.lines().filter(|l| !l.starts_with("updated:")).collect::<Vec<_>>().join("\n")
}

/// A short, stable hash of text (FNV-1a), to tell whether the file changed.
pub fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// A line for the model, saying where the plan is kept and that the person may edit it: for the note that tells a
/// fresh start of the plan, and the result of a plan proposed in plan mode. None when the plan has no file.
pub fn plan_file_note(plan: &Plan) -> Option<String> {
    let file = plan.file.as_deref().filter(|f| is_plan_path(f))?;
    Some(format!("Plan saved to {file}; the person may edit it (what they change is taken as theirs)."))
}

#[derive(Default)]
struct State {
    /// The file's path below the root, once chosen.
    rel: Option<String>,
    /// What the file held when we last wrote it or applied it, and its hash.
    text: Option<String>,
    hash: Option<u64>,
    /// The hash of the plan as written without the time: an unchanged plan is not written again.
    body: Option<u64>,
    /// Why the last write failed.
    error: Option<String>,
}

/// The plan's file in a folder, for one session. Held by the [`PlanBook`], which writes it after each change.
pub struct PlanFile {
    root: PathBuf,
    session: String,
    clock: Clock,
    state: Mutex<State>,
}

impl std::fmt::Debug for PlanFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlanFile").field("root", &self.root).field("session", &self.session).finish()
    }
}

impl PlanFile {
    pub fn new(root: &Path, session: &str, clock: Clock) -> Self {
        PlanFile { root: root.to_path_buf(), session: session.to_string(), clock, state: Mutex::default() }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The file's path below the root (with `/`), once there is one.
    pub fn rel(&self) -> Option<String> {
        self.state().rel.clone()
    }

    /// The file's path on this system, once there is one.
    pub fn path(&self) -> Option<PathBuf> {
        self.rel().map(|r| self.root.join(r))
    }

    /// Why the last write failed, if it did.
    pub fn error(&self) -> Option<String> {
        self.state().error.clone()
    }

    /// The file for a plan with no file yet: its title's slug; a name that is taken (by another session's plan, an
    /// earlier plan of this one, or a file the person wrote) gets the session's name, then a number. A file that is
    /// there is never taken: it is whoever's, and is read as it is by nobody but its own plan.
    fn choose(&self, plan: &Plan) -> String {
        let base = slug(&plan.title);
        let free = |rel: &str| !self.root.join(rel).exists();
        let first = format!("{DIR}/{base}.md");
        if free(&first) {
            return first;
        }
        let who: String = self.session.chars().filter(char::is_ascii_alphanumeric).take(8).collect();
        let second = format!("{DIR}/{base}-{}.md", if who.is_empty() { "2".to_string() } else { who });
        if free(&second) {
            return second;
        }
        (2..1000).map(|n| format!("{DIR}/{base}-{n}.md")).find(|r| free(r)).unwrap_or(second)
    }

    /// Writes the plan after a change, and says its file in `plan.file`. Nothing is written for an empty plan; a
    /// write that fails (a folder that cannot be written) is kept in [`PlanFile::error`] and the plan goes on.
    /// When the person edited the file and has not reloaded it, their version is kept beside it as `<name>.edited.md`.
    pub fn sync(&self, plan: &mut Plan) {
        if plan.is_empty() {
            // A plan cleared or rejected: its file stays for the person to keep, and the next plan gets a file of
            // its own.
            *self.state() = State::default();
            return;
        }
        let rel = {
            let mut st = self.state();
            // A plan with another file than the one kept (loaded from the store): that file's, not written yet by us.
            match plan.file.clone().filter(|f| is_plan_path(f)) {
                Some(f) if st.rel.as_deref() != Some(f.as_str()) => *st = State { rel: Some(f), ..State::default() },
                // A new plan after one was cleared or replaced (it has no file yet): a file of its own.
                None if st.rel.is_some() => *st = State::default(),
                _ => {}
            }
            st.rel.clone()
        };
        let rel = rel.unwrap_or_else(|| {
            let r = self.choose(plan);
            self.state().rel = Some(r.clone());
            r
        });
        let path = self.root.join(&rel);
        let body = hash(&render(plan, &self.session, ""));
        {
            let st = self.state();
            if st.body == Some(body) && path.exists() {
                plan.file = Some(rel);
                return;
            }
        }
        let text = render(plan, &self.session, &(self.clock)());
        match self.write(&path, &text) {
            Ok(()) => {
                let mut st = self.state();
                st.hash = Some(hash(&text));
                st.text = Some(text);
                st.body = Some(body);
                st.error = None;
                plan.file = Some(rel);
            }
            Err(e) => self.state().error = Some(format!("{rel}: {e}")),
        }
    }

    fn write(&self, path: &Path, text: &str) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // The person's edit, not yet applied (or a file of an earlier session this process has not read): kept
        // beside it, a copy for each, before it is written over.
        let last = self.state().hash;
        if let Ok(now) = std::fs::read_to_string(path)
            && last.is_none_or(|l| hash(&now) != l)
            && without_time(&now) != without_time(text)
        {
            let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("plan");
            let kept = (1..1000)
                .map(|n| {
                    path.with_file_name(if n == 1 {
                        format!("{name}.edited.md")
                    } else {
                        format!("{name}.edited-{n}.md")
                    })
                })
                .find(|p| !p.exists());
            if let Some(kept) = kept {
                let _ = std::fs::write(kept, now);
            }
        }
        let tmp = path.with_extension(format!("md.{}.tmp", std::process::id()));
        if let Err(e) = std::fs::write(&tmp, text) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        // Over an existing file: `rename` replaces it on every system we run on.
        std::fs::rename(&tmp, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }

    /// The file as it is on disk now, if it is there.
    fn read(&self) -> Result<String, String> {
        let Some(path) = self.path() else {
            return Err("The plan has no file yet: it is written when the plan changes.".into());
        };
        let rel = self.rel().unwrap_or_default();
        let meta = std::fs::metadata(&path)
            .map_err(|_| format!("{rel} is not there: it is written again when the plan changes."))?;
        if meta.len() > MOST_BYTES {
            return Err(format!("{rel} is larger than {MOST_BYTES} bytes: not read."));
        }
        std::fs::read_to_string(&path).map_err(|e| format!("{rel} cannot be read: {e}"))
    }

    /// Whether the file is not what we last wrote (the person edited it), or we have not written it in this process.
    /// A file that is not there is not changed.
    pub fn changed(&self) -> bool {
        let Some(path) = self.path() else { return false };
        match std::fs::read_to_string(&path) {
            Ok(now) => self.state().hash != Some(hash(&now)),
            Err(_) => false,
        }
    }

    /// Reads the file and applies the person's changes to the book's plan (see [`apply_edit`]). A file that cannot be
    /// read keeps the plan as it was and says the line. The words say what changed.
    pub fn reload(&self, book: &PlanBook) -> Result<String, String> {
        let text = self.read()?;
        let rel = self.rel().unwrap_or_default();
        let edited =
            parse(&text).map_err(|e| format!("{rel}, {e}: the plan is as it was; mend the line and reload."))?;
        let baseline = self.state().text.as_deref().and_then(|t| parse(t).ok());
        let plan = book.get();
        let (made, changes) = apply_edit(&plan, &edited, baseline.as_ref())
            .map_err(|e| format!("{rel}, {e}: the plan is as it was; mend it and reload."))?;
        if made == plan {
            let mut st = self.state();
            st.hash = Some(hash(&text));
            st.text = Some(text);
            return Ok(changes.words());
        }
        // What the person wrote is what the file holds now: `set` writes it again, in order, over their version.
        {
            let mut st = self.state();
            st.hash = Some(hash(&text));
            st.text = Some(text);
        }
        book.set(made);
        Ok(changes.words())
    }

    /// As [`PlanFile::reload`], only when the file changed since we wrote it: None when it did not.
    pub fn reload_if_changed(&self, book: &PlanBook) -> Result<Option<String>, String> {
        if !self.changed() {
            return Ok(None);
        }
        self.reload(book).map(Some)
    }

    /// Makes sure the plan has its file now (a plan loaded from the store has none written in this process), and
    /// gives its path.
    pub fn ensure(&self, book: &PlanBook) -> Result<PathBuf, String> {
        let mut plan = book.get();
        if plan.is_empty() {
            return Err("There is no plan.".into());
        }
        // The plan's own file, when it has one (a plan of an earlier session): what is in it is the person's, and is
        // read before anything is written over it.
        if self.rel().is_none()
            && let Some(f) = plan.file.clone().filter(|f| is_plan_path(f))
        {
            self.state().rel = Some(f);
        }
        if self.path().is_some_and(|p| p.exists()) {
            if self.state().hash.is_none() {
                // A file that does not read stays as it is: the person mends it, and a write keeps a copy.
                let _ = self.reload(book);
            }
        } else {
            self.sync(&mut plan);
            if let Some(e) = self.error() {
                return Err(format!("The plan's file cannot be written: {e}"));
            }
            if plan.file != book.get().file {
                book.load(plan);
            }
        }
        self.path().ok_or_else(|| "The plan has no file.".to_string())
    }
}

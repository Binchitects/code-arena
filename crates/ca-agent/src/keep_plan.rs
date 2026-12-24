//! Keeping the plan with the work, as qwen-code keeps its todo list: while the plan or the checklist has items open,
//! a short reminder of them goes after the tool results of every [`EVERY`]th step (and at the start of a turn the
//! session begins by itself), naming only the first open item of each after the turn's first, so that a long turn's
//! reminders do not fill the window; and a turn that ends with steps left open, the plan not brought up to date after its
//! last work, is sent back once to bring it up to date. Only appended, never written into what was sent before: the
//! requests' start stays the same from one to the next.

use std::path::{Path, PathBuf};

use ca_tools::plan::{Checklist, DOING, DONE, PROPOSED, Plan, Step, TODO};

/// Steps with tool results between reminders (qwen-code's `ACTIVE_TODO_REMINDER_REFRESH_TURNS`).
pub const EVERY: usize = 3;
/// The open items a reminder names of the plan, and of the checklist; the rest are counted.
const MOST_ITEMS: usize = 6;
/// The same in a reminder of what the turn was reminded of already: the item that stands next.
const MOST_ITEMS_AGAIN: usize = 1;
/// The characters of an item's title a reminder keeps.
const ITEM_CHARS: usize = 80;
/// How a reminder begins (and how a test knows one).
pub const REMINDER: &str = "(Code Arena: your plan";
/// How a checklist's reminder begins when there is no plan.
pub const LIST_REMINDER: &str = "(Code Arena: your checklist";
/// How a backlog's reminder begins: sent on the same cadence, where tasks are open and the plan is empty.
pub const BACKLOG_REMINDER: &str = "(Code Arena: your backlog";
/// What a reminder asks, after the items.
const KEEP: &str =
    "Keep it current; one step doing; mark steps done as you finish them; a successful tool call is not the task done.";

/// The calls that change the plan; one refused, or one that only reads it, changes nothing, though the plan tool's
/// result shows the plan either way.
const PLANS: [&str; 2] = ["plan", "run_steps"];
/// The checklist's tick: its result shows the checklist.
const TICK: &str = "checklist_check";
/// The calls that keep the books (the plan's, the checklist's, a goal's check): not work the plan should hear of.
const BOOKKEEPING: [&str; 5] = ["plan", "run_steps", "checklist_check", "goal_check", "backlog"];

/// One call of a step, as the keeping of the plan reads it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ran {
    /// The tool's name.
    pub name: String,
    /// The tool ran (not refused, blocked or unknown before it could).
    pub ran: bool,
    /// Its result is an error.
    pub error: bool,
    /// It wrote files.
    pub wrote: bool,
    /// A step's check ran in it, and was recorded on the plan.
    pub checked: bool,
    /// The plan was changed while it ran (a call that only read it, or gave it back as it was, did not).
    pub changed: bool,
    /// The id of the call (set by the turn, which pairs it with its result), and the files it wrote.
    pub call: String,
    pub paths: Vec<std::path::PathBuf>,
    /// The command it ran (`run_shell`), the program (`run_code`), or the job it asked about (`command_output`).
    pub command: Option<String>,
    /// What such a call gave, whole; empty for any other.
    pub output: String,
    /// The command was left running: what it gave is not how it ended.
    pub background: bool,
}

impl Ran {
    /// A call that ran, by its result; `checked`: a step's check was recorded while it ran; `changed`: the plan was
    /// changed while it ran.
    pub fn of(name: &str, o: &ca_tools::Output, checked: bool, changed: bool) -> Ran {
        Ran {
            name: name.into(),
            ran: true,
            error: o.is_error,
            wrote: !o.wrote.is_empty(),
            checked,
            changed,
            call: String::new(),
            paths: o.wrote.clone(),
            command: None,
            output: String::new(),
            background: false,
        }
    }

    /// With what it ran and what that gave, where it is a call that runs something (see [`crate::verify`]).
    pub fn ran_with(mut self, args: &serde_json::Value, o: &ca_tools::Output) -> Ran {
        let what = match self.name.as_str() {
            "run_shell" => args["command"].as_str().map(str::to_string),
            crate::code_mode::RUN_CODE => args["code"].as_str().map(str::to_string),
            "command_output" => args["job"].as_u64().map(|j| j.to_string()),
            _ => None,
        };
        if what.is_some() {
            self.command = what;
            self.output = o.whole.clone().unwrap_or_else(|| o.text.clone());
            self.background = args["background"] == true || args["no_time_limit"] == true;
        }
        self
    }

    /// A reading call that ran: never work, whatever files it made (a screenshot, a trace).
    pub fn read(name: &str, o: &ca_tools::Output, changed: bool) -> Ran {
        Ran { wrote: false, paths: vec![], ..Ran::of(name, o, false, changed) }
    }

    /// Work the plan should hear of: files written, or a step's check run. Reading, a command that is no step's
    /// check, and the books' own calls are not.
    fn work(&self) -> bool {
        !BOOKKEEPING.contains(&self.name.as_str()) && (self.wrote || self.checked)
    }

    /// It changed the plan: a call of the plan's that went well and left it other than it was.
    fn planned(&self) -> bool {
        self.ran && !self.error && self.changed && PLANS.contains(&self.name.as_str())
    }

    /// Its result shows the plan whole: a change made, or any call of the plan tool's that ran (one that read it,
    /// gave it back as it was, or was refused says the plan as it is).
    fn shows_plan(&self) -> bool {
        self.planned() || (self.ran && self.name == "plan")
    }

    fn shows_list(&self) -> bool {
        self.ran && !self.error && self.name == TICK
    }
}

fn short(s: &str) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= ITEM_CHARS {
        one
    } else {
        format!("{}…", one.chars().take(ITEM_CHARS - 1).collect::<String>())
    }
}

fn listed(items: Vec<String>, most: usize) -> String {
    let more = items.len().saturating_sub(most);
    let mut said: Vec<String> = items.into_iter().take(most).collect();
    if more > 0 {
        said.push(format!("+{more} more"));
    }
    said.join("; ")
}

/// The steps not done: the one doing first, then the others in order.
fn open_steps(plan: &Plan) -> Vec<String> {
    let mut open: Vec<_> = plan.steps.iter().filter(|s| s.status != DONE).collect();
    open.sort_by_key(|s| (s.status != DOING, s.number));
    open.iter().map(|s| format!("{} [{}] {}", s.number, s.status, short(&s.title))).collect()
}

/// The reminder of what is open, or none when nothing is (no plan, every step done, no checklist on or every item
/// ticked). A plan waiting for the person's review is theirs to answer: not reminded of.
pub fn reminder(plan: Option<&Plan>, list: Option<&Checklist>) -> Option<String> {
    said(plan, list, (MOST_ITEMS, MOST_ITEMS))
}

/// A reminder naming at most `most` open items of the plan, and of the checklist.
fn said(plan: Option<&Plan>, list: Option<&Checklist>, most: (usize, usize)) -> Option<String> {
    let plan = plan.filter(|p| plan_open(p));
    let list_open = list.filter(|c| list_open(c));
    let mut parts = Vec::new();
    if let Some(plan) = plan {
        parts.push(format!(
            "your plan \"{}\", {} of {} done; open: {}.",
            short(&plan.title),
            plan.done(),
            plan.steps.len(),
            listed(open_steps(plan), most.0)
        ));
    }
    if let Some(c) = list_open {
        let items = c.items.iter().filter(|i| !i.done).map(|i| format!("{} {}", i.number, short(&i.text))).collect();
        parts.push(format!(
            "{}checklist \"{}\", {} of {} ticked; open: {}.",
            if plan.is_some() { "Your " } else { "your " },
            short(&c.name),
            c.done(),
            c.items.len(),
            listed(items, most.1)
        ));
    }
    if parts.is_empty() {
        return None;
    }
    Some(format!("(Code Arena: {} {KEEP})", parts.join(" ")))
}

/// The reminder of a backlog's open tasks, in progress first, at most `most` of them named and the rest counted.
pub fn backlog_reminder(s: &ca_tools::backlog::Summary, most: usize) -> String {
    let items = s.open.iter().map(|(id, status, subject)| format!("#{id} [{status}] {}", short(subject))).collect();
    format!(
        "{BACKLOG_REMINDER}, {} of {} done; open: {}. Keep it current: one task in progress for each owner; mark tasks completed as you finish them.)",
        s.done,
        s.total,
        listed(items, most)
    )
}

/// What a run that must not end half done has left: the plan's steps doing or to do (not a plan waiting for the
/// person's review, not a step marked blocked) and the checklist's items not ticked, said in a line.
pub fn left_to_do(plan: &Plan, list: Option<&Checklist>) -> Option<String> {
    let mut parts = Vec::new();
    if !plan.is_empty() && plan.review.as_deref() != Some(PROPOSED) {
        let mut open: Vec<_> = plan.steps.iter().filter(|s| s.status == DOING || s.status == TODO).collect();
        open.sort_by_key(|s| (s.status != DOING, s.number));
        if !open.is_empty() {
            let items = open.iter().map(|s| format!("{} [{}] {}", s.number, s.status, short(&s.title))).collect();
            parts.push(format!(
                "of your plan \"{}\", {} of {} steps are done; open: {}.",
                short(&plan.title),
                plan.done(),
                plan.steps.len(),
                listed(items, MOST_ITEMS)
            ));
        }
    }
    if let Some(c) = list.filter(|c| list_open(c)) {
        let items = c.items.iter().filter(|i| !i.done).map(|i| format!("{} {}", i.number, short(&i.text))).collect();
        parts.push(format!(
            "of your checklist \"{}\", {} of {} are ticked; open: {}.",
            short(&c.name),
            c.done(),
            c.items.len(),
            listed(items, MOST_ITEMS)
        ));
    }
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// The plan's steps marked blocked, with why (their notes), said in a line, where the plan is not waiting for the
/// person's review. `None` when none is.
pub fn blocked_steps(plan: &Plan) -> Option<String> {
    if plan.is_empty() || plan.review.as_deref() == Some(PROPOSED) {
        return None;
    }
    let items: Vec<String> = plan
        .steps
        .iter()
        .filter(|s| s.status == ca_tools::plan::BLOCKED)
        .map(|s| match s.notes.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            Some(n) => format!("{} {} ({})", s.number, short(&s.title), short(n)),
            None => format!("{} {}", s.number, short(&s.title)),
        })
        .collect();
    (!items.is_empty()).then(|| format!("plan steps marked blocked: {}", listed(items, MOST_ITEMS)))
}

/// The plan has steps not done, and is not waiting for the person's review.
fn plan_open(plan: &Plan) -> bool {
    !plan.is_empty() && plan.review.as_deref() != Some(PROPOSED) && plan.steps.iter().any(|s| s.status != DONE)
}

fn list_open(list: &Checklist) -> bool {
    list.items.iter().any(|i| !i.done)
}

/// What a turn ending with steps open is told, once: the plan to match the work.
pub fn send_back(plan: &Plan) -> String {
    let count = |st: &str| plan.steps.iter().filter(|s| s.status == st).count();
    let doing: Vec<String> = plan.steps.iter().filter(|s| s.status == DOING).map(|s| s.number.to_string()).collect();
    let mut open = Vec::new();
    if !doing.is_empty() {
        open.push(format!("step {} doing", doing.join(", ")));
    }
    if count(TODO) > 0 {
        open.push(format!("{} to do", count(TODO)));
    }
    format!(
        "(Code Arena: before you end, make the plan match the work: {} of {} steps done, {}. Mark what you finished done (a step whose check is a command needs it passed), mark a step that cannot go on blocked with why in its notes, and say in your answer what is left and why. Then end as before.)",
        plan.done(),
        plan.steps.len(),
        open.join(", ")
    )
}

/// A turn's keeping of the plan: steps since the plan, and since the checklist, was last shown, and whether work
/// was done since the plan was last brought up to date.
#[derive(Debug, Default)]
pub struct Keeper {
    /// The session's own agent, with the plan tool: a sub-agent's or a loop's run is not reminded of the session's plan.
    pub on: bool,
    /// The plan was changed in this session before the turn (not only taken from the store).
    worked_on: bool,
    /// Steps with tool results since the plan was last shown (by a call, or a reminder).
    since_plan: usize,
    /// The same for the checklist.
    since_list: usize,
    /// The plan was brought up to date in this turn.
    touched: bool,
    /// Work since the plan was last brought up to date in this turn (or since the turn began).
    worked: bool,
    /// A step's check ran in this turn.
    checked: bool,
    /// Sent back once already.
    sent_back: bool,
    /// A reminder of this turn named the plan's open steps, and the checklist's open items: later ones name only
    /// the next.
    told_plan: bool,
    told_list: bool,
    /// The session's own agent, with the backlog tool: it is reminded of the backlog's open tasks.
    backlog_on: bool,
    /// Steps with tool results since the backlog was last shown (by a call, or a reminder).
    since_backlog: usize,
    told_backlog: bool,
}

impl Keeper {
    /// `worked_on`: the plan was changed in this session before this turn.
    pub fn new(on: bool, worked_on: bool) -> Self {
        Keeper { on, worked_on, ..Keeper::default() }
    }

    /// Whether the backlog is kept too: the session's own agent, with the backlog tool.
    pub fn with_backlog(mut self, on: bool) -> Self {
        self.backlog_on = on;
        self
    }

    /// The turn changed the plan or did work: the plan's open steps are the turn's to carry on.
    pub fn engaged(&self) -> bool {
        self.on && (self.touched || self.worked)
    }

    /// The plan is this turn's own: it changed it, the session worked on it before, or a step's check ran. A chat
    /// turn that only fixed something else does not carry an old plan on.
    pub fn owns_plan(&self) -> bool {
        self.on && (self.touched || self.worked_on || self.checked)
    }

    /// A step's calls ran, in their order.
    pub fn step(&mut self, ran: &[Ran]) {
        if self.backlog_on {
            self.since_backlog =
                if ran.iter().any(|r| r.ran && r.name == "backlog") { 0 } else { self.since_backlog.saturating_add(1) };
        }
        if !self.on {
            return;
        }
        self.since_plan = if ran.iter().any(Ran::shows_plan) { 0 } else { self.since_plan.saturating_add(1) };
        self.since_list = if ran.iter().any(Ran::shows_list) { 0 } else { self.since_list.saturating_add(1) };
        self.checked |= ran.iter().any(|r| r.checked);
        // The plan's own changes bring it up to date; what comes after the last of them is work it does not know of.
        let work = |rs: &[Ran]| rs.iter().any(Ran::work);
        match ran.iter().rposition(Ran::planned) {
            Some(last) => {
                self.touched = true;
                self.worked = work(&ran[last + 1..]);
            }
            None => self.worked |= work(ran),
        }
    }

    /// The reminder due after a step's results: when the plan or the checklist has items open and was not shown
    /// for [`EVERY`] steps. It names what is open of each that was not shown in this very step.
    pub fn due(&mut self, plan: &Plan, list: Option<&Checklist>) -> Option<String> {
        if !self.on {
            return None;
        }
        let plan_due = plan_open(plan) && self.since_plan >= EVERY;
        let list_due = list.is_some_and(list_open) && self.since_list >= EVERY;
        if !plan_due && !list_due {
            return None;
        }
        let plan = (self.since_plan > 0).then_some(plan);
        let list = list.filter(|_| self.since_list > 0);
        let most = |told: bool| if told { MOST_ITEMS_AGAIN } else { MOST_ITEMS };
        let r = said(plan, list, (most(self.told_plan), most(self.told_list)))?;
        if plan.is_some() {
            self.since_plan = 0;
            self.told_plan = true;
        }
        if list.is_some() {
            self.since_list = 0;
            self.told_list = true;
        }
        Some(r)
    }

    /// The reminder of the backlog due after a step's results: the plan has no step open (empty, finished or waiting
    /// for review: its own reminder is the one when it has), the backlog has tasks open and was not shown for [`EVERY`] steps. `open` reads the backlog, and is
    /// asked only when a reminder is due. The first names up to [`MOST_ITEMS`] tasks, the later ones the next.
    pub fn due_backlog(
        &mut self,
        plan: &Plan,
        open: impl FnOnce() -> Option<ca_tools::backlog::Summary>,
    ) -> Option<String> {
        if !self.backlog_on || plan_open(plan) || self.since_backlog < EVERY {
            return None;
        }
        let said = backlog_reminder(&open()?, if self.told_backlog { MOST_ITEMS_AGAIN } else { MOST_ITEMS });
        self.since_backlog = 0;
        self.told_backlog = true;
        Some(said)
    }

    /// The turn would end: the note that sends it back to bring the plan up to date, once, when the plan has steps
    /// doing or to do and the turn did work it does not know of. A turn that changed the plan is sent back for work
    /// after its last change; one that did not, for work on the plan's own steps: when the plan was worked on in
    /// this session, a step's check ran, or the files written are a step's not done. `wrote`: the turn's files.
    pub fn end(&mut self, plan: &Plan, wrote: &[PathBuf]) -> Option<String> {
        if !self.on || self.sent_back || !self.worked {
            return None;
        }
        if plan.is_empty() || plan.review.as_deref() == Some(PROPOSED) {
            return None;
        }
        let open: Vec<&Step> = plan.steps.iter().filter(|s| s.status == DOING || s.status == TODO).collect();
        if open.is_empty() {
            return None;
        }
        if !self.touched && !self.worked_on && !self.checked && !wrote.iter().any(|w| open.iter().any(|s| names(s, w)))
        {
            return None;
        }
        self.sent_back = true;
        Some(send_back(plan))
    }
}

/// The step names the file written (its files are said from the workspace's root, or whole).
fn names(step: &Step, wrote: &Path) -> bool {
    step.files.iter().map(|f| f.trim().trim_start_matches("./")).filter(|f| !f.is_empty()).any(|f| wrote.ends_with(f))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ca_tools::plan::ChecklistItem;

    fn plan(states: &[&str]) -> Plan {
        Plan {
            title: "Fix it".into(),
            steps: states
                .iter()
                .enumerate()
                .map(|(i, st)| Step {
                    number: i as u32 + 1,
                    title: format!("step {}", i + 1),
                    status: st.to_string(),
                    check: None,
                    files: vec![],
                    symbols: vec![],
                    depends_on: vec![],
                    notes: None,
                    check_result: None,
                    check_output: None,
                    checked_at: None,
                    impact: None,
                    reproduce: None,
                    proof: None,
                    shown: None,
                })
                .collect(),
            ..Plan::default()
        }
    }

    /// A call that ran and went well.
    fn ok(name: &str) -> Ran {
        Ran { name: name.into(), ran: true, ..Ran::default() }
    }

    fn wrote(name: &str) -> Ran {
        Ran { wrote: true, ..ok(name) }
    }

    /// A call that went well and changed the plan.
    fn changed(name: &str) -> Ran {
        Ran { changed: true, ..ok(name) }
    }

    #[test]
    fn a_reminder_names_the_open_items_doing_first_and_counts_the_rest() {
        let mut p = plan(&["done", "todo", "doing", "todo", "todo", "todo", "todo", "todo", "blocked"]);
        p.steps[1].title = "a title\nover two lines".into();
        let r = reminder(Some(&p), None).expect("open");
        assert!(r.starts_with(REMINDER), "{r}");
        assert!(
            r.contains("\"Fix it\", 1 of 9 done; open: 3 [doing] step 3; 2 [todo] a title over two lines; 4 [todo]"),
            "{r}"
        );
        assert!(r.contains("+2 more."), "{r}");
        assert!(r.ends_with("a successful tool call is not the task done.)"), "{r}");
        assert!(!r.contains("9 [blocked]"), "{r}");
    }

    #[test]
    fn a_reminder_is_bounded_whatever_the_plan_holds() {
        let mut p = plan(&["todo"; 200]);
        for s in &mut p.steps {
            s.title = "x".repeat(5000);
        }
        p.title = "t".repeat(5000);
        let list = Checklist {
            name: "n".repeat(5000),
            items: (1..=50).map(|n| ChecklistItem { number: n, text: "y".repeat(5000), done: false }).collect(),
        };
        let r = reminder(Some(&p), Some(&list)).expect("open");
        assert!(r.chars().count() < 2_000, "{}", r.chars().count());
        assert!(r.contains("+194 more") && r.contains("+44 more"), "{r}");
    }

    #[test]
    fn nothing_open_or_a_plan_for_review_is_not_reminded_of() {
        assert_eq!(reminder(Some(&Plan::default()), None), None);
        assert_eq!(reminder(Some(&plan(&["done", "done"])), None), None);
        let mut p = plan(&["todo"]);
        p.review = Some(PROPOSED.into());
        assert_eq!(reminder(Some(&p), None), None);
        let ticked =
            Checklist { name: "Review".into(), items: vec![ChecklistItem { number: 1, text: "a".into(), done: true }] };
        assert_eq!(reminder(None, Some(&ticked)), None);
        let open = Checklist {
            name: "Review".into(),
            items: vec![
                ChecklistItem { number: 1, text: "Tests pass".into(), done: true },
                ChecklistItem { number: 2, text: "Docs".into(), done: false },
            ],
        };
        let r = reminder(Some(&Plan::default()), Some(&open)).expect("the checklist");
        assert!(r.starts_with(LIST_REMINDER), "{r}");
        assert!(r.contains("\"Review\", 1 of 2 ticked; open: 2 Docs."), "{r}");
    }

    #[test]
    fn a_reminder_is_due_every_third_step_since_the_plan_was_shown() {
        let open = plan(&["doing", "todo"]);
        let mut k = Keeper::new(true, false);
        let step = |k: &mut Keeper, ran: &[Ran]| {
            k.step(ran);
            k.due(&open, None).is_some()
        };
        assert!(!step(&mut k, &[ok("read_file")]));
        assert!(!step(&mut k, &[ok("grep")]));
        assert!(step(&mut k, &[ok("run_shell")]));
        assert!(!step(&mut k, &[ok("read_file")]), "the reminder showed it");
        assert!(!step(&mut k, &[ok("plan")]), "a plan call shows it");
        assert!(!step(&mut k, &[ok("read_file")]));
        // A refused plan call says the plan as it was: shown. A refused run_steps does not show it.
        assert!(!step(&mut k, &[Ran { error: true, ..ok("plan") }]));
        assert!(!step(&mut k, &[ok("read_file")]));
        assert!(!step(&mut k, &[Ran { error: true, ..ok("run_steps") }]));
        assert!(step(&mut k, &[ok("read_file")]));
        // A checklist's tick shows the checklist, not the plan.
        assert!(!step(&mut k, &[ok("checklist_check")]));
        assert!(!step(&mut k, &[ok("checklist_check")]));
        assert!(step(&mut k, &[ok("checklist_check")]), "ticking is not the plan shown");
        let mut off = Keeper::new(false, true);
        for _ in 0..5 {
            assert!(!step(&mut off, &[ok("read_file")]));
        }
    }

    #[test]
    fn the_checklist_and_the_plan_are_reminded_of_apart() {
        let list = Checklist {
            name: "Review".into(),
            items: vec![ChecklistItem { number: 1, text: "Docs".into(), done: false }],
        };
        // No plan: a tick shows the checklist, so it is not said again after it.
        let mut k = Keeper::new(true, false);
        for _ in 0..6 {
            k.step(&[ok("read_file"), ok("checklist_check")]);
            assert_eq!(k.due(&Plan::default(), Some(&list)), None, "the tick showed it");
        }
        k.step(&[ok("read_file")]);
        k.step(&[ok("read_file")]);
        k.step(&[ok("read_file")]);
        let r = k.due(&Plan::default(), Some(&list)).expect("due");
        assert!(r.starts_with(LIST_REMINDER), "{r}");
        // A plan open and a tick in this step: the plan is said, not the checklist just shown.
        let open = plan(&["doing"]);
        let mut k = Keeper::new(true, false);
        k.step(&[ok("read_file")]);
        k.step(&[ok("read_file")]);
        k.step(&[ok("checklist_check")]);
        let r = k.due(&open, Some(&list)).expect("due");
        assert!(r.starts_with(REMINDER) && !r.contains("checklist"), "{r}");
    }

    #[test]
    fn a_long_turns_reminders_after_its_first_name_only_what_stands_next() {
        let mut open = plan(&["todo"; 12]);
        open.steps[0].status = DOING.into();
        for s in &mut open.steps {
            s.title = format!("{} {}", s.title, "a longer title of a step ".repeat(3));
        }
        let list = Checklist {
            name: "Review".into(),
            items: (1..=8)
                .map(|n| ChecklistItem { number: n, text: format!("item {n} {}", "x".repeat(60)), done: false })
                .collect(),
        };
        let mut k = Keeper::new(true, false);
        let mut said = Vec::new();
        for _ in 0..45 {
            k.step(&[wrote("edit_file")]);
            said.extend(k.due(&open, Some(&list)));
        }
        assert_eq!(said.len(), 15, "every third step");
        let first = &said[0];
        assert!(first.contains("+6 more") && first.contains("+2 more"), "the first names six of each: {first}");
        for r in &said[1..] {
            assert!(r.starts_with(REMINDER), "{r}");
            assert!(r.contains("1 [doing] step 1") && r.contains("+11 more"), "{r}");
            assert!(r.contains("1 item 1") && r.contains("+7 more") && r.ends_with("not the task done.)"), "{r}");
            assert!(r.len() < 500, "{} bytes: {r}", r.len());
        }
        let total: usize = said.iter().map(String::len).sum();
        assert!(total < first.len() + 14 * 500, "{total} bytes in all");
        // The checklist first said in a later reminder is named whole there.
        let mut k = Keeper::new(true, false);
        for _ in 0..3 {
            k.step(&[ok("read_file")]);
        }
        assert!(k.due(&open, None).expect("due").contains("+6 more"));
        for _ in 0..3 {
            k.step(&[ok("read_file")]);
        }
        let r = k.due(&open, Some(&list)).expect("due");
        assert!(r.contains("+11 more") && r.contains("+2 more"), "{r}");
    }

    #[test]
    fn a_turn_is_sent_back_once_when_it_worked_after_the_plan_last_changed() {
        let open = plan(&["done", "doing", "todo"]);
        let none: &[PathBuf] = &[];
        let file = [PathBuf::from("/w/src/a.rs")];
        let mut k = Keeper::new(true, false);
        k.step(&[changed("plan")]);
        k.step(&[wrote("edit_file")]);
        let n = k.end(&open, &file).expect("sent back");
        assert!(n.contains("1 of 3 steps done, step 2 doing, 1 to do"), "{n}");
        assert_eq!(k.end(&open, &file), None, "never twice");

        // The plan brought up to date last: the turn ends.
        let mut k = Keeper::new(true, false);
        k.step(&[wrote("edit_file"), changed("plan")]);
        assert_eq!(k.end(&open, &file), None);
        // After the plan's change: reading, a goal's check, a tick or a command that is no step's check is not work.
        let mut k = Keeper::new(true, false);
        k.step(&[wrote("edit_file"), changed("plan"), ok("checklist_check")]);
        k.step(&[ok("read_file"), ok("grep")]);
        k.step(&[ok("goal_check")]);
        k.step(&[ok("run_shell")]);
        assert_eq!(k.end(&open, &file), None, "brought up to date, then only read, checked and ran");
        // A step's check run after it is: the plan can say how it went.
        k.step(&[Ran { checked: true, ..ok("run_shell") }]);
        assert!(k.end(&open, &file).is_some(), "a step's check after the plan's change");
        // A refused change does not bring the plan up to date.
        let mut k = Keeper::new(true, false);
        k.step(&[changed("plan"), wrote("edit_file")]);
        k.step(&[Ran { error: true, ..changed("plan") }]);
        assert!(k.end(&open, &file).is_some());
        // Nor does reading it, or a call that gave it back as it was: in the same step as the work, or after it.
        let mut k = Keeper::new(true, false);
        k.step(&[changed("plan")]);
        k.step(&[wrote("edit_file"), ok("plan")]);
        assert!(k.end(&open, &file).is_some(), "the plan read after the work");
        let mut k = Keeper::new(true, false);
        k.step(&[changed("plan")]);
        k.step(&[wrote("edit_file")]);
        k.step(&[ok("plan")]);
        assert!(k.end(&open, &file).is_some(), "the plan read in a step of its own");
        let mut k = Keeper::new(true, false);
        k.step(&[changed("plan")]);
        k.step(&[wrote("edit_file")]);
        k.step(&[ok("run_steps")]);
        assert!(k.end(&open, &file).is_some(), "steps run that changed nothing");
        // A reading call's files (a screenshot) are no work.
        let mut k = Keeper::new(true, false);
        k.step(&[changed("plan")]);
        let shot = ca_tools::Output { wrote: vec![PathBuf::from("/w/shot.png")], ..ca_tools::Output::ok("Saved.") };
        k.step(&[Ran::read("browser_screenshot", &shot, false)]);
        assert_eq!(k.end(&open, &file), None, "looking is not working");
        // A turn that only read, the plan untouched: not its business.
        let mut k = Keeper::new(true, true);
        k.step(&[ok("read_file"), ok("run_shell")]);
        assert_eq!(k.end(&open, none), None);
        // Every step done or blocked; a plan for review; no plan.
        let mut k = Keeper::new(true, false);
        k.step(&[changed("plan"), wrote("edit_file")]);
        assert_eq!(k.end(&plan(&["done", "blocked"]), &file), None);
        let mut proposed = open.clone();
        proposed.review = Some(PROPOSED.into());
        assert_eq!(k.end(&proposed, &file), None);
        assert_eq!(k.end(&Plan::default(), &file), None);
    }

    #[test]
    fn files_written_without_the_plan_send_back_only_when_the_work_is_the_plans() {
        let mut open = plan(&["done", "doing", "todo"]);
        open.steps[2].files = vec!["./src/parser.rs".into()];
        let other = [PathBuf::from("/w/README.md")];
        let its = [PathBuf::from("/w/src/parser.rs")];
        // A plan taken from the store, days old: an edit of another file is not its business.
        let mut k = Keeper::new(true, false);
        k.step(&[wrote("edit_file")]);
        assert_eq!(k.end(&open, &other), None);
        // One of its open steps' files: it is.
        let mut k = Keeper::new(true, false);
        k.step(&[wrote("edit_file")]);
        assert!(k.end(&open, &its).is_some());
        // A step's check run: it is.
        let mut k = Keeper::new(true, false);
        k.step(&[Ran { checked: true, ..ok("run_shell") }]);
        assert!(k.end(&open, &[]).is_some());
        // The plan worked on in this session (an earlier turn changed it, or it was carried on): it is.
        let mut k = Keeper::new(true, true);
        k.step(&[wrote("edit_file")]);
        assert!(k.end(&open, &other).is_some());
        // A step done does not claim its files.
        open.steps[2].status = DONE.into();
        let mut k = Keeper::new(true, false);
        k.step(&[wrote("edit_file")]);
        assert_eq!(k.end(&open, &its), None);
    }
}

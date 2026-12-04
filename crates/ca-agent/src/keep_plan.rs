//! Keeping the plan with the work, as qwen-code keeps its todo list: while the plan or the checklist has items open,
//! a short reminder of them goes after the tool results of every [`EVERY`]th step (and at the start of a turn the
//! session begins by itself), and a turn that ends with steps left open, the plan not brought up to date after its
//! last work, is sent back once to bring it up to date. Only appended, never written into what was sent before: the
//! requests' start stays the same from one to the next.

use ca_llm::ToolCall;
use ca_tools::plan::{Checklist, DOING, DONE, PROPOSED, Plan, TODO};

/// Steps with tool results between reminders (qwen-code's `ACTIVE_TODO_REMINDER_REFRESH_TURNS`).
pub const EVERY: usize = 3;
/// The open items a reminder names of the plan, and of the checklist; the rest are counted.
const MOST_ITEMS: usize = 6;
/// The characters of an item's title a reminder keeps.
const ITEM_CHARS: usize = 80;
/// How a reminder begins (and how a test knows one).
pub const REMINDER: &str = "(Code Arena: your plan";
/// How a checklist's reminder begins when there is no plan.
pub const LIST_REMINDER: &str = "(Code Arena: your checklist";
/// What a reminder asks, after the items.
const KEEP: &str =
    "Keep it current; one step doing; mark steps done as you finish them; a successful tool call is not the task done.";

/// The calls that show the plan or the checklist whole: a reminder after them would say it again.
const SHOWS: [&str; 3] = ["plan", "run_steps", "checklist_check"];
/// The calls that change the plan.
const PLANS: [&str; 2] = ["plan", "run_steps"];

fn short(s: &str) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= ITEM_CHARS {
        one
    } else {
        format!("{}…", one.chars().take(ITEM_CHARS - 1).collect::<String>())
    }
}

fn listed(items: Vec<String>) -> String {
    let more = items.len().saturating_sub(MOST_ITEMS);
    let mut said: Vec<String> = items.into_iter().take(MOST_ITEMS).collect();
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
pub fn reminder(plan: &Plan, list: Option<&Checklist>) -> Option<String> {
    let plan_open =
        !plan.is_empty() && plan.review.as_deref() != Some(PROPOSED) && plan.steps.iter().any(|s| s.status != DONE);
    let list_open = list.filter(|c| c.items.iter().any(|i| !i.done));
    let mut parts = Vec::new();
    if plan_open {
        parts.push(format!(
            "your plan \"{}\", {} of {} done; open: {}.",
            short(&plan.title),
            plan.done(),
            plan.steps.len(),
            listed(open_steps(plan))
        ));
    }
    if let Some(c) = list_open {
        let items = c.items.iter().filter(|i| !i.done).map(|i| format!("{} {}", i.number, short(&i.text))).collect();
        parts.push(format!(
            "{}checklist \"{}\", {} of {} ticked; open: {}.",
            if plan_open { "Your " } else { "your " },
            short(&c.name),
            c.done(),
            c.items.len(),
            listed(items)
        ));
    }
    if parts.is_empty() {
        return None;
    }
    Some(format!("(Code Arena: {} {KEEP})", parts.join(" ")))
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

/// A turn's keeping of the plan: steps since the plan or the checklist was last shown, and whether work was done
/// since the plan was last brought up to date.
#[derive(Debug, Default)]
pub struct Keeper {
    /// The session's own agent, with the plan tool: a sub-agent's or a loop's run is not reminded of the session's plan.
    pub on: bool,
    /// Steps with tool results since the plan was last shown (by a call, or a reminder).
    since: usize,
    /// The plan was brought up to date in this turn.
    touched: bool,
    /// Calls that were not the plan's since it was last brought up to date in this turn (or since the turn began).
    worked: bool,
    /// Sent back once already.
    sent_back: bool,
}

impl Keeper {
    pub fn new(on: bool) -> Self {
        Keeper { on, ..Keeper::default() }
    }

    /// A step's calls ran: whether a reminder is due after their results.
    pub fn step(&mut self, calls: &[ToolCall]) -> bool {
        if !self.on {
            return false;
        }
        if calls.iter().any(|c| SHOWS.contains(&c.name.as_str())) {
            self.since = 0;
        } else {
            self.since += 1;
        }
        // The plan's own calls bring it up to date; what comes after the last of them is work it does not know of yet.
        // A checklist's tick is bookkeeping, as the plan's calls are: not work.
        let work = |cs: &[ToolCall]| cs.iter().any(|c| !SHOWS.contains(&c.name.as_str()));
        match calls.iter().rposition(|c| PLANS.contains(&c.name.as_str())) {
            Some(last) => {
                self.touched = true;
                self.worked = work(&calls[last + 1..]);
            }
            None => self.worked |= work(calls),
        }
        self.since >= EVERY
    }

    /// A reminder went: the count starts again.
    pub fn reminded(&mut self) {
        self.since = 0;
    }

    /// The turn would end: the note that sends it back to bring the plan up to date, once, when the plan has steps
    /// doing or to do and the turn worked on after it last changed the plan (or wrote files without changing it).
    pub fn end(&mut self, plan: &Plan, wrote: bool) -> Option<String> {
        if !self.on || self.sent_back || !self.worked || !(self.touched || wrote) {
            return None;
        }
        if plan.is_empty() || plan.review.as_deref() == Some(PROPOSED) {
            return None;
        }
        if !plan.steps.iter().any(|s| s.status == DOING || s.status == TODO) {
            return None;
        }
        self.sent_back = true;
        Some(send_back(plan))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ca_tools::plan::{ChecklistItem, Step};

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
                })
                .collect(),
            ..Plan::default()
        }
    }

    fn call(name: &str) -> ToolCall {
        ToolCall { id: "c".into(), name: name.into(), arguments: "{}".into() }
    }

    #[test]
    fn a_reminder_names_the_open_items_doing_first_and_counts_the_rest() {
        let mut p = plan(&["done", "todo", "doing", "todo", "todo", "todo", "todo", "todo", "blocked"]);
        p.steps[1].title = "a title\nover two lines".into();
        let r = reminder(&p, None).expect("open");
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
        let r = reminder(&p, Some(&list)).expect("open");
        assert!(r.chars().count() < 2_000, "{}", r.chars().count());
        assert!(r.contains("+194 more") && r.contains("+44 more"), "{r}");
    }

    #[test]
    fn nothing_open_or_a_plan_for_review_is_not_reminded_of() {
        assert_eq!(reminder(&Plan::default(), None), None);
        assert_eq!(reminder(&plan(&["done", "done"]), None), None);
        let mut p = plan(&["todo"]);
        p.review = Some(PROPOSED.into());
        assert_eq!(reminder(&p, None), None);
        let ticked =
            Checklist { name: "Review".into(), items: vec![ChecklistItem { number: 1, text: "a".into(), done: true }] };
        assert_eq!(reminder(&Plan::default(), Some(&ticked)), None);
        let open = Checklist {
            name: "Review".into(),
            items: vec![
                ChecklistItem { number: 1, text: "Tests pass".into(), done: true },
                ChecklistItem { number: 2, text: "Docs".into(), done: false },
            ],
        };
        let r = reminder(&Plan::default(), Some(&open)).expect("the checklist");
        assert!(r.starts_with(LIST_REMINDER), "{r}");
        assert!(r.contains("\"Review\", 1 of 2 ticked; open: 2 Docs."), "{r}");
    }

    #[test]
    fn a_reminder_is_due_every_third_step_since_the_plan_was_shown() {
        let mut k = Keeper::new(true);
        assert!(!k.step(&[call("read_file")]));
        assert!(!k.step(&[call("grep")]));
        assert!(k.step(&[call("run_shell")]));
        k.reminded();
        assert!(!k.step(&[call("read_file")]));
        assert!(!k.step(&[call("plan")]), "a plan call shows it");
        assert!(!k.step(&[call("read_file")]));
        assert!(!k.step(&[call("read_file")]));
        assert!(k.step(&[call("read_file")]));
        let mut off = Keeper::new(false);
        for _ in 0..5 {
            assert!(!off.step(&[call("read_file")]));
        }
    }

    #[test]
    fn a_turn_is_sent_back_once_when_it_worked_after_the_plan_last_changed() {
        let open = plan(&["done", "doing", "todo"]);
        let mut k = Keeper::new(true);
        k.step(&[call("plan")]);
        k.step(&[call("edit_file")]);
        let n = k.end(&open, true).expect("sent back");
        assert!(n.contains("1 of 3 steps done, step 2 doing, 1 to do"), "{n}");
        assert_eq!(k.end(&open, true), None, "never twice");

        // The plan brought up to date last: the turn ends.
        let mut k = Keeper::new(true);
        k.step(&[call("edit_file"), call("plan")]);
        assert_eq!(k.end(&open, true), None);
        // A checklist's tick after the plan's call, or in a step of its own, is bookkeeping: not work after it.
        let mut k = Keeper::new(true);
        k.step(&[call("edit_file"), call("plan"), call("checklist_check")]);
        k.step(&[call("checklist_check")]);
        assert_eq!(k.end(&open, true), None, "the plan brought up to date, then only ticked");
        k.step(&[call("run_shell"), call("checklist_check")]);
        assert!(k.end(&open, false).is_some(), "a command after the plan's call is work");
        // A turn that only read, the plan untouched: not its business.
        let mut k = Keeper::new(true);
        k.step(&[call("read_file")]);
        assert_eq!(k.end(&open, false), None);
        // Files written, the plan never changed: sent back.
        assert!(k.end(&open, true).is_some());
        // Every step done or blocked; a plan for review; no plan.
        let mut k = Keeper::new(true);
        k.step(&[call("plan"), call("edit_file")]);
        assert_eq!(k.end(&plan(&["done", "blocked"]), true), None);
        let mut proposed = open.clone();
        proposed.review = Some(PROPOSED.into());
        assert_eq!(k.end(&proposed, true), None);
        assert_eq!(k.end(&Plan::default(), true), None);
    }
}

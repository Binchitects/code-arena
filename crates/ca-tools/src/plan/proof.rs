//! Proof of a fix: a step may hold `reproduce`, a command that shows the fault. How it went before the fix and after
//! it is kept, so that the plan can say `failed before, passes now`, or that the fault was never shown. A test written
//! to show the fault is itself a change, so what counts as "before" is the first run that failed, not the first run
//! before anything was written.

use serde::{Deserialize, Serialize};

use super::{DONE, Plan, Step, cut, normal};

/// How the command of a step's `reproduce` went. `true`: it passed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Proof {
    pub before: Option<bool>,
    /// Code was written since `before`.
    pub edited: bool,
    /// Since the last change.
    pub after: Option<bool>,
}

impl Proof {
    fn ran(&mut self, passed: bool) {
        if self.before != Some(false) {
            *self = Proof { before: Some(passed), edited: false, after: None };
        } else if passed || self.edited {
            self.after = Some(passed);
        } else {
            self.after = None;
        }
    }

    fn wrote(&mut self) {
        if self.before.is_some() {
            (self.edited, self.after) = (true, None);
        }
    }

    pub fn words(&self) -> &'static str {
        match (self.before, self.edited, self.after) {
            (None, ..) => "not run yet",
            (Some(true), ..) => "never shown to fail",
            (_, false, Some(true)) => "failed, then passed with nothing changed between: it may be flaky",
            (_, true, Some(true)) => "failed before, passes now",
            (_, _, Some(false)) => "failed before, still fails",
            (_, true, None) => "failed before, not run since the last change",
            (_, false, None) => "failed, before any fix",
        }
    }
}

impl Step {
    /// Gives the step its command (none when empty): how another went says nothing of it.
    pub(super) fn show_with(&mut self, command: Option<&str>) {
        let c = command.map(str::trim).filter(|c| !c.is_empty()).map(|c| cut(c, 1000));
        if c != self.reproduce {
            (self.reproduce, self.proof, self.shown) = (c, None, None);
        }
    }

    /// `reproduce: pytest -k late (failed before, passes now)`; none for a step that shows no fault.
    pub fn proof_line(&self) -> Option<String> {
        let c = self.reproduce.as_ref()?;
        Some(format!("reproduce: {c} ({})", self.proof.clone().unwrap_or_default().words()))
    }
}

impl Step {
    /// This command showed the fault before, code was written, and it shows it still.
    pub fn still_shows(&self, command: &str) -> bool {
        self.reproduce.as_deref().is_some_and(|c| normal(c) == normal(command))
            && self.proof.as_ref().is_some_and(|p| p.edited && p.after == Some(false))
    }
}

impl Plan {
    fn proofs(&self, change: impl Fn(&mut Proof), of: impl Fn(&Step) -> bool) -> Option<Plan> {
        let mut p = self.clone();
        for s in p.steps.iter_mut().filter(|s| s.reproduce.is_some() && of(s)) {
            let mut proof = s.proof.clone().unwrap_or_default();
            change(&mut proof);
            s.shown = Some(proof.words().to_string());
            s.proof = Some(proof);
        }
        (p != *self).then_some(p)
    }

    /// The command of a step's `reproduce` ran and its own exit code is known.
    pub fn reproduced(&self, command: &str, passed: bool) -> Option<Plan> {
        self.proofs(|p| p.ran(passed), |s| s.reproduce.as_deref().is_some_and(|c| normal(c) == normal(command)))
    }

    /// Code was written: what passed before is to be shown again, for the steps not done.
    pub fn wrote(&self) -> Option<Plan> {
        self.proofs(Proof::wrote, |s| s.status != DONE && s.proof.as_ref().is_some_and(|p| p.before.is_some()))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn plan() -> Plan {
        let args = json!({"title": "t", "steps": [{"title": "a", "status": "doing", "reproduce": "pytest -k late"}]});
        Plan::default().apply(&args, &|_| true, &mut Default::default()).expect("made").0
    }

    fn after(runs: &[&str]) -> String {
        let mut p = plan();
        for r in runs {
            let next = match *r {
                "edit" => p.wrote(),
                r => p.reproduced(" pytest  -k late", r == "pass"),
            };
            p = next.unwrap_or(p);
        }
        p.steps[0].proof_line().expect("a line").trim_start_matches("reproduce: pytest -k late ").to_string()
    }

    #[test]
    fn a_fix_is_shown_by_a_failure_before_it_and_a_pass_after() {
        assert_eq!(after(&[]), "(not run yet)");
        assert_eq!(after(&["fail"]), "(failed, before any fix)");
        assert_eq!(after(&["fail", "edit"]), "(failed before, not run since the last change)");
        assert_eq!(after(&["fail", "edit", "pass"]), "(failed before, passes now)");
        assert_eq!(after(&["fail", "edit", "fail"]), "(failed before, still fails)");
        assert_eq!(after(&["fail", "edit", "fail", "edit", "pass"]), "(failed before, passes now)");
        assert_eq!(after(&["fail", "edit", "pass", "edit"]), "(failed before, not run since the last change)");
    }

    #[test]
    fn what_was_never_shown_is_said_so() {
        assert_eq!(after(&["pass"]), "(never shown to fail)");
        assert_eq!(after(&["edit", "pass"]), "(never shown to fail)");
        assert_eq!(after(&["pass", "edit", "fail", "edit", "pass"]), "(failed before, passes now)");
        assert!(after(&["fail", "pass"]).contains("may be flaky"));
    }

    #[test]
    fn it_is_kept_with_the_plan_and_another_command_starts_again() {
        let p = plan().reproduced("pytest -k late", false).expect("recorded");
        assert_eq!(p.reproduced("pytest", true), None, "another command");
        let v = serde_json::to_value(&p).expect("json");
        assert_eq!(v["steps"][0]["shown"], "failed, before any fix");
        assert_eq!(serde_json::from_value::<Plan>(v).expect("read"), p);
        assert!(p.text().contains("\n   reproduce: pytest -k late (failed, before any fix)"));
        let again = |c: &str| {
            let args = json!({"steps": [{"number": 1, "reproduce": c}]});
            p.apply(&args, &|_| true, &mut Default::default()).expect("applied").0.steps[0].clone()
        };
        assert_eq!(again("pytest -k late").proof, p.steps[0].proof);
        assert_eq!((again("pytest -k other").proof, again("").reproduce), (None, None));
        // A plan kept by an earlier version has none of it.
        let old = json!({"title": "t", "steps": [{"number": 1, "title": "a", "status": "todo"}]});
        assert_eq!(serde_json::from_value::<Plan>(old).expect("read").steps[0].reproduce, None);
    }
}

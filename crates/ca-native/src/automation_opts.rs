//! What the schedule forms hold besides a schedule's name, prompt, folder and mode: how its time is said (plain words,
//! an interval, a cron, only triggers), its conditions, its policies, and its triggers and actions as fields (a
//! tick, a text) rather than as the words the driver keeps. The window draws the forms (`automation.rs`); this is
//! what they read back into a `schedule_save`, and what they check first.
//!
//! The fields cover the common triggers and actions (a commit, a tag, a signal, one glob, one schedule to follow;
//! run a schedule on success or on failure, write the answer to a file, tell on the desktop, post to an address). A
//! trigger or an action a schedule has that no field is for (made on the page, or by `code-arena schedule add`) is
//! kept as it is and sent back, so that changing a schedule here does not lose it.

use serde_json::{Value, json};

/// The triggers and actions as the fields hold them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fields {
    pub commit: bool,
    pub tag: bool,
    pub signal: bool,
    pub files: String,
    pub after: String,
    /// A file the person's own CI writes when a build ends (`ci:FILE`).
    pub ci: String,
    /// The label of an open issue (`issue:LABEL`).
    pub issue: String,
    /// Open a draft pull request after a run that succeeded (`success:pr`), through the installed `gh` or `glab`.
    pub pr: bool,
    /// Post each run's summary and answer to a chat in Arena (`always:chat`).
    pub chat: bool,
    pub run_ok: String,
    pub run_fail: String,
    pub write: String,
    /// "none", "failure", "success" or "always".
    pub notify: &'static str,
    pub hook: String,
    /// What no field is for, in the words the driver keeps.
    pub rest_triggers: Vec<String>,
    pub rest_actions: Vec<String>,
}

impl Fields {
    /// The fields of a schedule's triggers and actions, as the driver words them.
    pub fn of(triggers: &[String], actions: &[String]) -> Fields {
        let mut f = Fields { notify: "none", ..Fields::default() };
        for t in triggers {
            match t.as_str() {
                "git:commit" if !f.commit => f.commit = true,
                "git:tag" if !f.tag => f.tag = true,
                "signal" if !f.signal => f.signal = true,
                i if i.starts_with("issue:") && f.issue.is_empty() => f.issue = i["issue:".len()..].to_string(),
                _ => match (t.strip_prefix("files:"), t.strip_prefix("after:"), t.strip_prefix("ci:")) {
                    (Some(g), _, _) if f.files.is_empty() => f.files = g.to_string(),
                    (_, Some(n), _) if f.after.is_empty() => f.after = n.to_string(),
                    (_, _, Some(p)) if f.ci.is_empty() => f.ci = p.to_string(),
                    _ => f.rest_triggers.push(t.clone()),
                },
            }
        }
        for a in actions {
            if a == "success:pr" && !f.pr {
                f.pr = true;
            } else if a == "always:chat" && !f.chat {
                f.chat = true;
            } else if let Some(n) = a.strip_prefix("success:run:").filter(|_| f.run_ok.is_empty()) {
                f.run_ok = n.to_string();
            } else if let Some(n) = a.strip_prefix("failure:run:").filter(|_| f.run_fail.is_empty()) {
                f.run_fail = n.to_string();
            } else if let Some(p) = a.strip_prefix("success:write:").filter(|_| f.write.is_empty()) {
                f.write = p.to_string();
            } else if let Some(u) = a.strip_prefix("always:webhook:").filter(|_| f.hook.is_empty()) {
                f.hook = u.to_string();
            } else if f.notify == "none"
                && let Some(on) = ["failure", "success", "always"].into_iter().find(|on| *a == format!("{on}:notify"))
            {
                f.notify = on;
            } else {
                f.rest_actions.push(a.clone());
            }
        }
        f
    }

    /// The triggers as the driver words them: those the fields name, then those kept.
    pub fn triggers(&self) -> Vec<String> {
        let mut v = Vec::new();
        if self.commit {
            v.push("git:commit".to_string());
        }
        if self.tag {
            v.push("git:tag".into());
        }
        if self.signal {
            v.push("signal".into());
        }
        if !self.files.trim().is_empty() {
            v.push(format!("files:{}", self.files.trim()));
        }
        if !self.after.trim().is_empty() {
            v.push(format!("after:{}", self.after.trim()));
        }
        if !self.ci.trim().is_empty() {
            v.push(format!("ci:{}", self.ci.trim()));
        }
        if !self.issue.trim().is_empty() {
            v.push(format!("issue:{}", self.issue.trim()));
        }
        v.extend(self.rest_triggers.iter().cloned());
        v
    }

    pub fn actions(&self) -> Vec<String> {
        let mut v = Vec::new();
        if !self.run_ok.trim().is_empty() {
            v.push(format!("success:run:{}", self.run_ok.trim()));
        }
        if !self.run_fail.trim().is_empty() {
            v.push(format!("failure:run:{}", self.run_fail.trim()));
        }
        if !self.write.trim().is_empty() {
            v.push(format!("success:write:{}", self.write.trim()));
        }
        if self.notify != "none" {
            v.push(format!("{}:notify", self.notify));
        }
        if !self.hook.trim().is_empty() {
            v.push(format!("always:webhook:{}", self.hook.trim()));
        }
        if self.pr {
            v.push("success:pr".into());
        }
        if self.chat {
            v.push("always:chat".into());
        }
        v.extend(self.rest_actions.iter().cloned());
        v
    }
}

/// How the time is said in the form.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Timing {
    Words,
    Every,
    Cron,
    Triggers,
}

/// The form's fields past the basics, as strings and ticks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Values {
    pub timing: Timing,
    pub words: String,
    pub cron: String,
    pub guard: String,
    pub hours: String,
    pub only_changes: bool,
    pub retries: String,
    pub retry_delay: String,
    pub timeout: String,
    pub queue: bool,
    pub catch_up_skip: bool,
    pub dry_first: bool,
    /// What 2.1 added: the tools its runs may use (commas), the idle time it needs, its power ("any", "ac" or
    /// "battery"), its calendar windows (`;` between) and holidays (commas), and whether a run the machine is not ready
    /// for waits instead of being skipped.
    pub tools: String,
    pub idle: String,
    pub power: &'static str,
    pub windows: String,
    pub holidays: String,
    pub if_unmet_wait: bool,
    pub fields: Fields,
}

impl Values {
    /// Why the form cannot be sent yet.
    pub fn problem(&self) -> Option<&'static str> {
        match self.timing {
            Timing::Words if self.words.trim().is_empty() => {
                Some("Say when it runs, like \u{201c}every weekday at 9\u{201d}.")
            }
            Timing::Cron if self.cron.split_whitespace().count() != 5 => {
                Some("A cron has five fields: minute hour day month weekday.")
            }
            Timing::Triggers if self.fields.triggers().is_empty() => Some("Tick a trigger, or give it a time."),
            _ if !self.retries.trim().is_empty() && self.retries.trim().parse::<u32>().is_err() => {
                Some("Tries again is a number.")
            }
            _ => None,
        }
    }

    /// The fields put into a `schedule_save` that has its name, folder, mode, prompt and (for an interval) its
    /// `every` and `at`: the time said the way the form says it, the conditions, the policies, the triggers and the
    /// actions. Every one is sent, so that what was cleared is cleared.
    pub fn put(&self, m: &mut Value) {
        let Some(o) = m.as_object_mut() else { return };
        match self.timing {
            Timing::Every => {}
            Timing::Words => {
                o.remove("every");
                o.remove("at");
                o.insert("when".into(), json!(self.words.trim()));
            }
            Timing::Cron => {
                o.remove("every");
                o.remove("at");
                o.insert("cron".into(), json!(self.cron.split_whitespace().collect::<Vec<_>>().join(" ")));
            }
            Timing::Triggers => {
                o.remove("at");
                o.insert("every".into(), json!(0));
            }
        }
        o.insert("guard".into(), json!(self.guard.trim()));
        o.insert("hours".into(), json!(self.hours.trim()));
        o.insert("only_if_changes".into(), json!(self.only_changes));
        o.insert("retries".into(), json!(self.retries.trim().parse::<u32>().unwrap_or(0)));
        o.insert("retry_delay".into(), json!(self.retry_delay.trim()));
        o.insert("timeout".into(), json!(self.timeout.trim()));
        o.insert("overlap".into(), json!(if self.queue { "queue" } else { "skip" }));
        o.insert("catch_up".into(), json!(if self.catch_up_skip { "skip" } else { "once" }));
        o.insert("dry_first".into(), json!(self.dry_first));
        o.insert("tools".into(), json!(split(&self.tools, ',')));
        o.insert("idle".into(), json!(self.idle.trim()));
        o.insert("power".into(), json!(if self.power == "any" { "" } else { self.power }));
        o.insert("windows".into(), json!(split(&self.windows, ';')));
        o.insert("holidays".into(), json!(split(&self.holidays, ',')));
        o.insert("if_unmet".into(), json!(if self.if_unmet_wait { "wait" } else { "skip" }));
        o.insert("triggers".into(), json!(self.fields.triggers()));
        o.insert("actions".into(), json!(self.fields.actions()));
    }
}

/// A form's list in one line: the parts between the separator, trimmed, none empty.
pub fn split(text: &str, sep: char) -> Vec<String> {
    text.split(sep).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).collect()
}

/// Seconds as the form's fields say them: "5m", or nothing for none.
pub fn seconds_words(s: u64) -> String {
    match s {
        0 => String::new(),
        s if s % 86_400 == 0 => format!("{}d", s / 86_400),
        s if s % 3600 == 0 => format!("{}h", s / 3600),
        s if s % 60 == 0 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

/// A `schedule_words` reply as the form's preview says it: the words and the next times, or why not.
pub fn preview_text(m: &Value) -> String {
    if m["ok"].as_bool() != Some(true) {
        return m["error"].as_str().unwrap_or("").to_string();
    }
    let mut out = m["words"].as_str().unwrap_or("").to_string();
    let next: Vec<&str> =
        m["next"].as_array().map(|a| a.iter().filter_map(|t| t["words"].as_str()).collect()).unwrap_or_default();
    if !next.is_empty() {
        out.push_str(&format!("\nNext: {}", next.join(", ")));
    }
    out
}

/// A `schedule_history` reply as lines of words, newest first, then the trend.
pub fn history_text(m: &Value) -> String {
    if let Some(e) = m["error"].as_str() {
        return e.to_string();
    }
    let runs = m["runs"].as_array().cloned().unwrap_or_default();
    if runs.is_empty() {
        return "It has not run yet.".into();
    }
    let n = |v: &Value| v.as_u64().unwrap_or(0);
    let k = |x: u64| if x >= 10_000 { format!("{}k", x / 1000) } else { x.to_string() };
    let mut lines: Vec<String> = runs
        .iter()
        .rev()
        .map(|r| {
            let mut parts =
                vec![format!("{}  {}", r["started_words"].as_str().unwrap_or(""), r["outcome"].as_str().unwrap_or(""))];
            if let Some(ms) = r["took_ms"].as_u64() {
                let s = ms.div_ceil(1000);
                parts.push(if s < 60 { format!("{s} s") } else { format!("{} min {} s", s / 60, s % 60) });
            }
            if n(&r["prompt"]) + n(&r["completion"]) > 0 {
                parts.push(format!("{} in, {} out", k(n(&r["prompt"])), k(n(&r["completion"]))));
            }
            if let Some(v) = r["tok_s"].as_f64() {
                parts.push(format!("{v:.0} tok/s"));
            }
            if let Some(c) = r["cost"].as_f64() {
                parts.push(format!("cost {c:.4}"));
            }
            if let Some(f) = r["files"].as_u64() {
                parts.push(format!("{f} file{} changed", if f == 1 { "" } else { "s" }));
            }
            if r["dry"].as_bool() == Some(true) {
                parts.push("dry run".into());
            }
            let mut line = parts.join(" \u{b7} ");
            if let Some(s) = r["summary"].as_str().filter(|s| !s.is_empty()) {
                line.push_str(&format!("\n    \u{201c}{s}\u{201d}"));
            }
            for t in r["then"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                line.push_str(&format!("\n    then: {t}"));
            }
            line
        })
        .collect();
    let t = &m["trend"];
    if let (Some(runs), Some(failed)) = (t["runs"].as_u64().filter(|r| *r > 0), t["failed"].as_u64()) {
        lines.push(format!("{failed} of {runs} runs failed ({}%)", failed * 100 / runs));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn fields_hold_what_they_are_for_and_keep_the_rest() {
        let t = words(&["files:src/**/*.rs", "git:tag", "after:nightly", "files:docs/**", "after:other", "signal"]);
        let a = words(&[
            "success:run:report",
            "failure:run:alert",
            "success:write:out.md",
            "failure:notify",
            "always:webhook:https://h.example.com/x",
            "failure:write:bad.md",
            "failure:prompt:Say what broke",
            "always:notify",
        ]);
        let f = Fields::of(&t, &a);
        assert_eq!(
            (f.files.as_str(), f.after.as_str(), f.tag, f.signal, f.commit),
            ("src/**/*.rs", "nightly", true, true, false)
        );
        assert_eq!(
            (f.run_ok.as_str(), f.run_fail.as_str(), f.write.as_str(), f.notify),
            ("report", "alert", "out.md", "failure")
        );
        assert_eq!(f.hook, "https://h.example.com/x");
        assert_eq!(f.rest_triggers, ["files:docs/**", "after:other"]);
        assert_eq!(f.rest_actions, ["failure:write:bad.md", "failure:prompt:Say what broke", "always:notify"]);
        // Sent back, nothing is lost (the order may differ).
        let (mut back_t, mut back_a) = (f.triggers(), f.actions());
        let (mut want_t, mut want_a) = (t, a);
        back_t.sort();
        want_t.sort();
        back_a.sort();
        want_a.sort();
        assert_eq!((back_t, back_a), (want_t, want_a));
    }

    #[test]
    fn a_cleared_field_clears_its_trigger_or_action() {
        let mut f = Fields::of(&words(&["git:commit", "files:a/*"]), &words(&["success:write:x", "failure:notify"]));
        f.commit = false;
        f.files.clear();
        f.write = "  ".into();
        f.notify = "none";
        assert!(f.triggers().is_empty() && f.actions().is_empty());
    }

    fn values() -> Values {
        Values {
            timing: Timing::Words,
            words: "every weekday at 9".into(),
            cron: String::new(),
            guard: String::new(),
            hours: String::new(),
            only_changes: false,
            retries: "0".into(),
            retry_delay: String::new(),
            timeout: String::new(),
            queue: false,
            catch_up_skip: false,
            dry_first: false,
            tools: String::new(),
            idle: String::new(),
            power: "any",
            windows: String::new(),
            holidays: String::new(),
            if_unmet_wait: false,
            fields: Fields { notify: "none", ..Fields::default() },
        }
    }

    #[test]
    fn the_time_is_put_the_way_the_form_says_it() {
        let base = json!({"type": "schedule_save", "name": "n", "every": "1d", "at": "09:00"});
        let put = |v: &Values| {
            let mut m = base.clone();
            v.put(&mut m);
            m
        };
        let m = put(&values());
        assert_eq!((m["when"].as_str(), m.get("every"), m.get("at")), (Some("every weekday at 9"), None, None));
        let m = put(&Values { timing: Timing::Every, ..values() });
        assert_eq!((m["every"].as_str(), m["at"].as_str(), m.get("when")), (Some("1d"), Some("09:00"), None));
        let m = put(&Values { timing: Timing::Cron, cron: " 0  9 * * 1-5 ".into(), ..values() });
        assert_eq!((m["cron"].as_str(), m.get("every")), (Some("0 9 * * 1-5"), None));
        let mut v = values();
        v.timing = Timing::Triggers;
        v.fields.signal = true;
        let m = put(&v);
        assert_eq!((m["every"].as_u64(), m["triggers"].clone()), (Some(0), json!(["signal"])));
        // Every other field is always sent.
        for k in [
            "guard",
            "hours",
            "only_if_changes",
            "retries",
            "retry_delay",
            "timeout",
            "overlap",
            "catch_up",
            "dry_first",
            "tools",
            "idle",
            "power",
            "windows",
            "holidays",
            "if_unmet",
            "triggers",
            "actions",
        ] {
            assert!(m.get(k).is_some(), "{k}");
        }
    }

    #[test]
    fn the_2_1_fields_are_sent_as_lists_and_words_and_the_new_triggers_and_actions_have_fields() {
        let v = Values {
            tools: " read_file, grep ,, mcp__docs__*".into(),
            idle: "10m".into(),
            power: "battery",
            windows: "mon-fri 09:00-17:00; sat".into(),
            holidays: "2026-12-25, 03-21".into(),
            if_unmet_wait: true,
            ..values()
        };
        let mut m = json!({"type": "schedule_save", "name": "n"});
        v.put(&mut m);
        assert_eq!(m["tools"], json!(["read_file", "grep", "mcp__docs__*"]));
        assert_eq!(
            (m["idle"].as_str(), m["power"].as_str(), m["if_unmet"].as_str()),
            (Some("10m"), Some("battery"), Some("wait"))
        );
        assert_eq!(m["windows"], json!(["mon-fri 09:00-17:00", "sat"]));
        assert_eq!(m["holidays"], json!(["2026-12-25", "03-21"]));
        let mut m = json!({});
        values().put(&mut m);
        assert_eq!(
            (m["power"].as_str(), m["if_unmet"].as_str(), m["tools"].clone()),
            (Some(""), Some("skip"), json!([]))
        );
        // A CI file, a draft pull request and a chat post are fields, and come back as the driver words them.
        let f =
            Fields::of(&words(&["ci:.ci/result", "signal"]), &words(&["success:pr", "always:chat", "failure:notify"]));
        assert_eq!((f.ci.as_str(), f.pr, f.chat, f.notify), (".ci/result", true, true, "failure"));
        assert!(f.rest_triggers.is_empty() && f.rest_actions.is_empty());
        assert_eq!(f.triggers(), ["signal", "ci:.ci/result"]);
        assert_eq!(f.actions(), ["failure:notify", "success:pr", "always:chat"]);
        // An issue's label is one too; a second one is kept as it stands.
        let f = Fields::of(&words(&["issue:kind: bug", "issue:other"]), &[]);
        assert_eq!((f.issue.as_str(), f.rest_triggers.as_slice()), ("kind: bug", &["issue:other".to_string()][..]));
        assert_eq!(f.triggers(), ["issue:kind: bug", "issue:other"]);
    }

    #[test]
    fn a_form_that_cannot_be_sent_says_why() {
        assert_eq!(values().problem(), None);
        assert!(Values { words: " ".into(), ..values() }.problem().is_some());
        assert!(Values { timing: Timing::Cron, cron: "0 9 * *".into(), ..values() }.problem().is_some());
        assert!(Values { timing: Timing::Triggers, ..values() }.problem().is_some());
        assert!(Values { retries: "two".into(), ..values() }.problem().is_some());
        let mut v = Values { timing: Timing::Triggers, ..values() };
        v.fields.commit = true;
        assert_eq!(v.problem(), None);
    }

    #[test]
    fn replies_are_said_in_words() {
        assert_eq!(
            preview_text(
                &json!({"ok": true, "words": "every weekday at 09:00", "cron": "0 9 * * 1-5", "next": [{"words": "2026-12-21 09:00"}, {"words": "2026-12-22 09:00"}]})
            ),
            "every weekday at 09:00\nNext: 2026-12-21 09:00, 2026-12-22 09:00"
        );
        assert_eq!(preview_text(&json!({"ok": false, "error": "Not understood"})), "Not understood");
        let h = history_text(&json!({
            "runs": [
                {"started_words": "2026-12-17 09:00", "outcome": "failed (exit code 1)", "took_ms": 4000, "prompt": 100, "completion": 10, "summary": "", "then": []},
                {"started_words": "2026-12-18 09:00", "outcome": "ok", "took_ms": 125000, "prompt": 12000, "completion": 300, "tok_s": 41.6, "cost": 0.5, "files": 1, "summary": "Two files", "then": ["failure:notify: told"], "dry": false},
            ],
            "trend": {"runs": 2, "failed": 1},
        }));
        let lines: Vec<&str> = h.lines().collect();
        assert!(
            lines[0].starts_with("2026-12-18 09:00  ok \u{b7} 2 min 5 s \u{b7} 12k in, 300 out \u{b7} 42 tok/s"),
            "{h}"
        );
        assert!(lines[0].ends_with("1 file changed"), "{h}");
        assert!(h.contains("\u{201c}Two files\u{201d}") && h.contains("then: failure:notify: told"));
        assert!(h.ends_with("1 of 2 runs failed (50%)"), "{h}");
        assert_eq!(history_text(&json!({"runs": []})), "It has not run yet.");
        assert_eq!(history_text(&json!({"error": "gone"})), "gone");
        assert_eq!(seconds_words(300), "5m");
    }
}

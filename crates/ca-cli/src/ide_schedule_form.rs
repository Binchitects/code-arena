//! What the schedule form (the native IDE's and the page's, which VS Code shows too) needs of the driver besides the
//! list: a schedule's conditions, triggers and actions as the form's fields, the times a timing comes next, plain words
//! read as a cron, a schedule's history, and a form's fields read back into a schedule's settings. The messages are
//! `ide_automation`'s (`schedule_history`, `schedule_words`, `schedule_trigger`, `schedule_confirm`); this is their
//! content, kept apart from the list.
//!
//! - `schedule_history{name}` answers `schedule_history{name, runs: [{id, started, started_words, ended, outcome,
//!   ok, failed, took_ms, prompt, cached, completion, cost, tok_s, files, summary, dry, attempt, then}], trend:
//!   {runs, failed, avg_ms, avg_cost}}`, or `{name, error}`.
//! - `schedule_words{text?, cron?, every?, at?}` answers `schedule_words{ok, cron?, words?, next: [{at, words}],
//!   error?}`: `text` (plain words, "every weekday at 9") read as a cron and its next three times; a `cron` or an
//!   `every` and `at` alone only their next times.
//! - `schedule_trigger{name}`: a `signal` left for the schedule and the due ones looked at at once; a notice.
//! - `schedule_confirm{name}`: its dry first run confirmed; a notice.
//! - `schedule_save` also takes the form's other fields: `when` (plain words, in place of `cron`), `triggers`
//!   (words), `actions` (words), `guard`, `only_if_changes`, `hours`, `retries`, `retry_delay` and `timeout` (seconds
//!   or "5m"), `overlap`, `catch_up`, `dry_first`, and since 2.1 `tools` (the tools its runs may use: names, `*` any
//!   characters), `idle` (seconds or "10m": input idle time needed), `power` ("ac" or "battery"), `windows`
//!   ("mon-fri 09:00-17:30"), `holidays` ("2026-12-25", "03-21", "2027-03-20..2027-03-24") and `if_unmet` ("skip" or
//!   "wait"). A save that names none of them keeps the schedule's own; one that names some keeps, for each it does
//!   not name, what the schedule has.

use std::path::Path;

use serde_json::{Value, json};

use crate::schedules::{
    self, CatchUp, Ext, IfUnmet, Overlap, Schedule, actions::Action, conditions::Power, history, words,
};

/// A time as local words.
fn at_words(t: i64) -> String {
    chrono::DateTime::from_timestamp(t, 0)
        .map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

/// The next times of a timing, with their words: a cron's next three, an interval's next one.
pub fn preview(s: &Schedule) -> Vec<Value> {
    let times = match &s.cron {
        Some(c) => words::next_times(c, schedules::now(), 3).unwrap_or_default(),
        None if s.every == 0 || s.off => vec![],
        None => vec![s.next()],
    };
    times.into_iter().map(|t| json!({"at": t, "words": at_words(t)})).collect()
}

/// A schedule's fields beyond the list's own, as the form shows and edits them.
pub fn fields(s: &Schedule) -> Value {
    let e = &s.ext;
    let triggers: Vec<Value> = e
        .triggers
        .iter()
        .map(|t| json!({"text": t, "words": schedules::triggers::Trigger::parse(t).map(|t| t.words()).unwrap_or_else(|e| e)}))
        .collect();
    json!({
        "cron_words": s.cron.as_deref().and_then(words::describe),
        "next_times": preview(s),
        "triggers": triggers,
        "actions": e.actions.iter().map(|a| json!({"text": a.text(), "words": a.words()})).collect::<Vec<_>>(),
        "guard": e.guard,
        "only_if_changes": e.only_if_changes,
        "hours": e.hours,
        "retries": e.retries,
        "retry_delay": e.retry_delay,
        "timeout": e.timeout,
        "overlap": if e.overlap == Overlap::Queue { "queue" } else { "skip" },
        "catch_up": if e.catch_up == CatchUp::Skip { "skip" } else { "once" },
        "dry_first": e.dry_first,
        "tools": e.tools,
        "idle": e.idle,
        "power": e.power.map_or("", |p| p.word()),
        "windows": e.windows,
        "holidays": e.holidays,
        "if_unmet": if e.if_unmet == IfUnmet::Wait { "wait" } else { "skip" },
        "confirmed": e.confirmed,
        "held": s.held(),
        "notes": e.notes(),
        "not_run": e.skipped.as_ref().map(|k| k.why.clone()),
        "waiting": e.waiting.as_ref().map(|k| k.why.clone()),
        "last_summary": s.last.as_ref().and_then(|r| r.stats.as_ref()).map(|st| st.summary.clone()).filter(|t| !t.is_empty()),
    })
}

/// Seconds from a number or "5m".
fn secs(v: &Value) -> Result<u64, String> {
    match v {
        Value::Null => Ok(0),
        Value::Number(n) => n.as_u64().ok_or_else(|| "a number of seconds".to_string()),
        Value::String(s) if s.trim().is_empty() => Ok(0),
        Value::String(s) if s.trim() == "0" => Ok(0),
        Value::String(s) => schedules::interval(s).ok_or_else(|| format!("{s:?} is not a time: 30s, 5m, 2h")),
        _ => Err("a time: 30s, 5m, 2h".into()),
    }
}

/// The words of a list a form sends: an array of strings, or one string a line each; empty lines left out.
fn lines(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => {
            a.iter().filter_map(Value::as_str).map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).collect()
        }
        Value::String(s) => s.lines().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).collect(),
        _ => vec![],
    }
}

/// The form's conditions, policies, triggers and actions of a `schedule_save`: none when it names none of them (the
/// schedule keeps what it has). A key it leaves out (or sends as null) keeps what `was` (the schedule's own) has, so a
/// form that knows only some of the fields never erases the others. Why not when a field cannot be read.
pub fn ext_of(m: &Value, was: Option<&Ext>) -> Result<Option<Ext>, String> {
    const KEYS: [&str; 18] = [
        "triggers",
        "actions",
        "guard",
        "only_if_changes",
        "hours",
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
        "issues_per_hour",
    ];
    let named = |k: &str| m.get(k).is_some_and(|v| !v.is_null());
    if !KEYS.iter().any(|k| named(k)) {
        return Ok(None);
    }
    let mut e = was.cloned().map_or_else(Ext::default, |w| Ext {
        paused: None,
        skipped: None,
        waiting: None,
        downgraded: false,
        // `schedules::checked` keeps a confirmation only for a schedule that still has its dry first run.
        confirmed: false,
        ..w
    });
    let text = |k: &str| m[k].as_str().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
    if named("guard") {
        e.guard = text("guard");
    }
    if named("only_if_changes") {
        e.only_if_changes = m["only_if_changes"].as_bool().unwrap_or(false);
    }
    if named("hours") {
        e.hours = text("hours");
    }
    if named("retries") {
        e.retries = m["retries"].as_u64().unwrap_or(0) as u32;
    }
    if named("retry_delay") {
        e.retry_delay = secs(&m["retry_delay"]).map_err(|e| format!("The delay between tries: {e}"))?;
    }
    if named("timeout") {
        e.timeout = secs(&m["timeout"]).map_err(|e| format!("The time limit: {e}"))?;
    }
    if named("overlap") {
        e.overlap = match m["overlap"].as_str() {
            Some("queue") => Overlap::Queue,
            Some("skip") | Some("") => Overlap::Skip,
            Some(o) => return Err(format!("Overlap is skip or queue, not {o:?}")),
            None => return Err("Overlap is skip or queue".into()),
        };
    }
    if named("catch_up") {
        e.catch_up = match m["catch_up"].as_str() {
            Some("skip") => CatchUp::Skip,
            Some("once") | Some("") => CatchUp::Once,
            Some(o) => return Err(format!("Catch-up is once or skip, not {o:?}")),
            None => return Err("Catch-up is once or skip".into()),
        };
    }
    if named("dry_first") {
        e.dry_first = m["dry_first"].as_bool().unwrap_or(false);
    }
    if named("triggers") {
        e.triggers = lines(&m["triggers"]);
    }
    if named("actions") {
        e.actions = lines(&m["actions"]).iter().map(|a| Action::parse(a)).collect::<Result<_, _>>()?;
    }
    if named("tools") {
        // Commas and lines both separate: a person types either.
        e.tools = lines(&m["tools"])
            .iter()
            .flat_map(|l| l.split(','))
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .collect();
    }
    if named("idle") {
        e.idle = secs(&m["idle"]).map_err(|e| format!("The idle time: {e}"))?;
    }
    if named("power") {
        e.power = match m["power"].as_str().map(str::trim) {
            None | Some("") | Some("any") => None,
            Some(p) => Some(Power::parse(p).ok_or_else(|| format!("Power is ac or battery, not {p:?}"))?),
        };
    }
    if named("windows") {
        e.windows = lines(&m["windows"]);
    }
    if named("holidays") {
        e.holidays = lines(&m["holidays"])
            .iter()
            .flat_map(|l| l.split(','))
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .collect();
    }
    if named("if_unmet") {
        e.if_unmet = match m["if_unmet"].as_str().map(str::trim) {
            Some("wait") => IfUnmet::Wait,
            Some("skip") | Some("") => IfUnmet::Skip,
            Some(o) => return Err(format!("When the machine is not as asked: skip or wait, not {o:?}")),
            None => return Err("When the machine is not as asked: skip or wait".into()),
        };
    }
    if named("issues_per_hour") {
        let n = m["issues_per_hour"].as_u64().and_then(|n| u32::try_from(n).ok());
        e.issues_per_hour = n.ok_or("Issues an hour is a number")?;
    }
    Ok(Some(e))
}

/// The `schedule_history` reply.
pub fn history_of(config: &Path, name: &str) -> Value {
    let Ok(all) = schedules::load(config) else {
        return json!({"type": "schedule_history", "name": name, "error": "The schedules cannot be read."});
    };
    let Some(s) = all.iter().find(|s| s.name == name) else {
        return json!({"type": "schedule_history", "name": name, "error": "There is no such schedule."});
    };
    let kept: Vec<schedules::Run> =
        schedules::runs(config, name).into_iter().filter(|r| r.started >= s.added).collect();
    let mut v = history::json(&kept, schedules::now());
    v["type"] = json!("schedule_history");
    v["name"] = json!(name);
    v
}

/// The `schedule_words` reply.
pub fn words_of(m: &Value) -> Value {
    let now = schedules::now();
    let times = |cron: &str| -> Result<Vec<Value>, String> {
        Ok(words::next_times(cron, now, 3)?.into_iter().map(|t| json!({"at": t, "words": at_words(t)})).collect())
    };
    if let Some(text) = m["text"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
        return match words::parse(text).and_then(|said| times(&said.cron).map(|n| (said, n))) {
            Ok((said, next)) => {
                json!({"type": "schedule_words", "ok": true, "cron": said.cron, "words": said.words, "next": next})
            }
            Err(e) => json!({"type": "schedule_words", "ok": false, "error": e, "next": []}),
        };
    }
    if let Some(cron) = m["cron"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
        return match times(cron) {
            Ok(next) => {
                json!({"type": "schedule_words", "ok": true, "cron": cron, "words": words::describe(cron).unwrap_or_else(|| format!("cron \"{cron}\"")), "next": next})
            }
            Err(e) => json!({"type": "schedule_words", "ok": false, "error": e, "next": []}),
        };
    }
    let every = match &m["every"] {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => schedules::interval(s),
        _ => None,
    };
    match every {
        Some(e) if e >= 60 => {
            let mut at = now + e as i64;
            // A day or more with a time of day: the next one at that time.
            if let (Some(a), true) = (m["at"].as_str(), e >= 86_400)
                && let Some((h, mi)) =
                    a.split_once(':').and_then(|(h, mi)| Some((h.parse::<u32>().ok()?, mi.parse::<u32>().ok()?)))
            {
                use chrono::{Local, TimeZone as _, Timelike as _};
                if let Some(t) =
                    Local.timestamp_opt(at, 0).single().and_then(|t| t.with_hour(h)?.with_minute(mi)?.with_second(0))
                {
                    at = t.timestamp();
                }
            }
            json!({"type": "schedule_words", "ok": true, "words": format!("every {}", schedules::interval_words(e)), "next": [{"at": at, "words": at_words(at)}]})
        }
        _ => {
            json!({"type": "schedule_words", "ok": false, "error": "How often: every 30m, 2h, 1d, or plain words like \"every weekday at 9\".", "next": []})
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_form_without_those_fields_keeps_the_schedule_and_one_with_them_reads_every_one() {
        assert_eq!(ext_of(&json!({"name": "n", "every": "1h"}), None), Ok(None));
        assert_eq!(ext_of(&json!({"triggers": null}), None), Ok(None));
        let e = ext_of(&json!({
            "triggers": ["files:src/**", "signal"],
            "actions": "failure:notify\nsuccess:write:out.md\n",
            "guard": "test -f x", "only_if_changes": true, "hours": "09:00-17:00",
            "retries": 2, "retry_delay": "5m", "timeout": 1800, "overlap": "queue", "catch_up": "skip", "dry_first": true,
        }), None)
        .expect("read")
        .expect("some");
        assert_eq!(e.triggers, ["files:src/**", "signal"]);
        assert_eq!(e.actions.len(), 2);
        assert_eq!((e.retries, e.retry_delay, e.timeout), (2, 300, 1800));
        assert_eq!(
            (e.overlap, e.catch_up, e.dry_first, e.only_if_changes),
            (Overlap::Queue, CatchUp::Skip, true, true)
        );
        assert_eq!((e.guard.as_deref(), e.hours.as_deref()), (Some("test -f x"), Some("09:00-17:00")));
        assert!(e.checked().is_ok());
    }

    #[test]
    fn the_2_1_fields_are_read_and_a_form_that_does_not_name_them_keeps_the_schedules_own() {
        let e = ext_of(
            &json!({
                "tools": "read_file, grep\nmcp__docs__*", "idle": "10m", "power": "battery",
                "windows": ["mon-fri 09:00-17:00", "sat"], "holidays": "2026-12-25, 03-21", "if_unmet": "wait",
            }),
            None,
        )
        .expect("read")
        .expect("some");
        assert_eq!(e.tools, ["read_file", "grep", "mcp__docs__*"]);
        assert_eq!((e.idle, e.power, e.if_unmet), (600, Some(Power::Battery), IfUnmet::Wait));
        assert_eq!(e.windows, ["mon-fri 09:00-17:00", "sat"]);
        assert_eq!(e.holidays, ["2026-12-25", "03-21"]);
        assert!(e.checked().is_ok());
        // A form of 2.0 that sends only its own keys erases none of these.
        let kept = ext_of(&json!({"retries": 3, "guard": "true"}), Some(&e)).expect("read").expect("some");
        assert_eq!((kept.retries, kept.guard.as_deref()), (3, Some("true")));
        assert_eq!(
            (&kept.tools, kept.idle, kept.power, &kept.windows, &kept.holidays, kept.if_unmet),
            (&e.tools, e.idle, e.power, &e.windows, &e.holidays, e.if_unmet)
        );
        // Naming one empty clears it; the others stay.
        let cleared = ext_of(&json!({"tools": [], "power": ""}), Some(&e)).expect("read").expect("some");
        assert!(cleared.tools.is_empty() && cleared.power.is_none() && cleared.idle == 600);
        for bad in [json!({"power": "solar"}), json!({"if_unmet": "never"}), json!({"idle": "soon"})] {
            assert!(ext_of(&bad, None).is_err(), "{bad}");
        }
        assert!(ext_of(&json!({"windows": ["noday"]}), None).expect("read").expect("some").checked().is_err());
        let fields = fields(&Schedule {
            ext: e,
            ..schedules::checked(
                &[],
                schedules::New {
                    name: "n".into(),
                    prompt: "p".into(),
                    folder: ".".into(),
                    every: 3600,
                    at: None,
                    cron: None,
                    mode: String::new(),
                    model: None,
                    ext: None,
                },
                false,
            )
            .expect("schedule")
        });
        assert_eq!(fields["power"], json!("battery"));
        assert_eq!(fields["idle"], json!(600));
        assert_eq!(fields["tools"], json!(["read_file", "grep", "mcp__docs__*"]));
        assert_eq!(fields["if_unmet"], json!("wait"));
        assert!(
            fields["notes"]
                .as_array()
                .expect("notes")
                .iter()
                .any(|n| n.as_str().is_some_and(|n| n.contains("tools: read_file")))
        );
    }

    #[test]
    fn a_field_that_cannot_be_read_says_which() {
        assert!(ext_of(&json!({"retry_delay": "soon"}), None).expect_err("bad").contains("delay"));
        assert!(ext_of(&json!({"timeout": true}), None).expect_err("bad").contains("time limit"));
        assert!(ext_of(&json!({"overlap": "stack"}), None).expect_err("bad").contains("Overlap"));
        assert!(ext_of(&json!({"actions": ["bogus"]}), None).is_err());
    }

    #[test]
    fn plain_words_cron_and_interval_each_answer_with_their_next_times() {
        let v = words_of(&json!({"text": "every weekday at 9"}));
        assert_eq!((v["ok"].clone(), v["cron"].clone()), (json!(true), json!("0 9 * * 1-5")));
        assert_eq!(v["next"].as_array().map(Vec::len), Some(3));
        assert_eq!(words_of(&json!({"text": "whenever"}))["ok"], json!(false));
        let v = words_of(&json!({"cron": "*/30 * * * *"}));
        assert_eq!(v["words"], json!("every 30 minutes"));
        assert_eq!(words_of(&json!({"cron": "61 * * * *"}))["ok"], json!(false));
        let v = words_of(&json!({"every": "2h"}));
        assert_eq!(v["next"].as_array().map(Vec::len), Some(1));
        assert_eq!(words_of(&json!({"every": "10s"}))["ok"], json!(false));
        assert_eq!(words_of(&json!({}))["ok"], json!(false));
    }
}

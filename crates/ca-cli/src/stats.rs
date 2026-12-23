//! `code-arena stats` and `/stats`: what the model's turns cost in time and tokens and how fast they were, read from
//! the session store on this machine. Nothing is sent anywhere; an export (`--json`, `--csv`) holds numbers, model
//! names and days, never a prompt, a message or a path (a project is a short mark of its folder).

use std::collections::BTreeMap;

use anyhow::{Context as _, bail};
use ca_llm::money::Money;
use ca_session::{StatsFilter, Store, TurnUsage};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};

/// What a group of turns used, summed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Totals {
    pub turns: u64,
    pub ms: u64,
    pub tools_ms: u64,
    pub wait_ms: u64,
    pub prompt: u64,
    pub cached: u64,
    pub completion: u64,
    /// What the turns whose cost is known came to, exact; none where none is, or where they are in two currencies.
    pub cost: Option<Money>,
    /// The currency's label of `cost`.
    pub currency: Option<String>,
    /// Some of `cost` is an estimate.
    pub cost_approx: bool,
    /// The turns `cost` is the sum of: fewer than all where a model had no price.
    pub costed: u64,
    /// Costs in two currencies came: they have no sum.
    pub mixed: bool,
    /// Turns whose calls measured their speed, and their sums.
    pub measured: u64,
    pub first_ms: u64,
    pub gen_ms: u64,
    pub gen_tokens: u64,
    pub think_ms: u64,
    pub think_tokens: u64,
    pub retries: u64,
    /// The tokens a second of each measured turn.
    pub rates: Vec<f64>,
}

impl Totals {
    /// Adds one turn's stored usage; a field it does not say counts as nothing.
    pub fn add(&mut self, u: &Value) {
        let n = |k: &str| u[k].as_u64().unwrap_or(0);
        self.turns += 1;
        self.ms += n("ms");
        self.tools_ms += n("tools_ms");
        self.wait_ms += n("wait_ms");
        self.prompt += n("prompt");
        self.cached += n("cached");
        self.completion += n("completion");
        self.think_ms += n("think_ms");
        self.think_tokens += n("think_tokens");
        self.retries += n("retries");
        if let Some(c) = u["cost"].as_f64().and_then(Money::of_f64) {
            self.costed += 1;
            // One kept with no label is in the label there is without one.
            let currency = Some(u["currency"].as_str().unwrap_or(ca_llm::money::CURRENCY).to_string());
            self.mixed |= self.cost.is_some() && self.currency != currency;
            self.cost = (!self.mixed).then(|| self.cost.unwrap_or_default().plus(c));
            self.cost_approx |= u["cost_approx"] == true;
            self.currency = currency;
        }
        if u["gen_ms"].is_u64() {
            self.measured += 1;
            self.first_ms += n("first_ms");
            self.gen_ms += n("gen_ms");
            self.gen_tokens += n("gen_tokens");
            let rate = u["tok_s"].as_f64().or_else(|| rate_of(n("gen_tokens"), n("gen_ms")));
            self.rates.extend(rate.filter(|r| r.is_finite() && *r > 0.0));
        }
    }

    /// Time in work: the turn's time but the waits for the person.
    pub fn work_ms(&self) -> u64 {
        self.ms.saturating_sub(self.wait_ms)
    }

    /// Tokens a second over all the writing measured (not the mean of the turns' rates).
    pub fn tokens_per_second(&self) -> Option<f64> {
        rate_of(self.gen_tokens, self.gen_ms)
    }

    /// The median of the turns' rates.
    pub fn rate_median(&self) -> Option<f64> {
        percentile(&self.rates, 50)
    }

    /// The 95th percentile of the turns' rates: 95 turns in 100 were as fast as this or slower.
    pub fn rate_p95(&self) -> Option<f64> {
        percentile(&self.rates, 95)
    }

    /// The wait for the first token, by measured turn.
    pub fn first_token_ms(&self) -> Option<u64> {
        (self.measured > 0).then(|| self.first_ms / self.measured)
    }

    /// Of the tokens written, the share that was thinking (percent), where the provider said it.
    pub fn thinking_share(&self) -> Option<u64> {
        (self.completion > 0 && self.think_tokens > 0).then(|| (self.think_tokens * 100 / self.completion).min(100))
    }

    pub fn cached_share(&self) -> Option<u64> {
        (self.prompt > 0 && self.cached > 0).then(|| (self.cached * 100 / self.prompt).min(100))
    }

    pub fn to_json(&self) -> Value {
        let r1 = |v: f64| (v * 10.0).round() / 10.0;
        let mut v = json!({
            "turns": self.turns, "ms": self.ms, "work_ms": self.work_ms(), "wait_ms": self.wait_ms,
            "tools_ms": self.tools_ms, "prompt": self.prompt, "cached": self.cached, "completion": self.completion,
            "cost": self.cost.map(Money::to_f64), "measured_turns": self.measured, "first_token_ms": self.first_token_ms(),
            "gen_ms": self.gen_ms, "gen_tokens": self.gen_tokens, "tok_s": self.tokens_per_second().map(r1),
            "tok_s_median": self.rate_median().map(r1), "tok_s_p95": self.rate_p95().map(r1),
            "think_ms": self.think_ms, "think_tokens": self.think_tokens, "thinking_percent": self.thinking_share(),
            "retries": self.retries,
        });
        // Beside a cost only.
        if self.cost.is_some() {
            if let Some(c) = &self.currency {
                v["currency"] = json!(c);
            }
            if self.cost_approx {
                v["cost_approx"] = json!(true);
            }
        }
        v
    }

    /// The cost in words, where it is known, with how many of the turns it is of where that is not all.
    pub fn cost_words(&self) -> Option<String> {
        let about = if self.cost_approx { "about " } else { "" };
        let currency = self.currency.as_deref().unwrap_or(ca_llm::money::CURRENCY);
        let of = if self.costed < self.turns {
            format!(" for {} of {} turns", self.costed, self.turns)
        } else {
            String::new()
        };
        self.cost.map(|c| format!("{about}{}{of}", c.words(currency)))
    }
}

/// Tokens a second over a generation time: none for no tokens or a time too short to say a speed (the same floor a
/// call is measured with, so a turn that kept no `tok_s` is not given a speed the call itself would not have).
fn rate_of(tokens: u64, gen_ms: u64) -> Option<f64> {
    (gen_ms >= ca_llm::metrics::SHORTEST_GENERATION_MS && tokens > 0).then(|| tokens as f64 * 1000.0 / gen_ms as f64)
}

/// The `p`th percentile (nearest rank) of some rates; none for none.
fn percentile(rates: &[f64], p: usize) -> Option<f64> {
    if rates.is_empty() {
        return None;
    }
    let mut v = rates.to_vec();
    v.sort_by(f64::total_cmp);
    let rank = (p * v.len()).div_ceil(100).clamp(1, v.len());
    Some(v[rank - 1])
}

/// What the stats say: the whole, and by day (UTC), model and project.
#[derive(Debug, Default)]
pub struct Report {
    pub total: Totals,
    pub tool_calls: u64,
    pub days: BTreeMap<String, Totals>,
    pub models: BTreeMap<String, Totals>,
    /// By folder; shown by its last name in the terminal and by a short mark in an export.
    pub projects: BTreeMap<String, Totals>,
    /// Each (day, model, project mark) apart, for the CSV.
    pub rows: BTreeMap<(String, String, String), Totals>,
}

pub fn day_of(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms).map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default()
}

/// A project's short mark: eight hex digits of its folder's hash, the same each time, saying nothing of the path.
pub fn project_mark(folder: &str) -> String {
    let d = Sha256::digest(folder.as_bytes());
    d.iter().take(4).map(|b| format!("{b:02x}")).collect()
}

/// A model's name as the stats keep it. A model served from a file may be named by its path: only the file's name
/// is kept, so no folder of the person's is in an export.
pub fn model_name(name: &str) -> String {
    let b = name.as_bytes();
    let drive = b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\');
    let pathlike = name.starts_with(['/', '~', '.', '\\']) || name.contains('\\') || drive;
    if !pathlike {
        return name.to_string();
    }
    name.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or("model").to_string()
}

pub fn report(turns: &[TurnUsage], tool_calls: u64) -> Report {
    let mut r = Report { tool_calls, ..Report::default() };
    for t in turns {
        let model = model_name(t.usage["model"].as_str().filter(|m| !m.is_empty()).unwrap_or(&t.model));
        let day = day_of(t.at);
        r.total.add(&t.usage);
        r.days.entry(day.clone()).or_default().add(&t.usage);
        r.models.entry(model.clone()).or_default().add(&t.usage);
        r.projects.entry(t.folder.clone()).or_default().add(&t.usage);
        r.rows.entry((day, model, project_mark(&t.folder))).or_default().add(&t.usage);
    }
    r
}

/// How far back `--since` goes: "7d", "12h", "2w", or a day "2026-12-01" (UTC). Milliseconds since the epoch.
pub fn parse_since(text: &str, now_ms: i64) -> anyhow::Result<i64> {
    let t = text.trim();
    if let Ok(day) = chrono::NaiveDate::parse_from_str(t, "%Y-%m-%d") {
        let start = day.and_hms_opt(0, 0, 0).context("a day")?;
        return Ok(start.and_utc().timestamp_millis());
    }
    let split = t.len().saturating_sub(1);
    let (n, unit) = t.split_at(split);
    let n: i64 = n.parse().with_context(|| format!("--since takes 7d, 12h, 2w or a day (2026-12-01), not \"{t}\""))?;
    let unit_ms: i64 = match unit {
        "h" => 3_600_000,
        "d" => 86_400_000,
        "w" => 7 * 86_400_000,
        _ => bail!("--since takes 7d, 12h, 2w or a day (2026-12-01), not \"{t}\""),
    };
    Ok(now_ms - n.max(0) * unit_ms)
}

fn short_time(ms: u64) -> String {
    if ms >= 10_000 { crate::run::took_words(ms) } else { format!("{:.1} s", ms as f64 / 1000.0) }
}

fn rate_words(r: f64) -> String {
    if r < 9.95 { format!("{r:.1} tok/s") } else { format!("{} tok/s", r.round()) }
}

fn tok(n: u64) -> String {
    crate::ui::thousands(n)
}

/// One group as a line: "12 turns · 4 min 5 s (work 3 min 50 s) · 41 tok/s …".
fn line(t: &Totals) -> String {
    let mut parts = vec![format!("{} {}", t.turns, if t.turns == 1 { "turn" } else { "turns" })];
    if t.ms > 0 {
        let wait =
            if t.wait_ms > 0 { format!(" (work {})", crate::run::took_words(t.work_ms())) } else { String::new() };
        parts.push(format!("{}{wait}", crate::run::took_words(t.ms)));
    }
    if let Some(r) = t.tokens_per_second() {
        parts.push(rate_words(r));
    }
    parts.push(format!("{} in · {} out", tok(t.prompt), tok(t.completion)));
    parts.extend(t.cost_words());
    parts.join(" · ")
}

/// The terminal's text: the totals, then the speed, then by day, model and project.
pub fn render_text(r: &Report, projects: bool) -> String {
    if r.total.turns == 0 {
        return "No turns kept in that time.".into();
    }
    let t = &r.total;
    let mut out = vec![line(t)];
    if t.ms > 0 {
        let mut time = format!("Time: {} in all", crate::run::took_words(t.ms));
        if t.wait_ms > 0 {
            time.push_str(&format!(
                " · work {} · waiting for you {}",
                crate::run::took_words(t.work_ms()),
                crate::run::took_words(t.wait_ms)
            ));
        }
        if t.tools_ms > 0 {
            time.push_str(&format!(" · tools {}", crate::run::took_words(t.tools_ms)));
        }
        out.push(time);
    }
    let mut tokens = format!("Tokens: {} in", tok(t.prompt));
    if let Some(p) = t.cached_share() {
        tokens.push_str(&format!(" ({p}% cached)"));
    }
    tokens.push_str(&format!(" · {} out", tok(t.completion)));
    if let Some(p) = t.thinking_share() {
        tokens.push_str(&format!(" ({p}% of it thinking)"));
    }
    out.push(tokens);
    if let Some(r) = t.tokens_per_second() {
        let mut speed = format!("Speed: {}", rate_words(r));
        if let (Some(m), Some(p)) = (t.rate_median(), t.rate_p95()) {
            speed.push_str(&format!(" · median {} · p95 {}", rate_words(m), rate_words(p)));
        }
        if let Some(f) = t.first_token_ms() {
            speed.push_str(&format!(" · first token {} on average", short_time(f)));
        }
        if t.think_ms > 0 {
            speed.push_str(&format!(" · thinking {}", short_time(t.think_ms)));
        }
        out.push(speed);
    } else {
        out.push("Speed: not measured (turns from before 2.0 carry none).".into());
    }
    out.push(format!("Tool calls: {}", r.tool_calls));
    let section = |out: &mut Vec<String>, title: &str, items: Vec<(String, &Totals)>| {
        if items.len() > 1 {
            out.push(String::new());
            out.push(format!("{title}:"));
            out.extend(items.into_iter().map(|(k, t)| format!("  {k}: {}", line(t))));
        }
    };
    section(&mut out, "By day (UTC)", r.days.iter().map(|(k, t)| (k.clone(), t)).collect());
    section(&mut out, "By model", r.models.iter().map(|(k, t)| (k.clone(), t)).collect());
    if projects {
        let name = |f: &str| {
            std::path::Path::new(f).file_name().map_or_else(|| f.to_string(), |n| n.to_string_lossy().into_owned())
        };
        section(&mut out, "By project", r.projects.iter().map(|(k, t)| (name(k), t)).collect());
    }
    out.join("\n")
}

/// The JSON export's version: it changes only when a key is renamed or taken away (a key added does not change it).
pub const EXPORT_VERSION: u32 = 1;

/// The JSON export: numbers, days, models and project marks only.
pub fn render_json(r: &Report) -> String {
    let group = |m: &BTreeMap<String, Totals>, key: &str| -> Vec<Value> {
        m.iter()
            .map(|(k, t)| {
                let mut v = t.to_json();
                v[key] = json!(k);
                v
            })
            .collect()
    };
    let projects: Vec<Value> = r
        .projects
        .iter()
        .map(|(k, t)| {
            let mut v = t.to_json();
            v["project"] = json!(project_mark(k));
            v
        })
        .collect();
    let v = json!({
        "version": EXPORT_VERSION, "total": r.total.to_json(), "tool_calls": r.tool_calls,
        "by_day": group(&r.days, "day"), "by_model": group(&r.models, "model"), "by_project": projects,
    });
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

/// The CSV export: a row for each day, model and project mark.
pub fn render_csv(r: &Report) -> String {
    let mut out = String::from(
        "day,model,project,turns,ms,work_ms,wait_ms,tools_ms,prompt,cached,completion,cost,first_token_ms,gen_ms,gen_tokens,tok_s,think_ms,think_tokens,measured_turns,tok_s_median,tok_s_p95,retries\n",
    );
    let cell = |v: Option<String>| v.unwrap_or_default();
    for ((day, model, project), t) in &r.rows {
        let model = if model.contains([',', '"', '\n']) {
            format!("\"{}\"", model.replace('"', "\"\""))
        } else {
            model.clone()
        };
        out.push_str(&format!(
            "{day},{model},{project},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}\n",
            t.turns,
            t.ms,
            t.work_ms(),
            t.wait_ms,
            t.tools_ms,
            t.prompt,
            t.cached,
            t.completion,
            cell(t.cost.map(|c| c.to_string())),
            cell(t.first_token_ms().map(|v| v.to_string())),
            t.gen_ms,
            t.gen_tokens,
            cell(t.tokens_per_second().map(|v| format!("{v:.1}"))),
            t.think_ms,
            t.think_tokens,
            t.measured,
            cell(t.rate_median().map(|v| format!("{v:.1}"))),
            cell(t.rate_p95().map(|v| format!("{v:.1}"))),
            t.retries
        ));
    }
    out
}

#[derive(Debug, Default, PartialEq)]
pub struct Args {
    pub project: Option<String>,
    pub since: Option<String>,
    pub json: bool,
    pub csv: bool,
}

pub fn parse_args(args: &[String]) -> anyhow::Result<Args> {
    let mut a = Args::default();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--json" => a.json = true,
            "--csv" => a.csv = true,
            "--project" => a.project = Some(it.next().context("--project takes a folder")?.clone()),
            "--since" => a.since = Some(it.next().context("--since takes 7d, 12h, 2w or a day")?.clone()),
            other => bail!("stats takes --project DIR, --since 7d and --json or --csv, not \"{other}\""),
        }
    }
    if a.json && a.csv {
        bail!("--json and --csv are two ways to say it: give one");
    }
    Ok(a)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(crate) fn folder_key(dir: &str) -> String {
    std::fs::canonicalize(dir).map_or_else(|_| dir.to_string(), |p| p.display().to_string())
}

/// `code-arena stats [--project DIR] [--since 7d] [--json|--csv]`.
pub fn command(app: &crate::app::App, args: &[String]) -> anyhow::Result<i32> {
    let a = parse_args(args)?;
    let filter = StatsFilter {
        folder: a.project.as_deref().map(folder_key),
        session: None,
        since: a.since.as_deref().map(|s| parse_since(s, now_ms())).transpose()?,
    };
    let store = crate::session::open_store(app)?;
    let r = gather(&store, &filter)?;
    let text = if a.json {
        render_json(&r)
    } else if a.csv {
        render_csv(&r)
    } else {
        render_text(&r, filter.folder.is_none())
    };
    println!("{}", text.trim_end());
    Ok(0)
}

pub fn gather(store: &Store, filter: &StatsFilter) -> anyhow::Result<Report> {
    Ok(report(&store.turn_usages(filter)?, store.tool_calls(filter)?))
}

/// `/stats` in the chat: this session's totals.
pub fn session_text(store: &Store, session: &str) -> String {
    let filter = StatsFilter { session: Some(session.to_string()), ..StatsFilter::default() };
    match gather(store, &filter) {
        Ok(r) => render_text(&r, false),
        Err(e) => format!("The session's stats could not be read: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(folder: &str, at: i64, usage: Value) -> TurnUsage {
        TurnUsage { session: "s".into(), folder: folder.into(), model: "qwen".into(), at, usage }
    }

    const DAY: i64 = 86_400_000;

    #[test]
    fn totals_add_what_turns_said_and_leave_out_what_they_did_not() {
        let mut t = Totals::default();
        t.add(
            &json!({"ms": 12_000, "wait_ms": 2_000, "tools_ms": 3_000, "prompt": 1000, "cached": 750, "completion": 400,
                      "gen_ms": 8_000, "gen_tokens": 400, "first_ms": 800, "tok_s": 50.0, "think_tokens": 100}),
        );
        t.add(&json!({"ms": 5_000, "prompt": 10, "completion": 5}));
        assert_eq!((t.turns, t.ms, t.work_ms(), t.measured), (2, 17_000, 15_000, 1));
        assert_eq!(t.tokens_per_second(), Some(50.0));
        assert_eq!((t.first_token_ms(), t.cached_share(), t.thinking_share()), (Some(800), Some(74), Some(24)));
        assert_eq!(t.cost, None);
        assert_eq!(Totals::default().tokens_per_second(), None);
    }

    #[test]
    fn rates_have_a_median_and_a_p95_by_nearest_rank() {
        let mut t = Totals::default();
        for r in [10.0, 20.0, 30.0, 40.0, 100.0] {
            t.add(&json!({"gen_ms": 1000, "gen_tokens": 1, "tok_s": r}));
        }
        assert_eq!((t.rate_median(), t.rate_p95()), (Some(30.0), Some(100.0)));
        assert_eq!(Totals::default().rate_median(), None);
        let mut calc = Totals::default();
        calc.add(&json!({"gen_ms": 2000, "gen_tokens": 80}));
        assert_eq!(calc.rate_median(), Some(40.0), "worked out from the generation when tok_s is not kept");
    }

    #[test]
    fn since_takes_hours_days_weeks_or_a_day_and_refuses_the_rest() {
        let now = 10 * DAY;
        assert_eq!(parse_since("7d", now).expect("d"), 3 * DAY);
        assert_eq!(parse_since("12h", now).expect("h"), now - 12 * 3_600_000);
        assert_eq!(parse_since("1w", now).expect("w"), 3 * DAY);
        assert_eq!(parse_since("1970-01-03", now).expect("day"), 2 * DAY);
        assert!(parse_since("soon", now).is_err() && parse_since("7x", now).is_err() && parse_since("", now).is_err());
    }

    #[test]
    fn arguments_are_checked() {
        let own = |v: &[&str]| v.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(
            parse_args(&own(&["--project", "/w", "--since", "7d", "--json"])).expect("args"),
            Args { project: Some("/w".into()), since: Some("7d".into()), json: true, csv: false }
        );
        assert!(parse_args(&own(&["--json", "--csv"])).is_err());
        assert!(parse_args(&own(&["--project"])).is_err());
        assert!(parse_args(&own(&["--all"])).is_err());
    }

    fn sample() -> Report {
        report(
            &[
                turn(
                    "/home/me/secret-project",
                    DAY,
                    json!({"ms": 10_000, "prompt": 100, "completion": 40, "model": "qwen",
                      "gen_ms": 4_000, "gen_tokens": 40, "tok_s": 10.0, "first_ms": 500}),
                ),
                turn("/home/me/other", 2 * DAY, json!({"ms": 3_000, "prompt": 5, "completion": 2, "model": "glm"})),
            ],
            7,
        )
    }

    #[test]
    fn a_report_groups_by_day_model_and_project() {
        let r = sample();
        assert_eq!((r.total.turns, r.tool_calls, r.days.len(), r.models.len(), r.projects.len()), (2, 7, 2, 2, 2));
        assert_eq!(r.days["1970-01-02"].turns, 1);
        assert_eq!(r.models["glm"].prompt, 5);
    }

    #[test]
    fn the_text_has_golden_lines_and_says_when_nothing_was_measured() {
        let text = render_text(&sample(), true);
        let first = text.lines().next().expect("a line");
        assert_eq!(first, "2 turns · 13 s · 10 tok/s · 105 in · 42 out");
        assert!(
            text.contains("Speed: 10 tok/s · median 10 tok/s · p95 10 tok/s · first token 0.5 s on average"),
            "{text}"
        );
        assert!(text.contains("By project:") && text.contains("  secret-project: 1 turn"), "{text}");
        assert_eq!(render_text(&report(&[], 0), true), "No turns kept in that time.");
        let old = report(&[turn("/w", DAY, json!({"ms": 1000, "prompt": 1, "completion": 1}))], 0);
        assert!(render_text(&old, false).contains("Speed: not measured"));
    }

    #[test]
    fn an_export_holds_numbers_and_marks_but_no_path() {
        let r = sample();
        let json = render_json(&r);
        let csv = render_csv(&r);
        for text in [&json, &csv] {
            assert!(!text.contains("secret-project") && !text.contains("/home/me"), "{text}");
        }
        let v: Value = serde_json::from_str(&json).expect("json");
        assert_eq!((v["total"]["turns"].as_u64(), v["tool_calls"].as_u64()), (Some(2), Some(7)));
        assert_eq!(v["by_project"][0]["project"].as_str().map(str::len), Some(8));
        let rows: Vec<&str> = csv.lines().collect();
        assert_eq!(rows.len(), 3);
        assert!(rows[0].starts_with("day,model,project,turns"), "{csv}");
        assert!(rows.iter().any(|l| l.starts_with("1970-01-02,qwen,") && l.contains(",10.0,")), "{csv}");
        assert_eq!(project_mark("/w"), project_mark("/w"));
        assert_ne!(project_mark("/w"), project_mark("/x"));
    }

    #[test]
    fn a_turn_with_no_kept_speed_is_given_none_for_a_generation_too_short_to_say_one() {
        let mut t = Totals::default();
        t.add(&json!({"gen_ms": 5, "gen_tokens": 50}));
        assert_eq!((t.rate_median(), t.rate_p95(), t.tokens_per_second()), (None, None, None));
        t.add(&json!({"gen_ms": 0, "gen_tokens": 50}));
        t.add(&json!({"gen_ms": 1000, "gen_tokens": 0}));
        t.add(&json!({"gen_ms": 1000, "gen_tokens": 10, "tok_s": f64::NAN}));
        assert_eq!(t.rate_median(), Some(10.0));
        assert_eq!((t.measured, t.turns), (4, 4));
    }

    #[test]
    fn a_model_named_by_a_path_is_kept_by_its_file_name_and_a_vendors_name_as_it_is() {
        for (given, kept) in [
            ("qwen/qwen3-coder", "qwen/qwen3-coder"),
            ("deepseek-r1:7b", "deepseek-r1:7b"),
            ("/home/me/models/llama.gguf", "llama.gguf"),
            ("~/models/llama.gguf", "llama.gguf"),
            ("./llama.gguf", "llama.gguf"),
            ("C:\\Users\\me\\llama.gguf", "llama.gguf"),
            ("C:/Users/me/llama.gguf", "llama.gguf"),
            ("/", "model"),
        ] {
            assert_eq!(model_name(given), kept, "{given}");
        }
        let r = report(&[turn("/w", DAY, json!({"ms": 1, "model": "/home/me/private/x.gguf"}))], 0);
        assert!(!render_json(&r).contains("/home/me") && !render_csv(&r).contains("private"));
    }

    #[test]
    fn costs_are_summed_without_a_floats_errors_and_never_across_two_currencies() {
        let mut t = Totals::default();
        for c in [0.1, 0.2] {
            t.add(&json!({"cost": c, "currency": "EUR"}));
        }
        // A turn whose cost is not known takes nothing from what is.
        t.add(&json!({"prompt": 5}));
        assert_eq!((&t.to_json()["cost"], &t.to_json()["currency"]), (&json!(0.3), &json!("EUR")));
        // Nor is the sum said as if it were all of them.
        assert_eq!(t.cost_words().as_deref(), Some("0.30 EUR for 2 of 3 turns"));
        t.add(&json!({"cost": 0.05, "currency": "EUR", "cost_approx": true}));
        assert_eq!(t.cost_words().as_deref(), Some("about 0.35 EUR for 3 of 4 turns"));
        for currency in ["$", "EUR"] {
            t.add(&json!({"cost": 1, "currency": currency}));
            assert_eq!((t.cost, t.to_json().get("currency")), (None, None), "two currencies have no sum");
        }
        // No label is the label there is without one.
        let mut t = Totals::default();
        t.add(&json!({"cost": 1}));
        t.add(&json!({"cost": 1, "currency": "$"}));
        assert_eq!(t.cost_words().as_deref(), Some("$2.00"));
    }

    #[test]
    fn the_exports_have_a_fixed_set_of_keys_and_columns() {
        let r = sample();
        let v: Value = serde_json::from_str(&render_json(&r)).expect("json");
        let keys = |v: &Value| {
            let mut k = v.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
            k.sort_unstable();
            k
        };
        assert_eq!(keys(&v), ["by_day", "by_model", "by_project", "tool_calls", "total", "version"]);
        assert_eq!(v["version"], EXPORT_VERSION);
        let want = [
            "cached",
            "completion",
            "cost",
            "first_token_ms",
            "gen_ms",
            "gen_tokens",
            "measured_turns",
            "ms",
            "prompt",
            "retries",
            "think_ms",
            "think_tokens",
            "thinking_percent",
            "tok_s",
            "tok_s_median",
            "tok_s_p95",
            "tools_ms",
            "turns",
            "wait_ms",
            "work_ms",
        ];
        assert_eq!(keys(&v["total"]), want);
        let mut group = want.to_vec();
        group.push("day");
        group.sort_unstable();
        assert_eq!(keys(&v["by_day"][0]), group);
        let csv = render_csv(&r);
        assert_eq!(
            csv.lines().next(),
            Some(
                "day,model,project,turns,ms,work_ms,wait_ms,tools_ms,prompt,cached,completion,cost,first_token_ms,gen_ms,gen_tokens,tok_s,think_ms,think_tokens,measured_turns,tok_s_median,tok_s_p95,retries"
            )
        );
        let width = csv.lines().next().map_or(0, |h| h.split(',').count());
        assert!(csv.lines().all(|l| l.split(',').count() == width), "{csv}");
        // A day with a first row measured: golden cells.
        assert!(
            csv.lines().any(|l| l
                == "1970-01-02,qwen,{MARK},1,10000,10000,0,0,100,0,40,,500,4000,40,10.0,0,0,1,10.0,10.0,0"
                    .replace("{MARK}", &project_mark("/home/me/secret-project"))),
            "{csv}"
        );
    }

    #[test]
    fn the_chat_reads_one_sessions_turns_from_the_store() {
        let s = Store::in_memory().expect("store");
        let id = s.create("/w", "m", "ask").expect("create");
        let r = s.append(&id, &ca_llm::Message::user("q"), true).expect("user");
        s.append(&id, &ca_llm::Message::assistant("a"), false).expect("assistant");
        s.set_usage(&id, r, &json!({"ms": 4000, "prompt": 9, "completion": 3})).expect("usage");
        let said = session_text(&s, &id);
        assert!(said.starts_with("1 turn · 4 s · 9 in · 3 out"), "{said}");
        assert_eq!(session_text(&s, "nothing"), "No turns kept in that time.");
    }
}

//! Tests of what 2.0's second part added to schedules: triggers, the actions after a run, run results as data, plain
//! words as timings, and the cases they must hold in (daylight saving, the Gregorian calendar, policies, a stopped run
//! in each state, files from before). Runs are driven with a fake `code-arena` that says what a real `-p` says.

use std::path::{Path, PathBuf};

use super::*;

/// A schedule `n` of `every` seconds in `folder`, added at `added`.
fn sched(folder: &Path, every: u64, added: i64) -> Schedule {
    Schedule {
        name: "n".into(),
        prompt: "p".into(),
        folder: folder.into(),
        every,
        at: None,
        cron: None,
        mode: "plan".into(),
        model: None,
        added,
        off: false,
        ext: Ext::default(),
        last: None,
    }
}

fn with(mut s: Schedule, f: impl FnOnce(&mut Ext)) -> Schedule {
    f(&mut s.ext);
    s
}

/// A `code-arena` that runs `body` (a shell script; `$2` is the folder it is run in) and says what `-p` says.
#[cfg(unix)]
fn fake(at: &Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let exe = at.join("fake-code-arena");
    let script = format!("#!/bin/sh\necho '{{\"type\": \"start\", \"session\": \"s1\"}}'\n{body}\n");
    std::fs::write(&exe, script).expect("write");
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).expect("mode");
    exe
}

const ANSWERS: &str = r###"printf '%s\n' '{"type": "result", "result": "## Two files need a fix\nmore", "is_error": false, "session": "s1", "usage": {"input_tokens": 1200, "cached_tokens": 200, "output_tokens": 300}, "duration_ms": 4000, "exit_reason": "completed"}'"###;

fn git_init(dir: &Path) -> bool {
    std::process::Command::new("git").arg("-C").arg(dir).args(["init", "-q"]).output().is_ok_and(|o| o.status.success())
}

// ---- triggers -------------------------------------------------------------------------------------------------

/// A schedule with only the signal trigger, kept in `config`, its baseline looked at already.
fn signalled(config: &Path, folder: &Path, f: impl FnOnce(&mut Schedule) -> Option<Run>) -> Schedule {
    let mut x = with(sched(folder, 0, now() - 100), |e| e.triggers = vec!["signal".into()]);
    let last = f(&mut x);
    save(config, std::slice::from_ref(&x)).expect("save");
    let _ = std::fs::remove_dir_all(runs_folder(config, "n"));
    if let Some(r) = last {
        std::fs::create_dir_all(runs_folder(config, "n")).expect("dir");
        record(&runs_folder(config, "n"), &r).expect("record");
    }
    let x = load(config).expect("load").remove(0);
    assert_eq!(triggers::met(config, &x, now()), None, "the first look records and meets nothing");
    x
}

#[test]
fn a_schedule_without_a_time_has_none_and_is_never_due_by_time() {
    let dir = tempfile::tempdir().expect("dir");
    let x = with(sched(dir.path(), 0, 1000), |e| e.triggers = vec!["signal".into()]);
    assert_eq!(x.next(), i64::MAX);
    assert!(!x.due(i64::MAX / 2));
    assert_eq!(x.timing(), "on triggers");
    assert!(x.line().contains("waits for a trigger") && x.line().contains("on signal"), "{}", x.line());
    // It is refused without a trigger, and with a time of day.
    let none = New {
        name: "n".into(),
        prompt: "p".into(),
        folder: dir.path().into(),
        every: 0,
        at: None,
        cron: None,
        mode: String::new(),
        model: None,
        ext: None,
    };
    assert!(checked(&[], New { ..none }, false).is_err(), "no time and no trigger");
    let with_trigger = |at: Option<&str>| New {
        name: "n".into(),
        prompt: "p".into(),
        folder: dir.path().into(),
        every: 0,
        at: at.map(str::to_string),
        cron: None,
        mode: String::new(),
        model: None,
        ext: Some(Ext { triggers: vec!["signal".into()], ..Ext::default() }),
    };
    assert_eq!(checked(&[], with_trigger(None), false).expect("trigger only").every, 0);
    assert!(checked(&[], with_trigger(Some("09:00")), false).is_err(), "a time of day needs an interval");
}

#[test]
fn which_states_let_a_trigger_start_a_run() {
    let (config, dir) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("dir"));
    let t = now();
    // (what is changed in the schedule, whether a signal then starts a run)
    type Change = Box<dyn Fn(&mut Schedule) -> Option<Run>>;
    let running = move |id: &str| Run { runner: Proc::of(std::process::id()), ..sample_run(id, t - 5) };
    let cases: Vec<(&str, Change, bool)> = vec![
        ("on", Box::new(|_| None), true),
        (
            "off",
            Box::new(|s| {
                s.off = true;
                None
            }),
            false,
        ),
        (
            "waits for its confirmation",
            Box::new(move |s| {
                s.ext.dry_first = true;
                Some(Run { dry: true, outcome: Outcome::Ok, ended: Some(t - 5), ..sample_run("d", t - 10) })
            }),
            false,
        ),
        (
            "a policy of a newer program",
            Box::new(|s| {
                s.ext.overlap = Overlap::Unknown;
                None
            }),
            false,
        ),
        ("running, skipping", Box::new(move |_| Some(running("r"))), false),
        (
            "running, queueing",
            Box::new(move |s| {
                s.ext.overlap = Overlap::Queue;
                Some(running("r"))
            }),
            true,
        ),
        (
            "not running, the last run failed",
            Box::new(move |_| {
                Some(Run { outcome: Outcome::Failed { code: Some(1) }, ended: Some(t - 5), ..sample_run("f", t - 9) })
            }),
            true,
        ),
    ];
    for (what, change, starts) in cases {
        let x = signalled(config.path(), dir.path(), |s| change(s));
        triggers::signal(config.path(), "n").expect("signal");
        let how = look(config.path(), &x, t);
        assert_eq!(how.is_some(), starts, "{what}: {how:?}");
        if starts {
            assert!(matches!(how, Some(When::Triggered(_))), "{what}");
        }
        triggers::forget(config.path(), "n");
    }
    // Its time wins when both: due by time is Due.
    let x = Schedule { every: 3600, ..signalled(config.path(), dir.path(), |_| None) };
    assert!(matches!(look(config.path(), &x, now() + 7200), Some(When::Due)));
}

fn sample_run(id: &str, started: i64) -> Run {
    Run {
        id: id.into(),
        runner: Proc { pid: u32::MAX, start: None },
        pid: None,
        started,
        ended: None,
        outcome: Outcome::Running,
        session: None,
        log: PathBuf::from("/nowhere.log"),
        question: None,
        mode: None,
        folder: None,
        calls: vec![],
        taken_up: None,
        attempt: None,
        dry: false,
        stats: None,
        acted: vec![],
        tools: vec![],
        answer: None,
        cut: false,
    }
}

#[cfg(unix)]
#[test]
fn a_signal_starts_one_run_and_is_spent_by_it_and_what_the_run_changes_is_no_trigger() {
    let (config, dir, bin) =
        (tempfile::tempdir().expect("c"), tempfile::tempdir().expect("d"), tempfile::tempdir().expect("b"));
    // Its run writes a file inside the glob it watches.
    let exe = fake(bin.path(), &format!("echo again >> \"$2/out.txt\"\n{ANSWERS}"));
    let mut x = sched(dir.path(), 0, now() - 100);
    x.ext.triggers = vec!["signal".into(), "files:*.txt".into()];
    save(config.path(), &[x.clone()]).expect("save");
    let x = load(config.path()).expect("load").remove(0);
    assert!(look(config.path(), &x, now()).is_none(), "the first look");
    // Nothing is met, so no run is made by a look.
    assert!(run(config.path(), &exe, "n", When::Triggered("test".into()), || {}).expect("run").is_none());
    signal(config.path(), "n").expect("signal");
    let how = look(config.path(), &x, now()).expect("met");
    let r = run(config.path(), &exe, "n", how, || {}).expect("run").expect("a run was made");
    assert_eq!(r.outcome, Outcome::Ok);
    assert!(dir.path().join("out.txt").exists(), "the run wrote its file");
    // The signal is spent, and the file its run wrote does not start another run.
    let x = load(config.path()).expect("load").remove(0);
    assert_eq!(look(config.path(), &x, now() + 600), None);
    assert_eq!(runs(config.path(), "n").len(), 1);
    // The signal's `trigger` command refuses a schedule that has no `signal` trigger.
    let plain = with(sched(dir.path(), 0, 5), |e| e.triggers = vec!["git:tag".into()]);
    save(config.path(), &[plain]).expect("save");
    assert!(signal(config.path(), "n").expect_err("refused").to_string().contains("no `signal` trigger"));
}

#[cfg(unix)]
#[test]
fn a_file_a_commit_and_another_schedules_end_each_start_a_run_once_met() {
    let (config, dir, bin) =
        (tempfile::tempdir().expect("c"), tempfile::tempdir().expect("d"), tempfile::tempdir().expect("b"));
    if !git_init(dir.path()) {
        return;
    }
    let exe = fake(bin.path(), ANSWERS);
    let mut a = sched(dir.path(), 0, now() - 100);
    a.name = "a".into();
    a.ext.triggers = vec!["files:src/*.rs".into(), "git:commit".into()];
    let mut b = sched(dir.path(), 0, now() - 100);
    b.name = "b".into();
    b.ext.triggers = vec!["after:a".into()];
    save(config.path(), &[a, b]).expect("save");
    let all = load(config.path()).expect("load");
    std::fs::create_dir_all(dir.path().join("src")).expect("src");
    std::fs::write(dir.path().join("src/x.rs"), "1").expect("file");
    // The first look of each only records.
    assert!(all.iter().all(|s| look(config.path(), s, now()).is_none()));
    // A file in the glob changed, left alone for longer than the quiet time.
    std::fs::write(dir.path().join("src/x.rs"), "22").expect("file");
    // Left alone for a minute (a save is not looked at half written).
    std::fs::File::options()
        .write(true)
        .open(dir.path().join("src/x.rs"))
        .and_then(|f| f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(60)))
        .expect("old");
    let later = now();
    let a = &all[0];
    let how = look(config.path(), a, later).expect("a file changed");
    let When::Triggered(why) = &how else { panic!("{how:?}") };
    assert!(why.contains("src/*.rs"), "{why}");
    assert!(run(config.path(), &exe, "a", how, || {}).expect("run").is_some());
    // `b` follows `a`'s end.
    let b = &load(config.path()).expect("load")[1];
    assert!(look(config.path(), b, later).is_some(), "a ended a run");
    assert!(run(config.path(), &exe, "b", look(config.path(), b, later).expect("met"), || {}).expect("run").is_some());
    // Both are spent.
    let all = load(config.path()).expect("load");
    assert!(all.iter().all(|s| look(config.path(), s, later).is_none()), "nothing more is met");
    // Refused: a follows b follows a.
    let again = New {
        name: "a".into(),
        prompt: "p".into(),
        folder: dir.path().into(),
        every: 0,
        at: None,
        cron: None,
        mode: String::new(),
        model: None,
        ext: Some(Ext { triggers: vec!["after:b".into()], ..Ext::default() }),
    };
    let why = checked(&all, again, true).expect_err("a loop").to_string();
    assert!(why.contains("start itself"), "{why}");
}

#[test]
fn a_trigger_met_is_still_held_back_by_a_condition_and_says_why() {
    let (config, dir) = (tempfile::tempdir().expect("c"), tempfile::tempdir().expect("d"));
    let bin = tempfile::tempdir().expect("b");
    #[cfg(unix)]
    {
        let exe = fake(bin.path(), ANSWERS);
        let x = signalled(config.path(), dir.path(), |s| {
            s.ext.guard = Some("exit 1".into());
            None
        });
        triggers::signal(config.path(), "n").expect("signal");
        let how = look(config.path(), &x, now()).expect("met");
        assert!(run(config.path(), &exe, "n", how, || {}).expect("run").is_none());
        let x = load(config.path()).expect("load").remove(0);
        assert!(x.ext.skipped.as_ref().is_some_and(|k| k.why.contains("code 1")), "{:?}", x.ext.skipped);
        assert_eq!(runs(config.path(), "n").len(), 0);
        // The event is spent: it does not come again and again every look.
        assert_eq!(look(config.path(), &x, now()), None);
    }
}

// ---- actions and results --------------------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn a_run_records_what_it_came_to_and_its_actions_follow_it() {
    let (config, dir, bin) =
        (tempfile::tempdir().expect("c"), tempfile::tempdir().expect("d"), tempfile::tempdir().expect("b"));
    let git = git_init(dir.path());
    let exe = fake(bin.path(), &format!("echo new > \"$2/made.txt\"\n{ANSWERS}"));
    let mut x = sched(dir.path(), 3600, now() - 9000);
    x.ext.actions = vec![
        actions::Action::parse("success:write:notes/answer.md").expect("a"),
        actions::Action::parse("failure:write:never.md").expect("b"),
        actions::Action::parse("always:webhook:https://hooks.example.com/x").expect("c"),
        actions::Action::parse("success:run:other").expect("d"),
    ];
    let mut other = sched(dir.path(), 3600, now() - 9000);
    other.name = "other".into();
    save(config.path(), &[x, other]).expect("save");
    let r = run(config.path(), &exe, "n", When::Now, || {}).expect("run").expect("run made");
    assert_eq!(r.outcome, Outcome::Ok);
    let st = r.stats.clone().expect("stats");
    assert_eq!((st.prompt, st.cached, st.completion, st.took_ms), (1200, 200, 300, Some(4000)));
    assert_eq!(st.summary, "Two files need a fix");
    if git {
        assert_eq!(st.files, Some(1), "made.txt");
    }
    // The answer was written; the failure's action did not run; the webhook's host would be asked about.
    assert_eq!(
        std::fs::read_to_string(dir.path().join("notes/answer.md")).expect("answer"),
        "## Two files need a fix\nmore"
    );
    assert!(!dir.path().join("never.md").exists());
    assert_eq!(r.acted.len(), 3, "{:?}", r.acted);
    assert!(r.acted[0].contains("wrote notes/answer.md"), "{:?}", r.acted);
    assert!(
        r.acted[1].contains("not done") && r.acted[1].contains("web_fetch(domain:hooks.example.com)"),
        "{:?}",
        r.acted
    );
    assert!(r.acted[2].contains("ran other: ok"), "{:?}", r.acted);
    // Both are in the records and the log, and `other` ran as a run of its own.
    let kept = runs(config.path(), "n");
    assert_eq!(kept[0].stats, r.stats);
    assert_eq!(kept[0].acted, r.acted);
    assert!(std::fs::read_to_string(&r.log).expect("log").contains("After the run"));
    assert_eq!(runs(config.path(), "other").len(), 1);
    // The record does not keep the answer; the history says the run and its line.
    assert!(
        !std::fs::read_to_string(runs_folder(config.path(), "n").join(format!("{}.json", r.id)))
            .expect("record")
            .contains("more")
    );
    let text = history::render("n", &kept, now());
    assert!(
        text.contains("1200 in, 300 out")
            && text.contains("\"Two files need a fix\"")
            && text.contains("then: success:write"),
        "{text}"
    );
}

#[cfg(unix)]
#[test]
fn a_dry_run_a_stopped_run_and_a_failure_without_an_action_for_it_do_nothing_after_and_a_chain_stops() {
    let (config, dir, bin) =
        (tempfile::tempdir().expect("c"), tempfile::tempdir().expect("d"), tempfile::tempdir().expect("b"));
    let exe = fake(bin.path(), ANSWERS);
    let mut x = sched(dir.path(), 3600, now() - 9000);
    x.ext.dry_first = true;
    x.ext.actions = vec![actions::Action::parse("always:write:out.md").expect("a")];
    save(config.path(), &[x]).expect("save");
    let r = run(config.path(), &exe, "n", When::Now, || {}).expect("run").expect("made");
    assert!(r.dry && r.acted.is_empty() && !dir.path().join("out.md").exists(), "a dry run starts no action");
    // A chain: a runs b, b runs c, c runs d, d runs e: stopped at the depth, said in the run that could not.
    let names = ["a", "b", "c", "d", "e"];
    let all: Vec<Schedule> = names
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let mut s = sched(dir.path(), 3600, now() - 9000);
            s.name = (*n).into();
            if let Some(next) = names.get(i + 1) {
                s.ext.actions = vec![actions::Action::parse(&format!("success:run:{next}")).expect("act")];
            }
            s
        })
        .collect();
    save(config.path(), &all).expect("save");
    let r = run(config.path(), &exe, "a", When::Now, || {}).expect("run").expect("made");
    assert!(r.acted[0].contains("ran b"), "{:?}", r.acted);
    let last_run = |n: &str| runs(config.path(), n).into_iter().next();
    assert!(last_run("d").is_some(), "the third schedule after the first ran");
    assert!(last_run("e").is_none(), "the fourth did not");
    assert!(last_run("d").expect("d").acted[0].contains("chain stops"), "{:?}", last_run("d").map(|r| r.acted));
}

#[cfg(unix)]
#[test]
fn a_failing_run_says_its_last_line_and_runs_its_failure_actions_only() {
    let (config, dir, bin) =
        (tempfile::tempdir().expect("c"), tempfile::tempdir().expect("d"), tempfile::tempdir().expect("b"));
    let exe = fake(bin.path(), "echo 'the model could not be reached' >&2\nexit 7");
    let mut x = sched(dir.path(), 3600, now() - 9000);
    x.ext.actions = vec![
        actions::Action::parse("success:write:ok.md").expect("a"),
        actions::Action::parse("failure:write:bad.md").expect("b"),
    ];
    save(config.path(), &[x]).expect("save");
    let r = run(config.path(), &exe, "n", When::Now, || {}).expect("run").expect("made");
    assert_eq!(r.outcome, Outcome::Failed { code: Some(7) });
    assert_eq!(r.stats.as_ref().map(|s| s.summary.as_str()), Some("the model could not be reached"));
    assert!(!dir.path().join("ok.md").exists());
    assert!(r.acted[0].contains("no answer"), "nothing to write is said, not made up: {:?}", r.acted);
}

#[cfg(unix)]
#[test]
fn a_file_is_written_only_inside_the_folder() {
    let (config, dir, out) =
        (tempfile::tempdir().expect("c"), tempfile::tempdir().expect("d"), tempfile::tempdir().expect("o"));
    std::os::unix::fs::symlink(out.path(), dir.path().join("link")).expect("link");
    let mut x = sched(dir.path(), 3600, 1);
    x.ext.actions =
        vec![actions::Action { on: actions::On::Always, kind: actions::Kind::Write, arg: "link/leak.md".into() }];
    let r = Run {
        answer: Some("words".into()),
        folder: Some(dir.path().into()),
        outcome: Outcome::Ok,
        ..sample_run("r", 5)
    };
    let said = actions::perform(&actions::After { config: config.path(), exe: Path::new("x"), schedule: &x, run: &r });
    assert!(said[0].contains("outside"), "{said:?}");
    assert!(!out.path().join("leak.md").exists());
}

// ---- timings --------------------------------------------------------------------------------------------------

/// New York's clock in 2026: ahead by -5 hours, -4 from 2026-03-08 07:00 UTC to 2026-11-01 06:00 UTC.
struct Ny;
impl cron::Zone for Ny {
    fn offset(&self, utc: i64) -> i64 {
        let ts = |m, d, h| {
            chrono::NaiveDate::from_ymd_opt(2026, m, d)
                .and_then(|d| d.and_hms_opt(h, 0, 0))
                .map_or(0, |t| t.and_utc().timestamp())
        };
        if (ts(3, 8, 7)..ts(11, 1, 6)).contains(&utc) { -4 * 3600 } else { -5 * 3600 }
    }
}

fn local_words(t: i64) -> String {
    use cron::Zone as _;
    chrono::DateTime::from_timestamp(t + Ny.offset(t), 0)
        .map(|t| t.format("%a %m-%d %H:%M").to_string())
        .unwrap_or_default()
}

fn nth(text: &str, from: (u32, u32, u32, u32), n: usize) -> Vec<String> {
    let said = words::parse(text).expect("words");
    let from = chrono::NaiveDate::from_ymd_opt(2026, from.0, from.1)
        .and_then(|d| d.and_hms_opt(from.2, from.3, 0))
        .expect("date")
        .and_utc()
        .timestamp();
    words::next_times_in(&said.cron, from, n, &Ny).expect("times").into_iter().map(local_words).collect()
}

#[test]
fn words_across_daylight_saving_skip_the_hour_that_is_not_and_run_a_repeated_one_once() {
    // 2026-03-08 02:30 does not exist in New York: that day is not run; the next day is.
    assert_eq!(nth("every day at 2:30", (3, 7, 20, 0), 3), ["Mon 03-09 02:30", "Tue 03-10 02:30", "Wed 03-11 02:30"]);
    // 2026-11-01 01:30 happens twice: once.
    assert_eq!(nth("every day at 1:30", (10, 31, 20, 0), 3), ["Sun 11-01 01:30", "Mon 11-02 01:30", "Tue 11-03 01:30"]);
    // A weekday time around the change keeps its local hour.
    assert_eq!(nth("every weekday at 9", (3, 5, 20, 0), 3), ["Fri 03-06 09:00", "Mon 03-09 09:00", "Tue 03-10 09:00"]);
    // Hourly across the spring change: 01:00 then 03:00, never 02:00 that night.
    let hourly = nth("every hour", (3, 8, 5, 30), 3);
    assert_eq!(hourly, ["Sun 03-08 01:00", "Sun 03-08 03:00", "Sun 03-08 04:00"]);
}

#[test]
fn words_on_the_gregorian_calendar_skip_the_days_a_month_does_not_have_and_find_leap_days() {
    let from = |y, m, d| {
        chrono::NaiveDate::from_ymd_opt(y, m, d)
            .and_then(|d| d.and_hms_opt(0, 0, 0))
            .expect("date")
            .and_utc()
            .timestamp()
    };
    struct Utc;
    impl cron::Zone for Utc {
        fn offset(&self, _: i64) -> i64 {
            0
        }
    }
    let day =
        |t: i64| chrono::DateTime::from_timestamp(t, 0).map(|t| t.format("%Y-%m-%d").to_string()).unwrap_or_default();
    // The 31st: months with 30 days have none.
    let t = words::next_times_in("0 8 31 * *", from(2026, 4, 1), 3, &Utc).expect("times");
    assert_eq!(t.into_iter().map(day).collect::<Vec<_>>(), ["2026-05-31", "2026-07-31", "2026-08-31"]);
    // The 29th of February: the next leap year.
    let t = words::next_times_in("0 0 29 2 *", from(2026, 3, 1), 1, &Utc).expect("times");
    assert_eq!(day(t[0]), "2028-02-29");
    // The turn of the year: the 1st at 8 follows December 31st.
    let t = words::next_times_in(&words::parse("on the 1st at 8").expect("words").cron, from(2026, 12, 31), 2, &Utc)
        .expect("times");
    assert_eq!(t.into_iter().map(day).collect::<Vec<_>>(), ["2027-01-01", "2027-02-01"]);
    // A Jalali month is not a thing a cron has: "the 1st" is the Gregorian 1st, whatever the person's calendar.
    assert!(words::parse("on the 1st of Farvardin").is_err());
}

#[test]
fn a_cron_schedule_follows_the_helper_and_an_interval_is_not_a_cron() {
    let dir = tempfile::tempdir().expect("dir");
    let said = words::parse("every weekday at 9").expect("words");
    let mut x = sched(dir.path(), 60, now() - 86_400 * 3);
    x.cron = Some(said.cron.clone());
    assert!(x.timing().contains("0 9 * * 1-5"));
    assert!(x.next() > now() - 86_400 * 3);
    assert_eq!(words::describe(x.cron.as_deref().expect("cron")).as_deref(), Some("every weekday at 09:00"));
}

// ---- policies, old files, stopped runs ------------------------------------------------------------------------

#[cfg(unix)]
#[test]
fn a_queued_run_waits_for_the_one_before_and_a_skipping_one_is_not_made() {
    let (config, dir, bin) =
        (tempfile::tempdir().expect("c"), tempfile::tempdir().expect("d"), tempfile::tempdir().expect("b"));
    let exe = fake(bin.path(), ANSWERS);
    for (overlap, made) in [(Overlap::Skip, false), (Overlap::Queue, true)] {
        let mut x = sched(dir.path(), 3600, now() - 9000);
        x.ext.overlap = overlap;
        save(config.path(), &[x]).expect("save");
        // Another process holds its lock for a moment.
        let held = claim(config.path(), "n").expect("claim").expect("held");
        let letting_go = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(600));
            drop(held);
        });
        let r = run(config.path(), &exe, "n", When::Due, || {}).expect("run");
        letting_go.join().expect("thread");
        assert_eq!(r.is_some(), made, "{overlap:?}");
        for f in std::fs::read_dir(runs_folder(config.path(), "n")).into_iter().flatten().flatten() {
            let _ = std::fs::remove_file(f.path());
        }
    }
}

#[cfg(unix)]
#[test]
fn a_missed_time_runs_once_late_or_not_at_all_by_its_catch_up_policy() {
    let (config, dir, bin) =
        (tempfile::tempdir().expect("c"), tempfile::tempdir().expect("d"), tempfile::tempdir().expect("b"));
    let exe = fake(bin.path(), ANSWERS);
    for (policy, late, made) in [
        (CatchUp::Once, 3 * 3600, true),
        (CatchUp::Skip, 3 * 3600, false),
        (CatchUp::Skip, 60, true),
        (CatchUp::Skip, LATE_AFTER + 60, false),
        (CatchUp::Skip, LATE_AFTER - 60, true),
    ] {
        let mut x = sched(dir.path(), 3600, now() - 3600 - late);
        x.ext.catch_up = policy;
        save(config.path(), &[x]).expect("save");
        let _ = std::fs::remove_dir_all(runs_folder(config.path(), "n"));
        let _ = std::fs::remove_file(skip_file(config.path(), "n"));
        let r = run(config.path(), &exe, "n", When::Due, || {}).expect("run");
        assert_eq!(r.is_some(), made, "{policy:?} {late}s late");
        if !made {
            let k = load(config.path()).expect("load").remove(0).ext.skipped.expect("said why");
            assert!(k.why.contains("does not catch up"), "{}", k.why);
        }
    }
}

#[test]
fn files_from_before_still_read_and_what_is_new_is_left_out_when_it_is_not_set() {
    // A list and a run record written before this part.
    let old = r#"[{"name":"n","prompt":"p","folder":"/r","every":3600,"mode":"plan","added":1000,"cron":"0 9 * * 1-5","retries":2,"overlap":"queue"}]"#;
    let all: Vec<Schedule> = serde_json::from_str(old).expect("old file");
    assert!(all[0].ext.triggers.is_empty() && all[0].ext.actions.is_empty());
    let text = serde_json::to_string(&all[0]).expect("json");
    assert!(!text.contains("triggers") && !text.contains("actions"), "{text}");
    let run = r#"{"id":"r","runner":{"pid":1},"started":5,"outcome":{"state":"ok"},"log":"/l"}"#;
    let r: Run = serde_json::from_str(run).expect("old record");
    assert!(r.stats.is_none() && r.acted.is_empty());
    let text = serde_json::to_string(&Run { answer: Some("secret words".into()), ..r }).expect("json");
    assert!(!text.contains("stats") && !text.contains("acted") && !text.contains("secret"), "{text}");
    // A schedule with triggers is written off for a program that ignores them, and read back for what it is.
    let (config, dir) = (tempfile::tempdir().expect("c"), tempfile::tempdir().expect("d"));
    let x = with(sched(dir.path(), 0, 1000), |e| {
        e.triggers = vec!["git:tag".into()];
        e.actions = vec![actions::Action::parse("failure:notify").expect("a")];
    });
    save(config.path(), &[x]).expect("save");
    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(file(config.path())).expect("file")).expect("json");
    assert_eq!((&written[0]["off"], &written[0]["paused"]), (&serde_json::json!(true), &serde_json::json!(false)));
    assert_eq!(written[0]["triggers"], serde_json::json!(["git:tag"]));
    let back = load(config.path()).expect("load").remove(0);
    assert!(!back.off, "read for what it is");
    assert_eq!(back.ext.actions.len(), 1);
}

#[test]
fn a_stop_finds_a_run_in_each_state_and_changes_only_one_that_runs() {
    let (config, dir) = (tempfile::tempdir().expect("c"), tempfile::tempdir().expect("d"));
    let x = sched(dir.path(), 3600, 1000);
    save(config.path(), &[x]).expect("save");
    let runs_dir = runs_folder(config.path(), "n");
    std::fs::create_dir_all(&runs_dir).expect("dir");
    let ended = [
        Outcome::Ok,
        Outcome::Failed { code: Some(2) },
        Outcome::Interrupted,
        Outcome::Stopped,
        Outcome::Waiting,
        Outcome::Allowed,
        Outcome::Denied,
    ];
    for o in ended {
        let r = Run { outcome: o, ended: Some(now()), ..sample_run("20261201-090000.000", now() - 60) };
        record(&runs_dir, &r).expect("record");
        let before = std::fs::read(runs_dir.join("20261201-090000.000.json")).expect("record");
        let why =
            stop(config.path(), "n", None, std::time::Duration::from_millis(200)).expect_err("not running").to_string();
        assert!(why.contains("not running"), "{o:?}: {why}");
        assert_eq!(
            std::fs::read(runs_dir.join("20261201-090000.000.json")).expect("record"),
            before,
            "{o:?} is left as it was"
        );
        assert!(!stop_file(&runs_dir, "20261201-090000.000").exists(), "{o:?}: nothing is left asking");
    }
    // Marked running, its runner and its session gone (with and without a session started): nothing runs, so a stop
    // finds nothing to stop, and the sweep records it interrupted. Only where processes are looked at (Linux, macOS):
    // on Windows `Proc::alive` is None by design, so a run counts as live for STALE_SECS after it started and a
    // missing process cannot be told from a live one.
    let looked_at = Proc { pid: u32::MAX, start: Some(1) }.alive().is_some();
    for pid in [None, Some(Proc { pid: u32::MAX, start: Some(1) })].into_iter().filter(|_| looked_at) {
        let r = Run {
            runner: Proc { pid: u32::MAX, start: Some(1) },
            pid,
            ..sample_run("20261201-100000.000", now() - 60)
        };
        record(&runs_dir, &r).expect("record");
        assert!(stop(config.path(), "n", None, std::time::Duration::from_millis(200)).is_err());
        sweep(config.path());
        assert_eq!(last(config.path(), "n").map(|r| r.outcome), Some(Outcome::Interrupted));
        let _ = std::fs::remove_file(runs_dir.join("20261201-100000.000.json"));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_home_with_no_timer_is_said_to_take_nothing_up_after_a_restart() {
    let home = tempfile::tempdir().expect("home");
    let said = timer_words(Some(home.path())).expect("said");
    assert!(said.starts_with("No system timer is installed") && said.contains("schedule install"), "{said}");
    let wants = home.path().join(".config/systemd/user/timers.target.wants");
    std::fs::create_dir_all(&wants).expect("dir");
    std::fs::write(wants.join("code-arena-schedules.timer"), "").expect("enabled");
    assert!(timer_words(Some(home.path())).is_none_or(|w| !w.starts_with("No system timer")));
}

#[test]
fn a_scheduled_run_and_a_kept_one_are_interrupted_by_the_same_signals() {
    // HUP: a window closed, for both. Ctrl+C: the person's, even while the machine goes down.
    assert!(interrupted_only(1, false, false) && !interrupted_only(2, false, true));
    // A TERM is the machine's where the two cannot be told apart, and on Linux while it goes down.
    assert_eq!(interrupted_only(TERM, false, false), !cfg!(target_os = "linux"));
    assert!(interrupted_only(TERM, false, true) && interrupted_only(TERM, true, true));
    // An IDE that ends stops its runs.
    assert!(!interrupted_only(TERM, true, false));
}

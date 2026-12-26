//! This folder's sessions: listed (newest first, with how many days ago each was last worked in), taken up, forked
//! (all of one, or what came before one of its questions), searched by their words, and a new one begun (the Sessions
//! view's New Session, `/clear` and `/new`).
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver (its messages and their turn rules, its
//! fields in `state` and `tasks`, its part around a turn).
//!
//! - `sessions` -> `sessions{items: [{id, title, updated, days, messages, chat, unsent, current, state}]}`: answered
//!   while a turn runs too, read off the driver's loop. `chat`: kept with a chat in Arena; `unsent`: Arena does not
//!   have all of it yet; `state`: `working`, `waiting` (for the person), `idle` or `interrupted`, as `overview` tells it.
//!   The session worked in is there even before it has a message.
//! - `session_search{words}` -> `session_found{words, items: [{id, seq, text}]}`: messages of the folder's
//!   sessions that hold every word.
//! - `session_new`, `session_resume{id}`, `session_fork{id?, before_q?}`: between turns only (refused while one
//!   runs). The session is prepared again with the driver's approver and inbox; the driver then sends `state` and
//!   `tasks` for it itself.
//! - Arena's chats, the other sessions sent there, and the session's standing with its chat: see `arena`.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::ide_ext::{Area, Ctx, Rule, Sent, Shared, send};
use crate::ide_files::Side;
use crate::overview::Running;
use crate::session::{self, Opts, Resume};

mod arena;

/// This area in the driver.
pub struct Here;

/// The most sessions a list holds, and the most messages a search finds.
const MOST: usize = 200;
const FOUND: usize = 50;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("sessions", Rule::Turn),
        ("session_search", Rule::Turn),
        ("session_new", Rule::Refuse("start a new session")),
        ("session_resume", Rule::Refuse("take up another session")),
        ("session_fork", Rule::Refuse("fork the session")),
        ("arena_chats", Rule::Turn),
        ("arena_chat_open", Rule::Refuse("continue a chat from Arena")),
        ("sessions_send_all", Rule::Queue),
        ("_session_news", Rule::Latest),
    ];

    fn start(sh: &Shared) {
        arena::start(sh);
    }

    fn state(sh: &Shared, _p: Option<&session::Prepared>, v: &mut Value) {
        v["sync"] = arena::told(sh);
    }

    fn status(sh: &Shared, _p: Option<&session::Prepared>, v: &mut Value) {
        v["sync"] = arena::told(sh);
    }

    async fn before_turn(ctx: &mut Ctx<'_>, _message: &str) {
        arena::before_turn(ctx.sh);
    }

    async fn after_turn(ctx: &mut Ctx<'_>, _end: &crate::ide_ext::TurnEnd) {
        arena::after_turn(ctx);
    }

    /// The list and the search: read from the store off the driver's loop, then said.
    fn shared(sh: &Shared, m: &Value) -> bool {
        if crate::ide_ext::kind(m) == "arena_chats" {
            arena::chats(sh, m);
            return true;
        }
        let (store, folder, current, out) = (sh.store.clone(), sh.folder.clone(), sh.session.clone(), sh.out.clone());
        let (m, data) = (m.clone(), sh.paths.data.clone());
        tokio::task::spawn_blocking(move || {
            let running = Running::read(&data);
            let Ok(store) = store.lock() else { return };
            let reply = if crate::ide_ext::kind(&m) == "sessions" {
                json!({"type": "sessions", "items": items(&store, &folder, &current, today(), &running)})
            } else {
                let words = m["words"].as_str().unwrap_or("");
                json!({"type": "session_found", "words": words, "items": found(&store, &folder, words)})
            };
            drop(store);
            send(&out, reply);
        });
        true
    }

    async fn idle(ctx: &mut Ctx<'_>, m: &Value) -> bool {
        let resume = match crate::ide_ext::kind(m) {
            "session_new" => Ok(Resume::New),
            "session_resume" => match m["id"].as_str() {
                Some(id) if id == ctx.p.session => return true,
                Some(id) => taken_up(&ctx.sh.paths.config, id),
                None => Err("Which session to take up?".to_string()),
            },
            "session_fork" => fork(ctx, m),
            "arena_chat_open" => {
                arena::open(ctx, m).await;
                return true;
            }
            "sessions_send_all" => {
                arena::send_all(ctx);
                return true;
            }
            "_session_news" => {
                arena::news(ctx, m).await;
                return true;
            }
            _ => return false,
        };
        match resume {
            Ok(r) => {
                if let Err(e) = switch_session(ctx, r).await {
                    ctx.sh.say(&e);
                }
            }
            Err(e) => ctx.sh.say(&e),
        }
        true
    }

    /// `/clear` and `/new`: a new session, the last one kept.
    async fn command(ctx: &mut Ctx<'_>, sent: &mut Sent) {
        if matches!(sent.model.trim(), "/clear" | "/new") {
            sent.done = true;
            if let Err(e) = switch_session(ctx, Resume::New).await {
                ctx.sh.say(&e);
            }
        }
    }
}

/// A session to take up by its id, unless a schedule's run writes it still: taken up then, its open turn would be
/// taken for one Code Arena closed during, and two processes would write it.
fn taken_up(config: &std::path::Path, id: &str) -> Result<Resume, String> {
    match crate::schedules::running_as(config, id) {
        Some(name) => Err(format!("That session is the run of {name} at work now: open it once the run has ended.")),
        None => Ok(Resume::Id(id.to_string())),
    }
}

/// The fork asked: the session forked now in the store when only what came before a question is to go with it.
fn fork(ctx: &mut Ctx<'_>, m: &Value) -> Result<Resume, String> {
    let from = m["id"].as_str().map(str::to_string).unwrap_or_else(|| ctx.p.session.clone());
    let store = ctx.p.store.lock().map_err(|_| "The sessions could not be read.".to_string())?;
    let messages = store.summary(&from).map_err(|e| e.to_string())?.messages;
    if messages == 0 {
        return Err("This session has nothing to fork yet.".into());
    }
    let Some(q) = m["before_q"].as_u64() else {
        drop(store);
        return Ok(Resume::Fork(Box::new(Resume::Id(from))));
    };
    let questions = session::questions_in(&store, &from).map_err(|e| e.to_string())?;
    let seq = seq_of(&questions, q as usize).ok_or_else(|| format!("There is no question {q} to fork from."))?;
    store.fork(&from, Some(seq)).map(Resume::Id).map_err(|e| e.to_string())
}

/// Where question `q` (from 1, as the thread numbers them) begins in its session.
fn seq_of(questions: &[(usize, i64, String)], q: usize) -> Option<i64> {
    questions.iter().find(|(k, _, _)| *k == q).map(|(_, seq, _)| *seq)
}

/// Another session in this one's place: prepared with the driver's approver and inbox, on the model and in the
/// mode in force for a new one; the project's side made again when its folder is another. Nothing changes when it
/// cannot be prepared (why is given back).
pub async fn switch_session(ctx: &mut Ctx<'_>, resume: Resume) -> Result<(), String> {
    switch_in(ctx, resume, None).await
}

/// [`switch_session`] in another folder (Open Folder): `None` keeps the folder worked in, and a session taken up by
/// its id is always prepared in its own folder.
pub async fn switch_in(ctx: &mut Ctx<'_>, resume: Resume, folder: Option<std::path::PathBuf>) -> Result<(), String> {
    let mut cwd = folder.unwrap_or_else(|| ctx.p.agent.ctx.workspace.cwd().to_path_buf());
    let mut taken = None;
    if let Resume::Id(id) = &resume {
        let folder = ctx.p.store.lock().ok().and_then(|s| s.summary(id).ok()).map(|s| s.folder);
        match folder {
            Some(f) if std::path::Path::new(&f).is_dir() => cwd = f.into(),
            Some(_) => return Err("That session's folder is not there any more.".into()),
            None => return Err(format!("There is no session {id}.")),
        }
        // A host's driver runs its session alone: the driver of another window that runs it is asked to stop first
        // (before this one reads it, or closes a turn it left open).
        crate::phone::lend::line::yields_here(&ctx.app.paths.data, id).await?;
        if crate::remote_face::serving() && tokio::task::block_in_place(|| crate::remote_face::take_up(id))? {
            taken = Some(id.clone());
        }
    }
    let new = resume == Resume::New;
    let opts = Opts {
        cwd: Some(cwd),
        mode: Some(ctx.p.agent.policy.mode().name().into()),
        model: new.then(|| ctx.p.agent.model.clone()),
        carry_plan: false,
        ..ctx.drv.opts.clone()
    };
    let mut p = match session::prepare(ctx.app, &opts, ctx.drv.approver.clone(), resume).await {
        Ok(p) => p,
        Err(e) => {
            // Not taken up after all: its lock goes, so this driver is never asked to stop for it.
            if let Some(id) = taken {
                crate::remote_face::let_go(&id);
            }
            return Err(format!("The session could not be taken up: {e}"));
        }
    };
    if new {
        p.agent.thinking = ctx.p.agent.thinking.clone();
        p.team = ctx.p.team;
    }
    p.agent.inbox = Some(ctx.drv.inbox.clone());
    let (root, cwd) = (p.agent.ctx.workspace.root().to_path_buf(), p.agent.ctx.workspace.cwd().to_path_buf());
    *ctx.p = p;
    // The desktop's guard, when this IDE holds it, names the folder worked in now.
    crate::instance::moved(&ctx.app.paths.data, &cwd);
    // Nothing kept for the account (the gateway did not answer at the start, or the key changed): asked again.
    if ctx.p.listed.is_empty() {
        crate::ide_banners::ask_account(ctx.app, ctx.drv);
    }
    crate::ide_banners::give_back(ctx);
    // A folder under the same root takes another side too: its shells begin in the folder now worked in.
    if root != ctx.side.workspace().root() || cwd != ctx.side.workspace().cwd() {
        let side = Arc::new(Side::new(
            ctx.p.agent.ctx.workspace.clone(),
            ctx.p.agent.ctx.checkpoints.clone(),
            ctx.drv.out.clone(),
            ctx.app.settings.env().get("SHELL"),
            &ctx.app.paths.data,
        ));
        if !crate::remote_face::quiet() {
            side.start_watching();
        }
        *ctx.side = side;
    } else {
        ctx.side.follow(ctx.p.agent.ctx.checkpoints.clone());
    }
    Ok(())
}

/// Today, as days since the epoch in this computer's time zone.
fn today() -> i64 {
    day_of(chrono::Utc::now().timestamp_millis())
}

/// The local day a time (milliseconds since the epoch) falls on, as days since the epoch.
fn day_of(ms: i64) -> i64 {
    use chrono::TimeZone;
    match chrono::Local.timestamp_millis_opt(ms).single() {
        Some(t) => t.date_naive().signed_duration_since(chrono::NaiveDate::default()).num_days(),
        None => ms.div_euclid(86_400_000),
    }
}

/// The folder's sessions as the list shows them, newest first; the one worked in first when it has no message yet.
fn items(store: &ca_session::Store, folder: &str, current: &str, today: i64, running: &Running) -> Vec<Value> {
    let list = store.list(folder, MOST).unwrap_or_default();
    let mut out = Vec::with_capacity(list.len() + 1);
    if !list.iter().any(|s| s.id == current) {
        out.push(json!({"id": current, "title": "", "updated": 0, "days": 0, "messages": 0, "chat": false,
            "unsent": false, "current": true}));
    }
    // Sessions brought over from the older .NET Code Arena say so (`imported`).
    let origins = store.origins().unwrap_or_default();
    for s in list {
        let link = store.chat_link(&s.id).unwrap_or_default();
        let chat = link.chat.is_some() && !link.off;
        let unsent = chat && store.unsent(&s.id, 1).is_ok_and(|u| !u.is_empty());
        let (up, down) = store.rating_counts(&s.id).unwrap_or_default();
        let state = running.row(store, s.clone()).map_or("idle", |r| r.state.name());
        out.push(json!({
            "id": s.id, "title": s.title, "updated": s.updated, "days": (today - day_of(s.updated)).max(0),
            "messages": s.messages, "chat": chat, "unsent": unsent, "current": s.id == current,
            "up": up, "down": down, "imported": origins.contains_key(&s.id), "state": state,
        }));
    }
    out
}

/// The messages that hold every word, as the search shows them.
fn found(store: &ca_session::Store, folder: &str, words: &str) -> Vec<Value> {
    store
        .search(folder, words, FOUND)
        .unwrap_or_default()
        .into_iter()
        .map(|(id, seq, text)| json!({"id": id, "seq": seq, "text": text}))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ca_llm::Message;

    #[test]
    fn a_session_a_schedules_run_writes_still_is_not_taken_up() {
        use crate::schedules::{self, Outcome, Proc};
        let (config, folder) = (tempfile::tempdir().expect("config"), tempfile::tempdir().expect("folder"));
        let c = config.path();
        let s = schedules::Schedule {
            name: "nightly".into(),
            prompt: "p".into(),
            folder: folder.path().to_path_buf(),
            every: 3600,
            at: None,
            cron: None,
            mode: "plan".into(),
            model: None,
            added: schedules::now(),
            off: false,
            ext: Default::default(),
            last: None,
        };
        schedules::save(c, &[s]).expect("save");
        let dir = schedules::runs_folder(c, "nightly");
        std::fs::create_dir_all(&dir).expect("dir");
        let run = |outcome: Outcome| schedules::Run {
            id: "20261130-090000.000".into(),
            runner: Proc::of(std::process::id()),
            pid: None,
            started: schedules::now(),
            ended: None,
            outcome,
            session: Some("s1".into()),
            log: dir.join("r.log"),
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
        };
        let write = |r: &schedules::Run| {
            std::fs::write(dir.join(format!("{}.json", r.id)), serde_json::to_string(r).expect("json")).expect("write")
        };
        write(&run(Outcome::Running));
        let e = taken_up(c, "s1").expect_err("its run is at work");
        assert!(e.contains("nightly") && e.contains("once the run has ended"), "{e}");
        assert!(taken_up(c, "s2") == Ok(Resume::Id("s2".into())), "another session");
        write(&run(Outcome::Failed { code: Some(1) }));
        assert!(taken_up(c, "s1") == Ok(Resume::Id("s1".into())), "its run ended");
    }

    #[test]
    fn the_folders_sessions_are_listed_newest_first_with_the_one_worked_in_marked() {
        let d = tempfile::tempdir().expect("temp");
        let s = ca_session::Store::open(&d.path().join("s.db")).expect("open");
        let a = s.create("/w", "m", "ask").expect("a");
        s.append(&a, &Message::user("first words"), true).expect("u");
        let b = s.create("/w", "m", "ask").expect("b");
        s.append(&b, &Message::user("second words"), true).expect("u");
        let elsewhere = s.create("/x", "m", "ask").expect("x");
        s.append(&elsewhere, &Message::user("other folder"), true).expect("u");
        let list = items(&s, "/w", &a, today(), &Running::default());
        let ids: Vec<&str> = list.iter().map(|i| i["id"].as_str().unwrap_or("")).collect();
        assert_eq!(ids, [b.as_str(), a.as_str()]);
        assert_eq!((list[0]["current"].clone(), list[1]["current"].clone()), (json!(false), json!(true)));
        assert_eq!((list[1]["title"].clone(), list[1]["messages"].clone()), (json!("first words"), json!(1)));
        assert_eq!(
            (list[1]["days"].clone(), list[1]["chat"].clone(), list[1]["unsent"].clone()),
            (json!(0), json!(false), json!(false))
        );
        // A new session, nothing said in it yet, is there first.
        let fresh = s.create("/w", "m", "ask").expect("new");
        let list = items(&s, "/w", &fresh, today(), &Running::default());
        assert_eq!(
            (list.len(), list[0]["id"].as_str(), list[0]["current"].clone()),
            (3, Some(fresh.as_str()), json!(true))
        );
    }

    #[test]
    fn a_session_kept_with_arena_says_so_and_whether_arena_has_all_of_it() {
        let d = tempfile::tempdir().expect("temp");
        let s = ca_session::Store::open(&d.path().join("s.db")).expect("open");
        let a = s.create("/w", "m", "ask").expect("a");
        s.append(&a, &Message::user("kept"), true).expect("u");
        s.link_chat(&a, "chat-1").expect("link");
        let list = items(&s, "/w", &a, today(), &Running::default());
        assert_eq!((list[0]["chat"].clone(), list[0]["unsent"].clone()), (json!(true), json!(true)));
    }

    #[test]
    fn each_session_says_how_many_of_its_answers_were_rated_up_and_down() {
        let d = tempfile::tempdir().expect("temp");
        let s = ca_session::Store::open(&d.path().join("s.db")).expect("open");
        let a = s.create("/w", "m", "ask").expect("a");
        for n in 0..3 {
            s.append(&a, &Message::user(format!("question {n}")), true).expect("u");
            s.append(&a, &Message::assistant(format!("answer {n}")), false).expect("a");
        }
        s.set_rating(&a, 1, Some(&json!({"up": true}))).expect("rate");
        s.set_rating(&a, 3, Some(&json!({"up": true}))).expect("rate");
        s.set_rating(&a, 5, Some(&json!({"up": false, "reason": "wrong"}))).expect("rate");
        let list = items(&s, "/w", &a, today(), &Running::default());
        assert_eq!((list[0]["up"].clone(), list[0]["down"].clone()), (json!(2), json!(1)));
    }

    #[test]
    fn a_search_finds_the_messages_that_hold_every_word() {
        let d = tempfile::tempdir().expect("temp");
        let s = ca_session::Store::open(&d.path().join("s.db")).expect("open");
        let a = s.create("/w", "m", "ask").expect("a");
        s.append(&a, &Message::user("the parser breaks on tabs"), true).expect("u");
        s.append(&a, &Message::user("the lexer is fine"), true).expect("u");
        let hits = found(&s, "/w", "parser tabs");
        assert_eq!(hits.len(), 1);
        assert_eq!((hits[0]["id"].as_str(), hits[0]["seq"].clone()), (Some(a.as_str()), json!(0)));
        assert!(found(&s, "/w", "  ").is_empty() && found(&s, "/x", "parser").is_empty());
    }

    #[test]
    fn a_question_is_found_by_its_number_and_a_day_by_the_local_calendar() {
        let qs = vec![(1, 0, "a".to_string()), (2, 5, "b".to_string())];
        assert_eq!((seq_of(&qs, 2), seq_of(&qs, 3)), (Some(5), None));
        let now = chrono::Utc::now().timestamp_millis();
        assert_eq!(today() - day_of(now - 86_400_000), 1);
        assert_eq!(today() - day_of(now), 0);
    }
}

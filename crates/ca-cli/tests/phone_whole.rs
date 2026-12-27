//! The computer's side whole, and the app's engine against it: the engine as it ships with the stand-in shell, the real
//! `code-arena phone serve`, and sessions that are real, each with its own program: one the process began for a session
//! nobody has open, an IDE's, the browser page's, a chat in a terminal, a run with nobody at it. The model alone is
//! played by the test. What each part does alone is held elsewhere (`phone_door.rs`, `phone_desk.rs`,
//! `phone_session.rs`, `phone_engine.rs`); here nothing stands in between them.

use std::time::{Duration, SystemTime};

use serde_json::{Value, json};

#[path = "phone_whole/place.rs"]
mod place;
use place::*;

// ---- a session nobody has open ----

#[test]
fn a_session_nobody_has_open_is_followed_written_in_and_told_as_it_comes() {
    let p = Place::on();
    let id = p.session("The basket", "It is well.");
    let app = App::paired(&p, &ALL, None);
    let at = row(&id);
    let state = app.follows(&at);
    assert_eq!((&state["mode"], &state["running"]), (&json!("ask"), &json!(false)), "{state}");
    assert_eq!(state["messages"][0]["text"], "The basket");
    app.shell.forget();
    app.sends(&at, "And now?", "k1", "now");
    let asked = p.asked();
    assert_eq!(asked.words(), "And now?");
    let user = app.named("user");
    assert_eq!((&user["row"], &user["text"], &user["key"]), (&json!(at), &json!("And now?"), &json!("k1")));
    app.named("turn_start");
    // The answer comes as the model says it, not at its end.
    asked.begins("Still ");
    app.told(|m| m["type"] == "text" && m["delta"].as_str().is_some_and(|d| d.contains("Still")));
    asked.says("well.");
    assert_eq!(app.named("turn_end")["ok"], true);
    let said: String = app
        .shell
        .pages()
        .iter()
        .filter(|m| m["type"] == "text")
        .filter_map(|m| m["delta"].as_str().map(str::to_string))
        .collect();
    assert_eq!(said, "Still well.");
}

#[test]
fn a_chat_and_a_task_begin_with_their_first_words_and_are_answered() {
    let p = Place::on();
    let app = App::paired(&p, &ALL, None);
    let folders = app.asks(json!({"type": "phone_folders"}));
    assert!(folders["folders"].as_array().is_some_and(|f| f.iter().any(|f| f["path"] == p.root())), "{folders}");
    for (kind, words) in [("chat", "A new one"), ("task", "Beside it")] {
        app.shell.forget();
        let new = json!({"type": "phone_new", "folder": p.root(), "kind": kind, "text": words, "key": kind});
        app.page(&new);
        let asked = p.asked();
        assert!(asked.words().contains(words), "{kind}: {}", asked.words());
        let said = app.named("phone_new");
        assert_eq!((&said["key"], &said["error"]), (&json!(kind), &Value::Null), "{said}");
        let at = said["row"].as_str().expect("a row").to_string();
        // At work though nobody follows it: a chat by its turn, a task with no turn at all. No IDE opens it meanwhile.
        let mut editor = p.editor();
        editor.say(&json!({"type": "session_resume", "id": &at[2..]}));
        editor.until(|v| v.to_string().contains("Your phone works in this chat"));
        editor.ends();
        let state = app.follows(&at);
        assert_eq!(state["mode"], "ask");
        asked.says("Done.");
        let over = |m: &Value| match kind {
            "chat" => m["type"] == "turn_end",
            _ => m["type"] == "agent" && m["status"] == "done",
        };
        app.told(over);
        // The same words said twice are taken once.
        app.shell.forget();
        app.page(&new);
        assert_eq!(app.named("phone_new")["row"], json!(at));
        p.not_asked();
    }
}

#[test]
fn words_wait_are_moved_and_taken_back_and_a_stop_holds_the_rest() {
    let p = Place::on();
    let at = row(&p.session("The basket", "It is well."));
    let app = App::paired(&p, &ALL, None);
    app.follows(&at);
    app.sends(&at, "one", "k1", "now");
    let asked = p.asked();
    let turn = app.named("turn_start")["at"].clone();
    let mut ids = Vec::new();
    for (key, words) in [("k2", "two"), ("k3", "three"), ("k4", "four")] {
        app.sends(&at, words, key, "after");
        ids.push(app.told(|m| m["type"] == "queued" && m["key"] == key)["id"].clone());
    }
    let queue = |m: &Value| {
        let all = m["items"].as_array().into_iter().flatten();
        all.filter_map(|i| i["text"].as_str().map(str::to_string)).collect::<Vec<_>>()
    };
    app.shell.forget();
    app.page(&json!({"type": "queue_move", "row": at, "id": ids[2], "before": ids[0]}));
    app.told(|m| m["type"] == "queue" && queue(m) == ["four", "two", "three"]);
    app.page(&json!({"type": "queue_cancel", "row": at, "id": ids[0]}));
    app.told(|m| m["type"] == "queue" && queue(m) == ["four", "three"]);
    asked.says("First.");
    let asked = p.asked();
    assert_eq!(asked.words(), "four");
    // A Stop of the turn that is over stops nothing.
    let late = app.asks(json!({"type": "phone_stop", "row": at, "turn": turn}));
    assert_eq!(late["type"], "app_note", "{late}");
    let now = app.told(|m| m["type"] == "turn_start" && m["at"] != turn)["at"].clone();
    app.shell.forget();
    app.page(&json!({"type": "phone_stop", "row": at, "turn": now}));
    assert_eq!(app.named("turn_end")["stopped"], true);
    app.told(|m| m["type"] == "queue" && m["held"] == "stopped" && queue(m) == ["three"]);
    p.not_asked();
    app.page(&json!({"type": "queue_continue", "row": at}));
    let last = p.asked();
    assert_eq!(last.words(), "three");
    last.says("Third.");
    app.told(|m| m["type"] == "turn_end" && m["ok"] == true);
    drop(asked);
}

// ---- a yes ----

/// The phone's words make the agent ask to run `echo made > NAME`: the question as the page was told it.
fn a_question(p: &Place, app: &App, at: &str, name: &str) -> Value {
    app.shell.forget();
    app.sends(at, name, name, "now");
    p.asked().runs(&format!("echo made > {name}"));
    let ask = app.named("phone_ask");
    assert_eq!((&ask["row"], &ask["tool"]), (&json!(at), &json!("run_shell")));
    ask
}

#[test]
fn a_question_is_allowed_by_a_signature_once_and_denied_without_one() {
    let p = Place::on();
    let at = row(&p.session("The basket", "It is well."));
    let app = App::paired(&p, &ALL, None);
    app.follows(&at);
    let ask = a_question(&p, &app, &at, "yes.txt");
    app.listed(&at, |r| r["state"] == "waiting" && r["ask"] == ask["id"]);
    let sheet = app.opens(&at, &ask["id"]);
    let words = app.sheet(sheet, "open");
    assert!(words.to_string().contains("echo made > yes.txt"), "{words}");
    assert!(!p.made("yes.txt") && app.shell.yeses().is_empty());
    app.press(sheet, "allow");
    app.sheet(sheet, "taken");
    let asked = p.asked();
    assert!(p.made("yes.txt"));
    assert_eq!(app.shell.yeses().len(), 1);
    // The same call once more is another question.
    app.shell.forget();
    asked.runs("echo made > yes.txt");
    let again = app.named("phone_ask");
    assert_ne!(again["id"], ask["id"]);
    let sheet = app.opens(&at, &again["id"]);
    app.press(sheet, "deny");
    let asked = p.asked();
    assert!(!asked.result().contains("exit 0"), "{}", asked.result());
    assert_eq!(app.told(|m| m["type"] == "answered" && m["id"] == again["id"])["answer"], "no");
    assert_eq!(app.shell.yeses().len(), 1, "a no is signed by nobody");
    asked.says("Then not.");
    assert_eq!(app.named("turn_end")["ok"], true);
}

/// The question the person reads is settled at the computer, and another waits in its place: the press that was meant
/// for the first is good for nothing.
#[test]
fn a_yes_that_was_meant_for_another_question_allows_nothing() {
    let p = Place::on();
    let mut editor = p.editor();
    let at = row(&editor.session);
    let app = App::paired(&p, &ALL, None);
    editor.say(&json!({"type": "send", "text": "go"}));
    p.asked().runs("echo made > one.txt");
    let seen = editor.until(|v| v["type"] == "ask");
    app.listed(&at, |r| r["state"] == "waiting");
    app.follows(&at);
    let ask = app.named("phone_ask");
    let sheet = app.opens(&at, &ask["id"]);
    // The finger is asked for, and not given yet.
    app.shell.finger(shell::Finger::Waits);
    app.press(sheet, "allow");
    app.sheet(sheet, "signing");
    editor.say(&json!({"type": "answer", "id": seen["id"], "answer": "no"}));
    p.asked().runs("echo made > two.txt");
    let other = app.told(|m| m["type"] == "phone_ask" && m["id"] != ask["id"]);
    app.shell.finger(shell::Finger::Given);
    app.sheet(sheet, "elsewhere");
    app.press(sheet, "allow");
    app.listed(&at, |r| r["ask"] == other["id"]);
    assert!(!p.made("one.txt") && !p.made("two.txt"));
    let sheet = app.opens(&at, &other["id"]);
    app.press(sheet, "allow");
    app.sheet(sheet, "taken");
    // At the computer it is said who allowed it.
    let gone = editor.until(|v| v["type"] == "answered" && v["answer"] == "yes");
    assert_eq!(gone["by"], "Pixel 8");
    p.asked().says("Done.");
    editor.until(|v| v["type"] == "turn_end" && v["ok"] == true);
    assert!(!p.made("one.txt") && p.made("two.txt"));
    editor.ends();
}

/// Where the line breaks between the press and its word.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Cut {
    /// The sheet is read.
    Read,
    /// The finger is asked for.
    Signing,
    /// The yes went out and never came.
    Sent,
    /// It came, and the word that it was taken did not.
    Taken,
}

fn cut_at(step: Cut) {
    let p = Place::on();
    let at = row(&p.session("The basket", "It is well."));
    let way = Way::to(p.port());
    let app = App::paired(&p, &ALL, Some(way.port));
    // It dials by the way alone: the computer's own port is the test's too.
    app.follows(&at);
    let ask = a_question(&p, &app, &at, "made.txt");
    let sheet = app.opens(&at, &ask["id"]);
    match step {
        Cut::Read => {}
        Cut::Signing => {
            app.shell.finger(shell::Finger::Waits);
            app.press(sheet, "allow");
            app.sheet(sheet, "signing");
        }
        Cut::Sent => {
            way.loses(Lost::Phones);
            app.press(sheet, "allow");
            app.sheet(sheet, "sent");
        }
        Cut::Taken => {
            way.loses(Lost::Computers);
            app.press(sheet, "allow");
        }
    }
    let asked = (step == Cut::Taken).then(|| p.asked());
    assert_eq!(p.made("made.txt"), step == Cut::Taken, "{step:?}");
    app.shell.forget();
    way.cut(true);
    app.away();
    app.shell.finger(shell::Finger::Given);
    way.opens();
    // What was pressed on the line that is gone lets nothing run on this one; it is followed again by itself.
    app.up();
    app.told(|m| m["type"] == "state" && m["row"] == at);
    let taken = app.shell.shells().iter().any(|m| m["state"] == "taken");
    assert!(!taken, "{step:?}: nobody said that it was taken");
    if let Some(asked) = asked {
        asked.says("Made.");
        app.told(|m| m["type"] == "turn_end" && m["ok"] == true);
        p.not_asked();
        return;
    }
    app.listed(&at, |r| r["ask"] == ask["id"]);
    assert!(!p.made("made.txt"), "{step:?}");
    // The sheet stands there still, under another number where a finger was asked for: what is pressed on it now counts.
    let there = app.drawn(|m| m["type"] == "show_sheet", |m| m["allow"] == true);
    let sheet = there["sheet"].as_u64().expect("its number");
    app.press(sheet, "allow");
    app.sheet(sheet, "taken");
    let asked = p.asked();
    assert!(p.made("made.txt"));
    asked.says("Made.");
    app.told(|m| m["type"] == "turn_end" && m["ok"] == true);
    p.not_asked();
}

#[test]
fn a_line_cut_while_the_question_is_read_lets_nothing_run() {
    cut_at(Cut::Read);
}

#[test]
fn a_line_cut_while_the_finger_is_asked_for_lets_nothing_run() {
    cut_at(Cut::Signing);
}

#[test]
fn a_yes_that_never_came_lets_nothing_run() {
    cut_at(Cut::Sent);
}

#[test]
fn a_yes_that_came_runs_the_command_once_though_its_word_was_lost() {
    cut_at(Cut::Taken);
}

// ---- programs of the person's beside the phone ----

#[test]
fn an_ide_opens_what_the_phone_has_between_turns_and_the_phone_what_the_ide_has() {
    let p = Place::on();
    let id = p.session("The basket", "It is well.");
    let at = row(&id);
    let app = App::paired(&p, &ALL, None);
    app.follows(&at);
    app.sends(&at, "from afar", "k1", "now");
    let asked = p.asked();
    app.listed(&at, |r| r["state"] == "working");
    // While the phone's turn runs an IDE is told so, and the turn goes on.
    let mut editor = p.editor();
    editor.say(&json!({"type": "session_resume", "id": id}));
    editor.until(|v| v.to_string().contains("Your phone works in this chat"));
    asked.says("Done by the phone.");
    app.told(|m| m["type"] == "turn_end" && m["ok"] == true);
    app.listed(&at, |r| r["state"] != "working");
    // Between turns it goes there, and the phone goes with it.
    app.shell.forget();
    let state = wait("the IDE has it", || {
        editor.say(&json!({"type": "session_resume", "id": id}));
        let v = editor.until(|v| {
            v["type"] == "state" && v["session"] == json!(id) || v.to_string().contains("Your phone works in this chat")
        });
        (v["type"] == "state").then_some(v)
    });
    assert!(state.to_string().contains("Done by the phone."), "{state}");
    app.told(|m| m["type"] == "state" && m["row"] == at);
    app.sends(&at, "in the IDE's", "k2", "now");
    let asked = p.asked();
    editor.until(|v| v["type"] == "user" && v["text"] == "in the IDE's");
    asked.says("Done in the IDE.");
    app.told(|m| m["type"] == "turn_end" && m["ok"] == true);
    editor.until(|v| v["type"] == "turn_end" && v["ok"] == true);
    // The IDE closes: the phone is told, and has it again by itself once it opens it.
    app.shell.forget();
    editor.ends();
    assert!(app.named("phone_leave")["why"].is_string());
    app.follows(&at);
    app.sends(&at, "and again", "k3", "now");
    p.asked().says("Still here.");
    app.told(|m| m["type"] == "turn_end" && m["ok"] == true);
}

#[test]
fn a_session_that_goes_into_yolo_is_read_and_takes_no_words_from_the_phone() {
    let p = Place::on();
    let mut editor = p.editor();
    let at = row(&editor.session);
    let app = App::paired(&p, &ALL, None);
    editor.say(&json!({"type": "send", "text": "work"}));
    let asked = p.asked();
    app.listed(&at, |r| r["state"] == "working");
    app.follows(&at);
    app.sends(&at, "for after", "k1", "after");
    app.told(|m| m["type"] == "queued" && m["key"] == "k1");
    editor.say(&json!({"type": "mode", "mode": "yolo"}));
    app.told(|m| m["type"] == "status" && m["mode"] == "yolo");
    asked.says("Done.");
    app.told(|m| m["type"] == "queue" && m["held"].is_string());
    app.sends(&at, "more", "k2", "now");
    let no = app.told(|m| m["type"] == "app_note");
    assert!(no["text"].as_str().is_some_and(|t| t.contains("only be read here")), "{no}");
    p.not_asked();
    // Opened anew it says so from the start.
    app.shell.forget();
    let said = app.asks(json!({"type": "phone_follow", "row": at}));
    assert!(said["write"] == false && said["why"].as_str().is_some_and(|w| w.contains("yolo")), "{said}");
    // The person at the computer lets it go on in a mode that asks.
    editor.say(&json!({"type": "mode", "mode": "ask"}));
    editor.say(&json!({"type": "queue_continue"}));
    let asked = p.asked();
    assert_eq!(asked.words(), "for after");
    asked.says("Done.");
    editor.ends();
}

#[test]
fn a_chat_in_a_terminal_and_a_run_with_nobody_at_it_are_read_and_not_written_in() {
    let p = Place::on();
    let id = p.session("The basket", "It is well.");
    let at = row(&id);
    let app = App::paired(&p, &ALL, None);
    let read_only = |app: &App| {
        app.shell.forget();
        let said = app.asks(json!({"type": "phone_follow", "row": at}));
        assert!(said["write"] == false && said["why"].is_string() && said["error"].is_null(), "{said}");
        app.shell.forget();
        app.sends(&at, "no", "k", "now");
        app.told(|m| m["type"] == "app_note" && m["text"].as_str().is_some_and(|t| t.ends_with('.')));
        p.not_asked();
    };
    let (mut pty, _shown) = p.terminal(&["typed there", "--resume", &id]);
    let asked = p.asked();
    app.listed(&at, |r| r["state"] == "working");
    read_only(&app);
    asked.says("Done there.");
    pty.stop();
    let mut c = p.command();
    c.args(["-p", "alone", "--resume", &id, "-C"]).arg(p.folder.path());
    let null = std::process::Stdio::null;
    let mut run = Kill(c.stdin(null()).stdout(null()).stderr(null()).spawn().expect("it runs"));
    let asked = p.asked();
    app.listed(&at, |r| r["state"] == "working");
    read_only(&app);
    asked.says("Done alone.");
    assert!(run.0.wait().expect("ended").success());
    // Closed there, the phone has it, with all that was said.
    let state = app.follows(&at);
    assert!(state.to_string().contains("Done alone."), "{state}");
}

#[test]
fn the_browsers_page_lends_its_session_to_the_phone() {
    let p = Place::on();
    let mut c = p.command();
    c.args(["ide", "--no-open", "-C"]).arg(p.folder.path());
    let null = std::process::Stdio::null;
    let _page = Kill(c.stdin(null()).stdout(null()).stderr(null()).spawn().expect("it runs"));
    let app = App::paired(&p, &ALL, None);
    // Nothing was said in it yet, so no list has it; the page's own address would.
    let live = ca_session::live::folder(&p.home.path().join("data/sessions.db"));
    let at = wait("the page has a session", || Some(row(&ca_session::live::read(&live).first()?.session)));
    // It joins the phones a moment after it has one.
    wait("the page lends it", || (app.asks(json!({"type": "phone_follow", "row": at}))["write"] == true).then_some(()));
    app.follows(&at);
    app.sends(&at, "from afar", "k1", "now");
    let asked = p.asked();
    assert_eq!(asked.words(), "from afar");
    asked.says("Done.");
    app.told(|m| m["type"] == "turn_end" && m["ok"] == true);
}

/// The model of a chat changed at the computer is the phone's too, with the window it has.
#[test]
fn a_model_chosen_at_the_computer_is_the_phones_with_its_window() {
    let p = Place::on();
    let mut editor = p.editor();
    let at = row(&editor.session);
    let app = App::paired(&p, &ALL, None);
    editor.say(&json!({"type": "send", "text": "go"}));
    p.asked().says("Done.");
    editor.until(|v| v["type"] == "turn_end");
    let state = app.follows(&at);
    assert_eq!(state["context"]["model"], state["model"], "{state}");
    editor.say(&json!({"type": "model", "model": "another"}));
    let now = app.told(|m| m["type"] == "status" && m["model"] == "another");
    assert_eq!(now["context"]["model"], "another", "{now}");
    assert!(now["context"]["size"].is_u64() && now["compact"]["tokens"].is_u64(), "{now}");
}

/// Started from the phone, it asks as it does with nobody at it: it waits with its question, which the phone allows by a
/// signature or not, and then its call is made in the same session.
#[test]
fn a_schedule_is_run_from_the_phone_and_its_question_answered_there() {
    let p = Place::on();
    let add = ["schedule", "add", "notes", "--every", "2h", "--mode", "ask", "-C", &p.root(), "write the notes"];
    let out = p.command().args(add).output().expect("runs");
    assert!(out.status.success(), "{out:?}");
    let app = App::paired(&p, &ALL, None);
    let runs = |state: &str| {
        wait(state, || {
            let all = app.asks(json!({"type": "phone_flows"}));
            let flow = all["flows"].as_array()?.iter().find(|f| f["id"] == "schedule:notes")?.clone();
            Some(flow["runs"][0].clone()).filter(|r| r["state"] == state)
        })
    };
    // A run's record says how it stands a moment before the schedule is let go, and until then it takes nothing: a person
    // is not that fast, this test is.
    let let_go = || {
        let dir = p.home.path().join("config/schedules");
        wait("it is let go", || {
            let locks = std::fs::read_dir(&dir).ok()?.flatten().map(|f| f.path());
            let lock = locks.into_iter().find(|f| f.extension().is_some_and(|x| x == "lock"))?;
            // On Windows one that is held cannot be opened at all.
            std::fs::File::options().read(true).write(true).open(lock).ok()?.try_lock().ok()
        });
    };
    for (press, ends) in [("deny", "failed"), ("allow", "done")] {
        let began = app.asks(json!({"type": "phone_flow_run", "id": "schedule:notes"}));
        assert!(began["run"].is_string(), "{began}");
        let asked = p.asked();
        assert!(asked.words().contains("write the notes"));
        asked.runs("echo made > notes.txt");
        p.asked().says("I may not.");
        let waits = runs("waiting");
        let_go();
        assert_eq!(waits["run"], began["run"]);
        // Its row in the list has the question too, and opens the same sheet.
        let at = format!("j:schedule:notes:{}", began["run"].as_str().expect("its run"));
        app.listed(&at, |r| r["state"] == "waiting" && r["ask"] == waits["ask"]);
        let sheet = app.opens(&at, &waits["ask"]);
        assert!(app.sheet(sheet, "open").to_string().contains("echo made > notes.txt"));
        assert!(!p.made("notes.txt"));
        app.press(sheet, press);
        if press == "allow" {
            // Allowed, the run goes on with its call.
            p.asked().runs("echo made > notes.txt");
            p.asked().says("Written.");
            app.sheet(sheet, "taken");
        }
        runs(ends);
        let_go();
        assert_eq!(p.made("notes.txt"), press == "allow");
    }
    p.not_asked();
    assert_eq!(app.shell.yeses().len(), 1);
}

// ---- the process ----

#[test]
fn the_process_stopped_and_started_again_in_a_turn_cuts_no_ides_and_the_phone_is_back_in_it() {
    let p = Place::on();
    let mut editor = p.editor();
    let at = row(&editor.session);
    let app = App::paired(&p, &ALL, None);
    editor.say(&json!({"type": "send", "text": "work"}));
    let asked = p.asked();
    app.listed(&at, |r| r["state"] == "working");
    app.follows(&at);
    app.shell.forget();
    let was = p.pid();
    p.kill();
    app.away();
    // The IDE sees to it that there is one: nobody starts it.
    wait("another process", || p.pid().filter(|pid| Some(*pid) != was));
    app.up();
    app.told(|m| m["type"] == "state" && m["row"] == at && m["running"] == true);
    asked.runs("echo made > made.txt");
    let ask = app.named("phone_ask");
    let sheet = app.opens(&at, &ask["id"]);
    app.press(sheet, "allow");
    app.sheet(sheet, "taken");
    p.asked().says("Made.");
    editor.until(|v| v["type"] == "turn_end" && v["ok"] == true);
    assert!(p.made("made.txt"));
    editor.ends();
}

/// The same with a session of the process' own: its program ends with the process, and the turn with it. Once the process
/// is there again the phone is back in the session, which is whole and takes words.
#[test]
fn the_process_stopped_in_the_turn_of_its_own_driver_leaves_a_session_that_goes_on() {
    let p = Place::on();
    let at = row(&p.session("The basket", "It is well."));
    let app = App::paired(&p, &ALL, None);
    app.follows(&at);
    app.sends(&at, "work", "k1", "now");
    let _asked = p.asked();
    app.listed(&at, |r| r["state"] == "working");
    app.shell.forget();
    p.kill();
    app.away();
    app.shell.forget();
    p.phone(&["on"]);
    app.shell.front(&app.engine, true);
    app.up();
    let state = app.told(|m| m["type"] == "state" && m["row"] == at && m["running"] == false);
    assert!(state["messages"].to_string().contains("work"), "{state}");
    app.sends(&at, "and on", "k2", "now");
    let asked = p.asked();
    assert_eq!(asked.words(), "and on");
    asked.says("Done.");
    app.told(|m| m["type"] == "turn_end" && m["ok"] == true);
}

/// The CA of a private Arena: its number is said on the computer as the app shows it.
#[test]
fn the_ca_this_computer_trusts_for_its_arena_is_named_by_its_number() {
    let p = Place::off();
    let ca = concat!(env!("CARGO_MANIFEST_DIR"), "/../ca-net/tests/certs/ca.pem");
    let status = |json: bool| {
        let mut c = p.command();
        c.args(["phone", "status"]).args(json.then_some("--json")).env("ARENA_CA_CERT", ca);
        String::from_utf8(c.output().expect("runs").stdout).expect("words")
    };
    let number = "D9:83:12:54:87:5F:51:15:61:21:64:7C:C0:03:75:94:50:D1:83:4F:54:AD:99:BC:AF:B8:22:70:BA:FA:32:98";
    assert!(status(false).contains(&format!("Arena's CA  SHA-256 {number}")), "{}", status(false));
    let said: Value = serde_json::from_str(&status(true)).expect("json");
    assert_eq!(said["arenaCa"], json!([number]));
    assert_eq!(p.status()["arenaCa"], json!([]), "none is named where there is none");
}

/// An update: another program lies where the one that runs was. What a phone has at work in a session of the process' own
/// ends first; then the newer one takes over, and the phone is back in the session with no word of its own.
#[test]
fn a_replaced_program_takes_over_once_the_phones_turn_is_over() {
    let mut p = Place::off();
    p.program = p.copied(if cfg!(windows) { "own.exe" } else { "own" });
    p.phone(&["on"]);
    let at = row(&p.session("The basket", "It is well."));
    let app = App::paired(&p, &ALL, None);
    app.follows(&at);
    app.sends(&at, "work", "k1", "now");
    let asked = p.asked();
    app.listed(&at, |r| r["state"] == "working");
    let was = p.pid();
    let newer = p.copied("newer");
    let file = std::fs::File::options().read(true).append(cfg!(windows)).open(&newer).expect("opened");
    file.set_modified(SystemTime::now() + Duration::from_secs(3600)).expect("another time");
    drop(file);
    if cfg!(windows) {
        std::fs::rename(&p.program, p.home.path().join("old.exe")).expect("moved away");
    }
    std::fs::rename(&newer, &p.program).expect("in its place");
    // Spoken to it looks at its program: it stays for the turn, which goes on to its end.
    p.status();
    asked.runs("echo made > made.txt");
    let ask = app.named("phone_ask");
    let sheet = app.opens(&at, &ask["id"]);
    app.press(sheet, "allow");
    app.sheet(sheet, "taken");
    let asked = p.asked();
    assert!(p.made("made.txt"));
    p.status();
    assert_eq!(p.pid(), was);
    app.shell.forget();
    asked.says("Made.");
    app.told(|m| m["type"] == "turn_end" && m["ok"] == true);
    // Before the newer one is there: the app comes back to it by itself, and is told the state once.
    app.shell.forget();
    wait("the newer one is there", || {
        let _ = p.command().args(["phone", "status"]).output();
        p.pid().filter(|pid| Some(*pid) != was)
    });
    app.shell.front(&app.engine, true);
    app.told(|m| m["type"] == "state" && m["row"] == at);
    app.sends(&at, "and on", "k2", "now");
    assert_eq!(p.asked().words(), "and on");
}

/// The word `stop`, as an update or a newer program says it, with phones still on: what a phone has at work goes on, and
/// the process ends once it is over.
#[test]
fn the_word_stop_with_phones_on_waits_for_the_phones_work() {
    let p = Place::on();
    let at = row(&p.session("The basket", "It is well."));
    let app = App::paired(&p, &ALL, None);
    app.follows(&at);
    app.sends(&at, "work", "k1", "now");
    let asked = p.asked();
    app.listed(&at, |r| r["state"] == "working");
    let was = p.pid();
    let said = Person::line(&p, json!({"verb": "stop"})).expect("it is there").read();
    assert_eq!((&said["ok"], &said["works"]), (&json!(true), &json!(true)), "{said}");
    // It hears and answers on, and the turn with it.
    app.sends(&at, "and then this", "k2", "after");
    app.told(|m| m["type"] == "queued" && m["key"] == "k2");
    asked.says("Done.");
    app.told(|m| m["type"] == "turn_end" && m["ok"] == true);
    p.asked().says("That too.");
    wait("it ends by itself", || (p.pid() != was).then_some(()));
}

/// An update by a package manager is both: the word `stop` as the old program is taken away, then another program in its
/// place. The process that stayed for the phone's work makes room for the newer one once that is over, as it does with no
/// word said: else nothing would answer phones after such an update until the next login.
#[test]
fn a_stop_and_then_another_program_is_an_update_and_the_newer_one_takes_over() {
    let mut p = Place::off();
    p.program = p.copied(if cfg!(windows) { "own.exe" } else { "own" });
    p.phone(&["on"]);
    let at = row(&p.session("The basket", "It is well."));
    let app = App::paired(&p, &ALL, None);
    app.follows(&at);
    app.sends(&at, "work", "k1", "now");
    let asked = p.asked();
    app.listed(&at, |r| r["state"] == "working");
    let was = p.pid();
    let said = Person::line(&p, json!({"verb": "stop"})).expect("it is there").read();
    assert_eq!(said["works"], true, "{said}");
    let newer = p.copied("newer");
    let file = std::fs::File::options().read(true).append(cfg!(windows)).open(&newer).expect("opened");
    file.set_modified(SystemTime::now() + Duration::from_secs(3600)).expect("another time");
    drop(file);
    if cfg!(windows) {
        std::fs::rename(&p.program, p.home.path().join("old.exe")).expect("moved away");
    }
    std::fs::rename(&newer, &p.program).expect("in its place");
    p.status();
    assert_eq!(p.pid(), was, "it stays for the turn");
    app.shell.forget();
    asked.says("Done.");
    app.told(|m| m["type"] == "turn_end" && m["ok"] == true);
    app.shell.forget();
    // Nobody starts it here: the old one does, as it goes.
    wait("the newer one is there", || p.pid().filter(|pid| Some(*pid) != was));
    app.shell.front(&app.engine, true);
    app.told(|m| m["type"] == "state" && m["row"] == at);
}

/// The setting written by hand, with nobody to say it to the process: it finds that by itself, nothing listens any more,
/// and what the phone had at work ends with it. It glances at the file every two seconds and looks at all else once a
/// minute: that it was the glance is seen by half of that minute, a time no machine needs for it.
#[test]
fn phones_switched_off_in_the_settings_file_alone_end_it() {
    let p = Place::on();
    let at = row(&p.session("The basket", "It is well."));
    let app = App::paired(&p, &ALL, None);
    app.follows(&at);
    app.sends(&at, "work", "k1", "now");
    let _asked = p.asked();
    app.shell.forget();
    let since = std::time::Instant::now();
    p.sets("phone.enabled", json!(false));
    assert!(app.away()["top"].as_str().is_some_and(|t| t.contains("Phones are switched off")));
    wait("nothing listens", || p.instance().is_none().then_some(()));
    let took = since.elapsed();
    assert!(took < Duration::from_secs(30), "it waited for its look once a minute: {took:?}");
}

#[test]
fn a_session_the_phone_has_is_opened_by_its_name_in_a_terminal_between_turns_alone() {
    let p = Place::on();
    let id = p.session("The basket", "It is well.");
    let at = row(&id);
    let app = App::paired(&p, &ALL, None);
    app.follows(&at);
    app.sends(&at, "from afar", "k1", "now");
    let asked = p.asked();
    app.listed(&at, |r| r["state"] == "working");
    let open = || {
        let mut c = p.command();
        // No window in a test, on any system: over SSH the command to type is said.
        c.args(["sessions", "--open", &id]).env("SSH_CONNECTION", "a test");
        c.stdin(std::process::Stdio::null()).output().expect("runs")
    };
    let no = open();
    assert!(!no.status.success() && String::from_utf8_lossy(&no.stderr).contains("A phone works in it"), "{no:?}");
    asked.says("Done.");
    app.told(|m| m["type"] == "turn_end" && m["ok"] == true);
    let said = wait("it may be opened", || Some(open()).filter(|o| o.status.success()));
    assert!(String::from_utf8_lossy(&said.stdout).contains(&id), "{said:?}");
    // The command it says takes it from the phone, which reads it on.
    app.shell.forget();
    let (mut pty, _shown) = p.terminal(&["typed there", "--resume", &id]);
    let asked = p.asked();
    assert_eq!(asked.words(), "typed there");
    let left = app.named("phone_leave");
    assert!(left["why"].is_string(), "{left}");
    asked.says("Done there.");
    pty.stop();
}

#[test]
fn phones_switched_off_say_so_and_end_what_was_the_phones_own() {
    let p = Place::on();
    let id = p.session("The basket", "It is well.");
    let at = row(&id);
    let app = App::paired(&p, &ALL, None);
    app.follows(&at);
    app.sends(&at, "work", "k1", "now");
    let _asked = p.asked();
    app.shell.forget();
    p.phone(&["off"]);
    assert!(app.away()["top"].as_str().is_some_and(|t| t.contains("Phones are switched off")));
    assert_eq!(p.status()["process"], Value::Null);
    // Its session's program ended with it, and an IDE has it at once.
    let mut editor = p.editor();
    editor.say(&json!({"type": "session_resume", "id": id}));
    editor.until(|v| v["type"] == "state" && v["session"] == json!(id));
    editor.ends();
    // On again, the phone comes back to it by itself.
    app.shell.forget();
    p.phone(&["on"]);
    app.shell.front(&app.engine, true);
    app.up();
    app.told(|m| m["type"] == "state" && m["row"] == at);
}

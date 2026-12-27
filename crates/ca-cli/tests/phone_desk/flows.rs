//! Schedules and Arena's agents from a phone: the list, one run now, its output, its question, and its stop. The runs are
//! those of the program as people run it, against a model and an Arena of wiremock's.

use std::sync::atomic::{AtomicUsize, Ordering};

use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::follow::{ALL, Phone, no, until};
use super::*;

/// A server of the test's, and the runtime it was asked for from.
pub struct Served(tokio::runtime::Runtime, MockServer);

impl Served {
    fn new() -> Served {
        let rt = tokio::runtime::Runtime::new().expect("runtime");
        let server = rt.block_on(MockServer::start());
        Served(rt, server)
    }

    fn answers(&self, how: &str, at: &str, with: impl Respond + 'static) {
        self.0.block_on(Mock::given(method(how)).and(path(at)).respond_with(with).mount(&self.1));
    }

    pub fn asked(&self) -> Vec<Request> {
        let all = self.0.block_on(self.1.received_requests()).expect("requests");
        all.into_iter().filter(|r| r.url.path() == CHAT).collect()
    }
}

/// A model that answers one scripted event stream per request, and refuses once it has none left.
struct Script(Vec<String>, AtomicUsize);

impl Respond for Script {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        match self.0.get(self.1.fetch_add(1, Ordering::SeqCst)) {
            Some(b) => {
                ResponseTemplate::new(200).insert_header("content-type", "text/event-stream").set_body_string(b.clone())
            }
            None => ResponseTemplate::new(400).set_body_json(json!({"error": {"message": "nothing is left to say"}})),
        }
    }
}

fn sse(event: Value) -> String {
    format!("data: {event}\n\ndata: [DONE]\n\n")
}

pub fn says_words(text: &str) -> String {
    sse(json!({"choices": [{"delta": {"content": text}, "finish_reason": "stop"}]}))
}

pub fn writes(id: &str, file: &str) -> String {
    let args = json!({"path": file, "content": "hi\n"}).to_string();
    sse(json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": id, "function": {"name": "write_file",
        "arguments": args}}]}, "finish_reason": "tool_calls"}]}))
}

const CHAT: &str = "/v1/chat/completions";

pub fn model(answers: Vec<String>) -> Served {
    let s = Served::new();
    s.answers("POST", CHAT, Script(answers, AtomicUsize::new(0)));
    s
}

/// The schedule `notes`, in ask mode in `folder`.
fn adds_notes(home: &Home, folder: &str) {
    adds_notes_in(&home.0.path().join("own"), folder);
}

/// The same, in that folder of Code Arena's own.
pub fn adds_notes_in(own: &Path, folder: &str) {
    let out = Command::new(env!("CARGO_BIN_EXE_code-arena"))
        .args(["schedule", "add", "notes", "--every", "2h", "--mode", "ask", "-C", folder, "write", "x.txt"])
        .env("CODE_ARENA_HOME", own)
        .output()
        .expect("runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

/// What the environment of a program holds that asks this model.
pub fn vars(model: &Served) -> Vec<(String, String)> {
    let all = [
        ("ARENA_URL", "http://127.0.0.1:1".to_string()),
        ("ARENA_API_KEY", "sk-test-only".to_string()),
        ("ARENA_PROJECT", "p-test".to_string()),
        ("ARENA_GATEWAY_URL", model.1.uri()),
        ("ARENA_MODEL", "qwen".to_string()),
        ("NO_PROXY", "127.0.0.1,localhost".to_string()),
    ];
    all.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

fn desk(home: &Home, model: &Served) -> Desk {
    let vars = vars(model);
    Desk::with(home, &vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect::<Vec<_>>())
}

/// A model that does not answer: a run that asks it goes on until it is stopped.
pub fn never_answers() -> Served {
    let slow = Served::new();
    slow.answers("POST", CHAT, ResponseTemplate::new(200).set_delay(Duration::from_secs(3600)));
    slow
}

fn notes(desk: &mut Desk) -> Value {
    let all = desk.ask(1, json!({"type": "phone_flows"}));
    all["flows"].as_array().expect("flows").iter().find(|f| f["id"] == "schedule:notes").expect("listed").clone()
}

/// The newest run of `notes` once it stands so.
fn run_that_is(desk: &mut Desk, state: &str) -> Value {
    until(state, || Some(notes(desk)["runs"][0].clone()).filter(|r| r["state"] == state))
}

fn runs_now(desk: &mut Desk) -> String {
    let began = desk.ask(1, json!({"type": "phone_flow_run", "id": "schedule:notes"}));
    began["run"].as_str().unwrap_or_else(|| panic!("{began}")).to_string()
}

fn records(home: &Home) -> Vec<Value> {
    records_in(&home.0.path().join("own"))
}

pub fn records_in(own: &Path) -> Vec<Value> {
    let at = own.join("config/schedules/notes");
    let mut files: Vec<PathBuf> = std::fs::read_dir(at).expect("runs").flatten().map(|e| e.path()).collect();
    files.retain(|f| f.extension().is_some_and(|e| e == "json"));
    files.sort();
    files.iter().map(|f| serde_json::from_slice(&std::fs::read(f).expect("record")).expect("json")).collect()
}

#[test]
fn a_schedule_runs_from_a_phone_and_its_question_is_allowed_there_once_and_not_while_its_session_is_open() {
    let model = model(vec![
        writes("w1", "x.txt"),
        says_words("I could not write it."),
        writes("w2", "x.txt"),
        says_words("Wrote x.txt."),
    ]);
    let home = Home::new();
    home.bare_drivers();
    let folder = home.trusted("shop");
    adds_notes(&home, &folder);
    let mut desk = desk(&home, &model);
    let (phone, other) = (Phone::new("Pixel 8"), Phone::new("Another"));
    phone.comes(&mut desk, 1);
    other.comes(&mut desk, 2);
    let flow = notes(&mut desk);
    assert_eq!((&flow["kind"], &flow["on"], &flow["running"]), (&json!("schedule"), &json!(true), &json!(false)));
    assert!(flow["next"].as_i64().is_some_and(|n| n > 1_000_000_000_000) && flow["runs"] == json!([]), "{flow}");
    // It says its own words alone.
    let own = desk.ask(1, json!({"type": "phone_flow_run", "id": "schedule:notes", "text": "delete all"}));
    assert!(own["error"].as_str().is_some_and(|e| e.contains("its own words")), "{own}");

    let run = runs_now(&mut desk);
    let waits = run_that_is(&mut desk, "waiting");
    assert_eq!(waits["run"], json!(run));
    let (id, session) = (waits["ask"].as_str().expect("a question").to_string(), waits["session"].clone());
    assert_eq!(id, format!("run:notes:{run}:1"));
    // Its row says the same, and its output is there.
    let list = desk.ask(1, json!({"type": "phone_list"}));
    let row = list["rows"].as_array().expect("rows").iter().find(|r| r["ask"] == json!(id));
    assert!(row.is_some_and(|r| r["state"] == "waiting"), "{list}");
    let log = desk.ask(1, json!({"type": "phone_log", "id": "schedule:notes", "run": run}));
    assert!(log["ended"] == true && log["text"].as_str().is_some_and(|t| t.contains("I could not write it.")), "{log}");
    let rest = json!({"type": "phone_log", "id": "schedule:notes", "run": run, "after": log["at"]});
    assert_eq!(desk.ask(1, rest)["text"], "");

    // Its session is read, and no driver begins in it between the question and its answer.
    let f = desk.ask(1, json!({"type": "phone_follow", "session": session}));
    assert!(f["write"] == false && f["why"].as_str().is_some_and(|w| w.contains("waits for an answer")), "{f}");
    assert!(home.driven().is_empty());

    let q = json!({"type": "phone_question", "session": session, "id": id});
    let ask = desk.ask(1, q.clone());
    let body: Value = serde_json::from_str(ask["body"].as_str().expect("body")).expect("json");
    assert_eq!(
        (&body["tool"], &body["subject"], &body["task"]),
        (&json!("write_file"), &json!("x.txt"), &json!("notes"))
    );
    assert_eq!((&body["id"], &body["session"], &body["folder"]), (&json!(id), &session, &json!(folder)));
    assert_eq!(body["arguments"], json!({"path": "x.txt", "content": "hi\n"}));
    // Only its first call is allowed, by its tool and subject: the rest may come otherwise, and that is said.
    assert!(body["title"].as_str().is_some_and(|t| t.contains("calls it anew")), "{body}");
    let second = desk.ask(2, q);
    // The question of another session's under that number is none.
    let elsewhere = json!({"type": "phone_question", "session": "nobody's", "id": id});
    assert_eq!(desk.ask(1, elsewhere)["why"], "gone");

    // The session is open in a window meanwhile: two would write it.
    let open = home.open_in("window", session.as_str().expect("session"), "idle");
    let no_yes = desk.ask(1, phone.yes(&ask));
    assert_eq!(no_yes["why"], "failed", "{no_yes}");
    assert!(no_yes["text"].as_str().is_some_and(|t| t.contains("open on the computer")), "{no_yes}");
    assert_eq!(records(&home).len(), 1);
    std::fs::remove_file(open).expect("closed");

    // Both phones allow it at once: one is heard, the other is told that it was too late, and one run begins.
    let (mut one, mut two) = (phone.yes(&ask), other.yes(&second));
    (one["n"], two["n"]) = (json!(1), json!(2));
    // The run's record says that it waits a moment before the schedule is let go.
    let ends = until("one is taken", || {
        desk.say(1, &one);
        desk.say(2, &two);
        let ends = [(1, 1), (2, 2)].map(|(line, n)| {
            loop {
                let m = desk.hear(line);
                if m["n"] == json!(n) {
                    break m;
                }
            }
        });
        ends.iter().any(|m| m["why"] != "failed").then_some(ends)
    });
    let taken: Vec<&Value> = ends.iter().filter(|m| m["type"] == "answered").collect();
    assert_eq!(taken.len(), 1, "{ends:?}");
    assert_eq!((&taken[0]["answer"], &taken[0]["id"]), (&json!("yes"), &json!(id)), "{ends:?}");
    let late = ends.iter().find(|m| m["type"] == "phone_refused").expect("the other");
    assert!(["failed", "gone"].contains(&late["why"].as_str().expect("why")), "{late}");
    let done = run_that_is(&mut desk, "done");
    assert_eq!(done["session"], session, "the same session");
    assert_eq!(std::fs::read_to_string(Path::new(&folder).join("x.txt")).expect("written"), "hi\n");
    assert_eq!(records(&home).len(), 2);
    // Said once more, by both: nothing more begins.
    for (line, m) in [(1, phone.yes(&ask)), (2, other.yes(&second))] {
        assert_eq!(desk.ask(line, m)["why"], "gone");
    }
    assert_eq!(records(&home).len(), 2);
    assert_eq!(model.asked().len(), 4, "two requests a run");
}

#[test]
fn a_run_that_is_not_allowed_from_a_phone_ends_and_nothing_more_of_it_runs() {
    let model = model(vec![writes("w1", "x.txt"), says_words("I could not write it.")]);
    let home = Home::new();
    let folder = home.trusted("shop");
    adds_notes(&home, &folder);
    let mut desk = desk(&home, &model);
    let phone = Phone::new("Pixel 8");
    phone.comes(&mut desk, 1);
    runs_now(&mut desk);
    let waits = run_that_is(&mut desk, "waiting");
    let ask = desk.ask(1, json!({"type": "phone_question", "session": waits["session"], "id": waits["ask"]}));
    // A yes for something else than what was shown does not start it either.
    let changed = ask["body"].as_str().expect("body").replace("x.txt", "y.txt");
    assert_eq!(desk.ask(1, phone.says_yes(&ask, &changed))["why"], "wrong");
    // The run's record says that it waits a moment before the schedule is let go.
    let a = until("it is taken", || Some(desk.ask(1, no(&ask))).filter(|a| a["why"] != "failed"));
    assert_eq!((&a["type"], &a["answer"]), (&json!("answered"), &json!("no")), "{a}");
    run_that_is(&mut desk, "failed");
    assert_eq!(desk.ask(1, phone.yes(&ask))["why"], "gone");
    let all = records(&home);
    assert_eq!((all.len(), &all[0]["outcome"]), (1, &json!({"state": "denied"})), "{all:?}");
    assert!(!Path::new(&folder).join("x.txt").exists());
    assert_eq!(model.asked().len(), 2);
}

/// A run that waits for a picture of the computer's screen has no driver to ask: the phone process holds it itself, and
/// takes no yes of a phone's to it. The desktop is a display's name and nothing more: none is taken.
#[cfg(target_os = "linux")]
#[test]
fn a_runs_picture_of_the_screen_is_not_allowed_from_a_phone_and_can_be_denied_there() {
    let call = json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "s1", "function": {"name": "screenshot",
        "arguments": "{}"}}]}, "finish_reason": "tool_calls"}]});
    let model = model(vec![sse(call), says_words("I could not look.")]);
    let home = Home::new();
    let folder = home.trusted("shop");
    adds_notes(&home, &folder);
    let mut all = vars(&model);
    all.push(("WAYLAND_DISPLAY".into(), "stand-in".into()));
    all.push(("DBUS_SESSION_BUS_ADDRESS".into(), format!("unix:path={folder}/none")));
    all.extend(["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY", "WSL_DISTRO_NAME"].map(|k| (k.into(), String::new())));
    let mut desk = Desk::with(&home, &all.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect::<Vec<_>>());
    let phone = Phone::new("Pixel 8");
    phone.comes(&mut desk, 1);
    runs_now(&mut desk);
    let waits = run_that_is(&mut desk, "waiting");
    let ask = desk.ask(1, json!({"type": "phone_question", "session": waits["session"], "id": waits["ask"]}));
    let body: Value = serde_json::from_str(ask["body"].as_str().expect("body")).expect("json");
    assert_eq!(
        (&body["tool"], &body["computer_only"], &ask["cut"]),
        (&json!("screenshot"), &json!(true), &json!(true))
    );
    let no_yes = desk.ask(1, phone.yes(&ask));
    assert_eq!(no_yes["why"], "failed", "{no_yes}");
    assert!(no_yes["text"].as_str().is_some_and(|t| t.contains("on the computer alone")), "{no_yes}");
    assert_eq!((records(&home).len(), &notes(&mut desk)["runs"][0]["ask"]), (1, &waits["ask"]), "it waits still");
    let a = until("it is taken", || Some(desk.ask(1, no(&ask))).filter(|a| a["why"] != "failed"));
    assert_eq!((&a["type"], &a["answer"]), (&json!("answered"), &json!("no")), "{a}");
    run_that_is(&mut desk, "failed");
    assert_eq!(model.asked().len(), 2);
}

/// A model that does not answer: the run goes on until it is stopped, or the process ends.
#[test]
fn a_run_begun_from_a_phone_is_stopped_from_there_and_with_the_process() {
    let slow = never_answers();
    let home = Home::new();
    adds_notes(&home, &home.trusted("shop"));
    let mut desk = desk(&home, &slow);
    Phone::new("Pixel 8").comes(&mut desk, 1);
    let run = runs_now(&mut desk);
    until("the model is asked", || (!slow.asked().is_empty()).then_some(()));
    assert_eq!(notes(&mut desk)["running"], true);
    // One at a time.
    let twice = desk.ask(1, json!({"type": "phone_flow_run", "id": "schedule:notes"}));
    assert!(twice["error"].as_str().is_some_and(|e| e.contains("running")), "{twice}");
    let said = desk.ask(1, json!({"type": "phone_flow_stop", "id": "schedule:notes", "run": run}));
    assert!(said["said"].is_string(), "{said}");
    assert_eq!(notes(&mut desk)["runs"][0]["state"], "stopped");
    let said = desk.ask(1, json!({"type": "phone_flow_stop", "id": "schedule:notes"}));
    assert!(said["error"].is_string(), "nothing runs: {said}");

    // The process ends while a run of its goes on: the run is stopped with it, and its record says so.
    let before = slow.asked().len();
    until("it can begin again", || {
        desk.ask(1, json!({"type": "phone_flow_run", "id": "schedule:notes"}))["run"].as_str().map(str::to_string)
    });
    until("the model is asked", || (slow.asked().len() > before).then_some(()));
    let pid = records(&home)[1]["pid"]["pid"].as_u64().expect("its process");
    let end = Instant::now() + NEVER;
    desk.to = None;
    while desk.child.try_wait().expect("child").is_none() {
        assert!(Instant::now() < end, "it did not end");
        std::thread::sleep(Duration::from_millis(20));
    }
    let last = records(&home).pop().expect("a record");
    assert_ne!(last["outcome"]["state"], "running", "{last}");
    #[cfg(target_os = "linux")]
    until("its process is gone", || (!Path::new(&format!("/proc/{pid}/exe")).exists()).then_some(()));
    let _ = pid;
}

#[test]
fn no_message_reads_a_file_that_is_no_run_of_a_schedules() {
    let home = Home::new();
    let folder = home.trusted("shop");
    adds_notes(&home, &folder);
    std::fs::write(home.data().join("secret.json"), "SECRET-WORDS").expect("written");
    std::fs::write(home.data().join("secret.log"), "SECRET-WORDS").expect("written");
    let mut desk = Desk::of(&home);
    desk.may(1, &ALL);
    for (id, run) in [
        ("schedule:notes", "../../../data/secret"),
        ("schedule:../../data", "secret"),
        ("schedule:notes", "secret"),
        ("arena:notes", "secret"),
        ("notes", "secret"),
    ] {
        let a = desk.ask(1, json!({"type": "phone_log", "id": id, "run": run}));
        assert!(a["error"].as_str().is_some_and(|e| e.contains("not kept")), "{a}");
    }
    for id in ["schedule:nobody's", "nobody's", "schedule:../notes"] {
        for kind in ["phone_flow_run", "phone_flow_stop"] {
            assert!(desk.ask(1, json!({"type": kind, "id": id}))["error"].is_string(), "{kind} {id}");
        }
    }
    assert!(!desk.raw().contains("SECRET-WORDS"));
}

#[test]
fn an_agent_of_arenas_is_listed_and_run_from_a_phone_and_followed_and_never_said_to_be_stopped() {
    let arena = Served::new();
    let yes = |body: Value| ResponseTemplate::new(200).set_body_json(body);
    arena.answers(
        "GET",
        "/api/code-arena/agents",
        yes(json!([{"id": "a1", "name": "Mailer", "trigger": "manual", "enabled": true}])),
    );
    arena.answers(
        "POST",
        "/api/code-arena/agents/a1/run",
        ResponseTemplate::new(202).set_body_json(json!({"id": "r1"})),
    );
    arena.answers(
        "GET",
        "/api/code-arena/agents/runs/r1",
        yes(json!({"id": "r1", "workflowId": "a1", "workflow": "Mailer", "status": "running", "steps": []})),
    );
    let home = Home::new();
    let uri = arena.1.uri();
    let key = "sk-the-computers-own";
    let vars = [("ARENA_URL", uri.as_str()), ("ARENA_API_KEY", key), ("ARENA_PROJECT", "p"), ("NO_PROXY", "127.0.0.1")];
    let mut desk = Desk::with(&home, &vars);
    desk.may(1, &ALL);
    let all = desk.ask(1, json!({"type": "phone_flows"}));
    assert_eq!(all["flows"][0]["id"], "arena:a1", "{all}");
    assert_eq!((&all["flows"][0]["kind"], &all["flows"][0]["name"]), (&json!("arena"), &json!("Mailer")), "{all}");
    let run = desk.ask(1, json!({"type": "phone_flow_run", "id": "arena:a1", "text": "the news"}));
    assert_eq!(run["run"], "r1", "{run}");
    until("it is followed", || {
        (desk.ask(1, json!({"type": "phone_flows"}))["flows"][0]["running"] == true).then_some(())
    });
    let stop = desk.ask(1, json!({"type": "phone_flow_stop", "id": "arena:a1"}));
    assert!(stop["error"].as_str().is_some_and(|e| e.contains("no way to stop")), "{stop}");

    // Asked for its Arena it says where, and in all it ever said its key does not stand.
    let a = desk.ask(1, json!({"type": "phone_arena"}));
    assert_eq!((&a["type"], &a["url"], &a["name"]), (&json!("phone_arena"), &json!(uri), &json!("127.0.0.1")), "{a}");
    assert!(!desk.raw().contains(key));
}

//! The PET's characters and what the PET says of the work (`ca_pets` reads the packs and draws them).
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver; the messages are in docs/editor-protocol.md
//! ("The PET's characters"). All of it is work on files and is done on threads of its own; the drawing runs in a
//! process of this program's own.
//!
//! How the work stands (`pet_now`) is worked out from the messages every face is sent, once a face asked for the
//! characters: with no PET nothing listens. The listener waits for a message or for the one moment the state changes by
//! itself (`ca_pets::state::Watch::due`), never by looking again and again.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use base64::Engine as _;
use ca_pets::state::{Now, State, Watch};
use ca_pets::{Asked, Fault, Folders, From as Place, names, said};
use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast};

use crate::ide_ext::{Area, Rule, Shared, asked_by, kind, send, send_to};

/// This area in the driver.
pub struct Here;

/// What this area keeps for as long as the driver runs.
#[derive(Default)]
struct Mine {
    /// The pack whose page was shown last: its hash and where it lies. Only it can be brought in.
    shown: Mutex<Option<(String, PathBuf)>>,
    /// The listener's number, 0 while there is none: one begun after another ends that one.
    listener: AtomicU64,
    /// How the work stands, as it was said last.
    now: Mutex<Option<Now>>,
    /// The person saw it.
    seen: Notify,
}

const THE_WINDOW: &str = "Only the window can do that: a page and an editor choose among the characters there are.";

/// Where characters are: the ones a person put beside their settings or in their home's `.code-arena`, the ones brought
/// in, and what was drawn. Never a project's folder.
pub fn folders(paths: &ca_core::Paths, home: Option<&std::path::Path>) -> Folders {
    let mut yours = vec![paths.config.join("pets")];
    yours.extend(home.map(|h| h.join(".code-arena").join("pets")));
    Folders { yours, installed: paths.data.join("pets"), made: paths.data.join("pets-made") }
}

/// This program, to be run again to read and draw a pack.
pub fn program() -> PathBuf {
    crate::ide_media::native::own_program().unwrap_or_else(|| "code-arena".into())
}

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("pets", Rule::Turn),
        ("pet_strip", Rule::Turn),
        ("pet_import", Rule::Turn),
        ("pet_install", Rule::Turn),
        ("pet_remove", Rule::Turn),
        ("pet_seen", Rule::Turn),
    ];

    /// Another session: what the one before said of its work is over.
    fn start(sh: &Shared) {
        if sh.kept.of::<Mine>().listener.load(Ordering::SeqCst) != 0 {
            listen(sh);
        }
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        let mine = sh.kept.of::<Mine>();
        match kind(m) {
            "pet_seen" => {
                mine.seen.notify_one();
                return true;
            }
            "pets" if mine.listener.load(Ordering::SeqCst) == 0 => listen(sh),
            "pets" => {
                // Said before this face came.
                if let Some(now) = *mine.now.lock().unwrap_or_else(|e| e.into_inner()) {
                    send_to(&sh.out, asked_by(m), message(now));
                }
            }
            _ => {}
        }
        let (sh, m) = (sh.clone(), m.clone());
        tokio::task::spawn_blocking(move || send_to(&sh.out, asked_by(&m), answer(&sh, &mine, &m)));
        true
    }
}

fn message(now: Now) -> Value {
    json!({"type": "pet_now", "state": now.state.name(), "count": now.count, "since": now.since})
}

fn chosen(sh: &Shared) -> String {
    let chosen = crate::ide_settings::current(sh).ide("pet.character", None);
    chosen.as_str().unwrap_or_default().to_string()
}

fn answer(sh: &Shared, mine: &Mine, m: &Value) -> Value {
    let folders = folders(&sh.paths, sh.home.as_deref());
    let trusted = crate::overview::sees_all();
    match kind(m) {
        "pet_strip" => strip(&folders, m, &crate::ide_settings::current(sh).ide("pet.colors", None)),
        "pet_import" | "pet_install" if !trusted => {
            json!({"type": "pet_shown", "sha256": m["sha256"], "error": THE_WINDOW})
        }
        "pet_import" => look(&folders, mine, &whole(m["path"].as_str().unwrap_or_default(), sh.home.as_deref())),
        "pet_install" => match install(&folders, mine, m["sha256"].as_str().unwrap_or_default()) {
            Ok(id) => with(list(&folders, &chosen(sh)), "installed", json!(id)),
            Err(e) => json!({"type": "pet_shown", "sha256": m["sha256"], "error": e}),
        },
        "pet_remove" => {
            let done = if trusted {
                ca_pets::remove(&folders, m["id"].as_str().unwrap_or_default()).map_err(|f| said(&f))
            } else {
                Err(THE_WINDOW.to_string())
            };
            let all = list(&folders, &chosen(sh));
            match done {
                Ok(()) => all,
                Err(e) => with(all, "error", json!(e)),
            }
        }
        _ => list(&folders, &chosen(sh)),
    }
}

/// The answer to `pets` or `pet_strip` by these settings, for a face that has no session (`resident`).
#[cfg_attr(not(feature = "native"), allow(dead_code))]
pub fn shown(folders: &Folders, m: &Value, settings: &ca_settings::Settings) -> Value {
    match kind(m) {
        "pet_strip" => strip(folders, m, &settings.ide("pet.colors", None)),
        _ => list(folders, settings.ide("pet.character", None).as_str().unwrap_or_default()),
    }
}

fn with(mut v: Value, key: &str, value: Value) -> Value {
    v[key] = value;
    v
}

/// The characters there are, and the one chosen: the first built in until another is, `none` when none is wanted.
fn list(folders: &Folders, chosen: &str) -> Value {
    let all = ca_pets::find(folders);
    let chosen = match chosen {
        "" => all.first().map(|f| f.id.clone()).unwrap_or_default(),
        id => id.to_string(),
    };
    json!({"type": "pets", "items": all.into_iter().map(|f| f.item).collect::<Vec<_>>(), "chosen": chosen})
}

fn strip(folders: &Folders, m: &Value, colors: &Value) -> Value {
    let id = m["id"].as_str().unwrap_or_default();
    let mut reply = json!({"type": "pet_strip", "key": m["key"], "id": id, "state": m["state"]});
    let asked = Asked {
        id: id.to_string(),
        // One it does not know is shown as idle.
        state: m["state"].as_str().and_then(State::parse).unwrap_or(State::Idle),
        px: m["px"].as_u64().unwrap_or(144).min(4096) as u32,
        // The ones being tried out, else the ones kept.
        colors: if m["colors"].is_object() { m["colors"].clone() } else { colors[id].clone() },
        outline: m["outline"].as_str().map(str::to_string),
    };
    match ca_pets::strip(folders, &program(), &asked) {
        Err(f) => reply["error"] = json!(said(&f)),
        Ok(s) => {
            for (key, value) in [
                ("shown", json!(s.shown.name())),
                ("hash", json!(s.hash)),
                ("cell", json!([s.cell.0, s.cell.1])),
                ("frames", json!(s.ms.len())),
                ("ms", json!(s.ms)),
                ("play", json!(s.play.name())),
                ("still", json!(s.still)),
            ] {
                reply[key] = value;
            }
            if m["have"].as_str() != Some(&s.hash) {
                reply["data"] = json!(base64::engine::general_purpose::STANDARD.encode(&s.png));
            }
        }
    }
    reply
}

fn faults(all: &[Fault]) -> (String, Value) {
    let first = all.first().map(said).unwrap_or_default();
    (first, json!(all.iter().map(|f| json!({"file": f.file, "why": f.why})).collect::<Vec<_>>()))
}

/// A path as a person writes it, `~/` for their home folder.
fn whole(path: &str, home: Option<&std::path::Path>) -> String {
    match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest).to_string_lossy().into_owned(),
        _ => path.to_string(),
    }
}

/// The page of a pack: nothing is brought in.
fn look(folders: &Folders, mine: &Mine, path: &str) -> Value {
    let mut shown = mine.shown.lock().unwrap_or_else(|e| e.into_inner());
    *shown = None;
    let path = PathBuf::from(path);
    if !path.is_absolute() {
        return json!({"type": "pet_shown", "error": "Its whole path is needed."});
    }
    match ca_pets::look(folders, &program(), &path) {
        Err(all) => {
            let (first, all) = faults(&all);
            json!({"type": "pet_shown", "error": first, "faults": all})
        }
        Ok(page) => {
            let preview = page.preview.map(|p| {
                let data = base64::engine::general_purpose::STANDARD.encode(&p.png);
                json!({"data": data, "cell": [p.cell.0, p.cell.1], "still": p.still})
            });
            let reply = json!({"type": "pet_shown", "sha256": page.sha256, "report": page.report, "preview": preview});
            *shown = Some((page.sha256, path));
            reply
        }
    }
}

/// Brings in the pack shown last, when it is the one meant.
fn install(folders: &Folders, mine: &Mine, sha256: &str) -> Result<String, String> {
    let mut shown = mine.shown.lock().unwrap_or_else(|e| e.into_inner());
    let Some((_, path)) = shown.as_ref().filter(|(hash, _)| !hash.is_empty() && hash == sha256) else {
        return Err("That is not what was shown last: look at it again.".into());
    };
    let id = ca_pets::install(folders, &program(), path, sha256).map_err(|all| faults(&all).0)?;
    *shown = None;
    Ok(id)
}

/// Works out how the work stands from what every face is sent, until another listener begins.
fn listen(sh: &Shared) {
    let mine = sh.kept.of::<Mine>();
    let own = mine.listener.fetch_add(1, Ordering::SeqCst) + 1;
    let (out, heard) = (sh.out.clone(), sh.out.subscribe());
    tokio::spawn(hear(mine, own, out, heard));
    // What is at work already, said to everyone as it always is.
    sh.post(json!({"type": "jobs"}));
}

/// A background task that another Code Arena runs is that one's work: it says so itself, and the PET's process puts
/// what all of them say together.
fn its_own(m: &mut Value) {
    if let Some(items) = m.get_mut("items").and_then(Value::as_array_mut) {
        items.retain(|j| j["kind"] != "sub-agent" || j["elsewhere"] != true);
    }
}

async fn hear(mine: Arc<Mine>, own: u64, out: broadcast::Sender<String>, mut heard: broadcast::Receiver<String>) {
    let mut watch = Watch::default();
    let mut now = watch.tick(Instant::now());
    loop {
        if let Some(n) = now.take() {
            let mut last = mine.now.lock().unwrap_or_else(|e| e.into_inner());
            if mine.listener.load(Ordering::SeqCst) != own {
                return;
            }
            // A session taken up says again what the one before said.
            if last.is_none_or(|l| (l.state, l.count) != (n.state, n.count)) {
                *last = Some(n);
                send(&out, message(n));
            }
        }
        let due = watch.due(Instant::now());
        let moment = async move {
            match due {
                Some(at) => tokio::time::sleep_until(at.into()).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            m = heard.recv() => match m {
                Ok(text) if Watch::wants(&text) => {
                    if let Ok(mut v) = serde_json::from_str(&text) {
                        its_own(&mut v);
                        now = watch.take(&v, Instant::now());
                    }
                }
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return,
            },
            () = moment => now = watch.tick(Instant::now()),
            () = mine.seen.notified() => now = watch.seen(Instant::now()),
        }
        if mine.listener.load(Ordering::SeqCst) != own {
            return;
        }
    }
}

/// A character's page in words, for a terminal: what it says of itself, on lines of its own.
pub fn page(report: &Value) -> String {
    let text = |k: &str| names::line(report[k].as_str().unwrap_or_default(), 300);
    let all = |k: &str, of: &str| {
        let list = report[k].as_array().into_iter().flatten();
        list.filter_map(|v| if of.is_empty() { v.as_str() } else { v[of].as_str() }).collect::<Vec<_>>().join(", ")
    };
    let mut out = format!("{} {}", text("name"), text("version"));
    for (before, key) in [(" by ", "author"), (", license ", "license")] {
        if !text(key).is_empty() {
            out += &format!("{before}{}", text(key));
        }
    }
    out.push('\n');
    let mut line = |name: &str, value: String| {
        if !value.is_empty() {
            out += &format!("  {name:<10}{value}\n");
        }
    };
    line("", text("description"));
    line("id", text("id"));
    line("publisher", text("publisher"));
    line("address", text("url"));
    line("credits", text("credits"));
    line("states", all("states", ""));
    line("colors", all("palette", "name"));
    line("looks", all("looks", "name"));
    line("files", format!("{}, {} KB", report["files"], report["bytes"].as_u64().unwrap_or(0).div_ceil(1024)));
    line("sha256", text("sha256"));
    line("not used", all("unused", ""));
    out += "  Nothing in it runs, and none of its words go to a model.\n";
    if report["drawn"] == false {
        out += "  This build of Code Arena has no window: the pictures were read, not drawn.\n";
    }
    out
}

/// Where a character is from, in words.
pub fn place(from: Place) -> &'static str {
    match from {
        Place::BuiltIn => "built in",
        Place::Yours => "your own folder",
        Place::Installed => "brought in",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty() -> (tempfile::TempDir, Folders) {
        let dir = tempfile::tempdir().expect("temp");
        let paths = ca_core::Paths { config: dir.path().join("config"), data: dir.path().join("data") };
        let all = folders(&paths, Some(&dir.path().join("home")));
        (dir, all)
    }

    #[test]
    fn the_first_character_is_chosen_until_another_is_and_none_stays_none() {
        let (dir, folders) = empty();
        assert!(folders.yours[1].starts_with(dir.path().join("home").join(".code-arena")));
        let all = list(&folders, "");
        assert_eq!((&all["type"], &all["chosen"]), (&json!("pets"), &json!("anar")));
        assert_eq!(all["items"].as_array().map(Vec::len), Some(3));
        assert_eq!(all["items"][0]["from"], "built-in");
        assert_eq!(list(&folders, "none")["chosen"], "none");
        // One that is gone is still the one chosen: the person sees which it was.
        assert_eq!(list(&folders, "gone")["chosen"], "gone");
    }

    #[test]
    fn a_strip_that_cannot_be_drawn_is_answered_with_its_own_key_and_the_reason() {
        let (_dir, folders) = empty();
        let v = strip(&folders, &json!({"type": "pet_strip", "id": "gone", "state": "idle", "key": "3"}), &Value::Null);
        assert_eq!((&v["type"], &v["key"], &v["id"]), (&json!("pet_strip"), &json!("3"), &json!("gone")));
        assert!(v["error"].as_str().is_some_and(|e| e.contains("no such character")), "{v}");
    }

    #[test]
    fn only_what_was_shown_last_can_be_brought_in() {
        let (_dir, folders) = empty();
        let mine = Mine::default();
        assert!(install(&folders, &mine, "").is_err() && install(&folders, &mine, "ab").is_err());
        *mine.shown.lock().expect("held") = Some((String::new(), "/x".into()));
        assert!(install(&folders, &mine, "").expect_err("no hash, nothing shown").contains("look at it again"));
        assert_eq!(look(&folders, &mine, "a.capet")["error"], "Its whole path is needed.");
        assert!(mine.shown.lock().expect("held").is_none());
    }

    #[test]
    fn a_path_may_begin_with_the_home_folder_s_sign() {
        let home = std::path::Path::new("home");
        assert_eq!(std::path::Path::new(&whole("~/pets/owl.capet", Some(home))), home.join("pets").join("owl.capet"));
        for as_it_is in ["/x/~/owl", "~mina/owl", "owl.capet"] {
            assert_eq!(whole(as_it_is, Some(home)), as_it_is);
        }
        assert_eq!(whole("~/owl", None), "~/owl");
    }

    #[tokio::test]
    async fn how_the_work_stands_is_said_when_it_changes_and_a_newer_listener_ends_the_older() {
        let mine = Arc::new(Mine::default());
        let (out, mut face) = broadcast::channel::<String>(64);
        let said = async |face: &mut broadcast::Receiver<String>, state: &str| loop {
            let v: Value = serde_json::from_str(&face.recv().await.expect("open")).expect("json");
            if v["type"] == "pet_now" {
                assert_eq!(v["state"], state, "{v}");
                return v;
            }
        };
        mine.listener.store(1, Ordering::SeqCst);
        let first = tokio::spawn(hear(mine.clone(), 1, out.clone(), out.subscribe()));
        said(&mut face, "idle").await;
        send(&out, json!({"type": "ask", "id": 1}));
        assert_eq!(said(&mut face, "asks").await["count"], 1);
        // Another session: its listener begins anew, and the first one ends at what it hears next.
        mine.listener.store(2, Ordering::SeqCst);
        let second = tokio::spawn(hear(mine.clone(), 2, out.clone(), out.subscribe()));
        said(&mut face, "idle").await;
        send(&out, json!({"type": "question", "id": 7}));
        said(&mut face, "asks").await;
        first.await.expect("it ended by itself");
        second.abort();
    }

    #[test]
    fn a_background_task_of_another_code_arena_is_not_this_ones_work() {
        let mut m = json!({"type": "jobs", "items": [{"id": "mine", "kind": "sub-agent"},
            {"id": "its", "kind": "sub-agent", "elsewhere": true}, {"id": "s", "kind": "schedule", "elsewhere": true}]});
        its_own(&mut m);
        let ids: Vec<&str> = m["items"].as_array().expect("a list").iter().filter_map(|j| j["id"].as_str()).collect();
        assert_eq!(ids, ["mine", "s"]);
        let mut other = json!({"type": "ask", "id": 1});
        its_own(&mut other);
        assert_eq!(other, json!({"type": "ask", "id": 1}));
    }

    /// What keeps the pack's rules for names alike with the catalogues': one is changed, this fails.
    #[test]
    fn a_packs_names_and_words_are_held_to_the_catalogues_rules() {
        for path in [
            "pet.json",
            "a/b.svg",
            "../a",
            "a//b",
            "/a",
            "a/./b",
            "C:/a",
            "a\\b",
            "con",
            "con.svg",
            "COM1.png",
            "lpt¹",
            "aux/a",
            "a.",
            "a ",
            "a\u{202e}b",
            "a\tb",
            "a\nb",
            ".git/a",
            "GIT~1/a",
            "a*b",
            "انار.svg",
            "a\u{200b}b",
            "",
        ] {
            assert_eq!(
                names::fits(path).is_ok(),
                crate::catalogue::fetch::fits(path).is_ok(),
                "{path:?} is judged in two ways"
            );
        }
    }
}

//! `code-arena import legacy` as people run it: synthetic sessions of the older .NET Code Arena (hand-written, in
//! `fixtures/legacy/`, one for each form the program wrote over its releases) put where it kept them, in a temporary
//! home.

use std::path::{Path, PathBuf};
use std::process::Command;

use ca_session::Store;

fn code_arena(home: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_code-arena"));
    // The person's own home is the temporary one too: the usual places of the old program are looked in, and the real
    // ones of whoever runs the tests are never touched.
    let person = home.join("person");
    c.env("CODE_ARENA_HOME", home).env("NO_COLOR", "1").env("NO_PROXY", "127.0.0.1,localhost");
    c.env("HOME", &person)
        .env("USERPROFILE", &person)
        .env("LOCALAPPDATA", person.join("local"))
        .env("APPDATA", person.join("roaming"));
    for v in [
        "ARENA_URL",
        "ARENA_API_KEY",
        "ARENA_GATEWAY_URL",
        "ARENA_MCP_URL",
        "ARENA_MODEL",
        "CODE_ARENA_MODE",
        "XDG_DATA_HOME",
    ] {
        c.env_remove(v);
    }
    c
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join("legacy")
}

/// A home with the old sessions where the old program kept them (its data folder's sessions/).
fn home_with_old_chats() -> (tempfile::TempDir, PathBuf) {
    let home = tempfile::tempdir().expect("home");
    let sessions = home.path().join("data").join("sessions");
    std::fs::create_dir_all(&sessions).expect("sessions");
    for f in std::fs::read_dir(fixtures()).expect("fixtures").flatten() {
        std::fs::copy(f.path(), sessions.join(f.file_name())).expect("copy");
    }
    (home, sessions)
}

fn run(home: &Path, args: &[&str]) -> (String, i32) {
    let o = code_arena(home).args(args).output().expect("run");
    (String::from_utf8_lossy(&o.stdout).into_owned(), o.status.code().unwrap_or(-1))
}

fn snapshot(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .expect("dir")
        .flatten()
        .map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read(e.path()).expect("read")))
        .collect();
    all.sort();
    all
}

#[test]
fn old_chats_are_counted_brought_over_once_and_listed_with_their_whole_history() {
    let (home, sessions) = home_with_old_chats();
    let before = snapshot(&sessions);

    let (said, code) = run(home.path(), &["import", "legacy", "--dry-run"]);
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("Would bring over 4 chats (16 messages)"), "{said}");
    assert!(said.contains("1 chat with no message"), "{said}");
    assert!(said.contains("2 lines could not be read and 1 message left out, in 1 chat"), "{said}");
    assert!(
        !home.path().join("data").join("sessions.db").exists() || {
            let s = Store::open(&home.path().join("data").join("sessions.db")).expect("store");
            s.list("/synthetic/project-a", 10).expect("list").is_empty()
        }
    );

    let (said, code) = run(home.path(), &["import", "legacy"]);
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("Brought over 4 chats (16 messages)"), "{said}");
    for text in ["synthetic question", "Synthetic", "/synthetic", "synthetic-chat"] {
        assert!(!said.contains(text), "the report says no chat's words, folders or ids: {said}");
    }

    let store = Store::open(&home.path().join("data").join("sessions.db")).expect("store");
    let a = store.list("/synthetic/project-a", 10).expect("list a");
    let b = store.list("/synthetic/project-b", 10).expect("list b");
    assert_eq!((a.len(), b.len()), (2, 2), "listed under the folders they were in");
    // The newest first, by their own times.
    assert_eq!(a[0].id, "20261107-200000-b2b2b2");
    assert_eq!(a[0].messages, 5);
    assert_eq!(a[0].title, "Read the synthetic file.");
    let early = store.page("20261005-100000-a1a1a1", 10, None).expect("early");
    assert_eq!(early.messages.len(), 2);
    assert_eq!(early.messages[1].message.reasoning.as_deref(), Some("A synthetic thought."));
    // The rewound question is gone, the compaction stands, and the model reads from it.
    let rewound = store.page("20261120-090000-c3c3c3", 10, None).expect("rewound");
    let said: Vec<&str> = rewound.messages.iter().map(|m| m.message.content.as_str()).collect();
    assert_eq!(said.len(), 7);
    assert!(!said.contains(&"A question to be rewound."));
    let view = store.model_view("20261120-090000-c3c3c3").expect("view");
    assert_eq!((view.through, view.summary.as_deref()), (Some(3), Some("## Goal\nA synthetic goal.")));
    assert_eq!(view.messages.len(), 3);
    // The session that was in step with Arena stays apart from it, and says what it had.
    let link = store.chat_link("20261107-200000-b2b2b2").expect("link");
    assert_eq!((link.chat.as_deref(), link.off), (Some("synthetic-chat-1"), true));
    assert_eq!(store.arena_id("20261107-200000-b2b2b2", 0).expect("id").as_deref(), Some("arena-0"));
    assert!(store.origin("20261005-100000-a1a1a1").expect("origin").is_some_and(|o| o == "dotnet 5.6.1"));

    // Twice makes no more.
    let (again, code) = run(home.path(), &["import", "legacy"]);
    assert_eq!(code, 0, "{again}");
    assert!(again.contains("Brought over 0 chats"), "{again}");
    assert!(again.contains("4 brought over before"), "{again}");
    let store = Store::open(&home.path().join("data").join("sessions.db")).expect("store");
    assert_eq!(store.list("/synthetic/project-a", 10).expect("list").len(), 2);

    assert_eq!(snapshot(&sessions), before, "the old files are as they were");
}

#[test]
fn a_folder_named_by_from_is_read_and_one_with_no_chats_says_where_it_looked() {
    let home = tempfile::tempdir().expect("home");
    let (said, code) = run(home.path(), &["import", "legacy"]);
    assert_eq!(code, 0, "{said}");
    assert!(said.starts_with("No chats of the older Code Arena (.NET) were found. Looked in:"), "{said}");
    let (said, code) = run(home.path(), &["import", "legacy", "--from", fixtures().to_str().expect("path")]);
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("Brought over 4 chats (16 messages)"), "{said}");
    let (said, code) = run(home.path(), &["import", "legacy", "--from", "/no/such/folder-here"]);
    assert_eq!(code, 2, "{said}");
}

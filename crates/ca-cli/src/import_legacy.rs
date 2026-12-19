//! Bringing over the chats of the older .NET Code Arena (`code-arena import legacy`).
//!
//! That program (Code Arena 5.x to 8.x, released with Arena) kept each session as a JSON Lines file in the same data
//! folder this one uses (`sessions/<id>.jsonl`); `ca_session::legacy` reads them and `Store::import_legacy` writes
//! them into the session store, whole, with their own times, so that they are listed, opened, searched and resumed
//! as any other session, with any model.
//!
//! The rules it keeps:
//! - The old files are only opened for reading: never changed, moved, or deleted.
//! - Once is once: a session brought over is known by its file's name (`dotnet:<name>`) in the store itself, so a
//!   second run brings none again (nor one the person has since deleted).
//! - Nothing is said of what a chat holds: the counts are of files and messages, a problem names the file (its id),
//!   never its words or its folder.
//! - Nothing goes to Arena: a session comes over kept apart from Arena (joined to no chat, nothing sent).
//! - Never silent: finding old chats is said once (a terminal's line, a notice of the IDE), and they are brought over
//!   only when the person says so.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use ca_session::legacy;
use ca_session::{Imported, Store};

/// The file whose being there says the person was told of the old chats.
const ASKED: &str = "legacy-asked";

/// Where the old program kept things, and what decides it: the same rules it had (`CODE_ARENA_HOME` holds `config/`
/// and `data/`; else `$XDG_DATA_HOME` or `~/.local/share` on Linux and macOS, `%LOCALAPPDATA%` on Windows), and the
/// name it had for a few days before (`arena-code`).
#[derive(Debug, Clone, Default)]
pub struct Places {
    /// This program's own data folder (the old one's is the same, unless it was moved).
    pub data: PathBuf,
    pub home: Option<PathBuf>,
    pub xdg_data: Option<PathBuf>,
    pub local_app_data: Option<PathBuf>,
    pub code_arena_home: Option<PathBuf>,
    pub arena_code_home: Option<PathBuf>,
    pub windows: bool,
}

impl Places {
    pub fn from_env(data: &Path, home: Option<&Path>) -> Self {
        let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        Places {
            data: data.to_path_buf(),
            home: home.map(Path::to_path_buf).or_else(dirs::home_dir),
            xdg_data: var("XDG_DATA_HOME"),
            local_app_data: var("LOCALAPPDATA"),
            code_arena_home: var("CODE_ARENA_HOME"),
            arena_code_home: var("ARENA_CODE_HOME"),
            windows: cfg!(windows),
        }
    }
}

/// The folders the old program's sessions may be in, the likeliest first (those that exist are looked in).
pub fn locations(p: &Places) -> Vec<PathBuf> {
    let mut all = vec![p.data.join("sessions")];
    for home in [&p.code_arena_home, &p.arena_code_home].into_iter().flatten() {
        all.push(home.join("data").join("sessions"));
    }
    // A portable home (as the old program ran with `CODE_ARENA_HOME`) keeps everything in it: the person's own folders
    // are not looked in (`--from` names them when they are meant).
    if p.code_arena_home.is_some() || p.arena_code_home.is_some() {
        return all;
    }
    let base = if p.windows {
        p.local_app_data.clone().or_else(|| p.home.as_ref().map(|h| h.join("AppData").join("Local")))
    } else {
        p.xdg_data.clone().or_else(|| p.home.as_ref().map(|h| h.join(".local").join("share")))
    };
    if let Some(base) = base {
        for name in ["code-arena", "arena-code"] {
            all.push(base.join(name).join("sessions"));
        }
    }
    let mut seen = HashSet::new();
    all.retain(|d| seen.insert(std::fs::canonicalize(d).unwrap_or_else(|_| d.clone())));
    all
}

/// The session files in these places: a `.jsonl` file named, or a folder's own `.jsonl` files (a folder with a
/// `sessions/` in it is a data folder, and that is looked in). A link is not followed. By name, each file once.
pub fn session_files(places: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut seen = HashSet::new();
    let mut add = |f: PathBuf| {
        if seen.insert(std::fs::canonicalize(&f).unwrap_or_else(|_| f.clone())) {
            out.push(f);
        }
    };
    for place in places {
        let Ok(meta) = std::fs::symlink_metadata(place) else { continue };
        if meta.is_file() {
            add(place.clone());
            continue;
        }
        // A data folder (`sessions/` in it), a portable home (`data/sessions/`), or the sessions folder itself.
        let dir = [place.join("sessions"), place.join("data").join("sessions")]
            .into_iter()
            .find(|d| d.is_dir())
            .unwrap_or_else(|| place.clone());
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .map(|e| e.path())
            .filter(|f| f.extension().is_some_and(|x| x.eq_ignore_ascii_case("jsonl")))
            .collect();
        files.sort();
        files.into_iter().for_each(&mut add);
    }
    out
}

/// Whether a file's name is one the older program gave (`yyyyMMdd-HHmmss-xxxxxx`): one that is unique by itself.
fn is_old_id(stem: &str) -> bool {
    let mut parts = stem.split('-');
    let (Some(day), Some(time), Some(tail), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    day.len() == 8
        && day.bytes().all(|b| b.is_ascii_digit())
        && time.len() == 6
        && time.bytes().all(|b| b.is_ascii_digit())
        && tail.len() >= 4
        && tail.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// How a session file is known in the store. A file with the old program's own name is known by it (`dotnet:<name>`,
/// as it has been since the first release of this command). A file with any other name (`session.jsonl`, a copy
/// renamed, an export) could be one of several of that name from different places, so its name is not enough: it is
/// known by the name and a hash of its first line (`dotnet:<name>#<hash>`), and two different files of one name are
/// both brought over, while a second copy of the same file is not. The size is no part of it: a chat still being
/// written grows, and must not be taken for a new file each time it is looked at.
fn source_of(file: &Path) -> String {
    let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if is_old_id(&stem) {
        return format!("dotnet:{stem}");
    }
    use std::io::{BufRead, Read};
    let mut first = Vec::new();
    if let Ok(f) = std::fs::File::open(file) {
        // The first line, at most 64 KB of it: the header is a few hundred bytes.
        let _ = std::io::BufReader::new(f.take(64 * 1024)).read_until(b'\n', &mut first);
    }
    // FNV-1a, 64 bits: no more than a name for the file's start, not a security measure.
    let hash = first.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3));
    format!("dotnet:{stem}#{hash:016x}")
}

/// Whether a file was brought over before: by its source, or (a generic name, brought over before sources had a hash)
/// by its bare name, which is then taken for the same file rather than risk bringing a chat twice. A source kept by an
/// earlier build as `<name>#<size>-<hash>` is the same file when the hash is.
fn is_known(known: &HashSet<String>, source: &str) -> bool {
    if known.contains(source) {
        return true;
    }
    let Some((plain, hash)) = source.split_once('#') else { return false };
    let with_size = format!("{plain}#");
    known.contains(plain)
        || known.iter().any(|k| {
            k.strip_prefix(&with_size)
                .and_then(|r| r.split_once('-'))
                .is_some_and(|(n, h)| h == hash && n.bytes().all(|b| b.is_ascii_digit()))
        })
}

/// Whether a file has a message in its first part: a file with only the header line (a session begun and left) is not
/// counted among the chats. Cheap: no more than the first 16 KB is read (a message line comes right after the header).
fn has_message(file: &Path) -> bool {
    use std::io::Read;
    let Ok(f) = std::fs::File::open(file) else { return false };
    let mut head = Vec::new();
    let _ = f.take(16 * 1024).read_to_end(&mut head);
    head.windows(16).any(|w| w == b"\"type\":\"message\"")
}

/// How many chats are old and not yet brought over (from file names and a look at each file's start, so it is quick
/// whatever their size).
pub fn waiting(store: &Store, files: &[PathBuf]) -> usize {
    waiting_among(&store.imported_sources().unwrap_or_default(), files)
}

/// The same, with the sources already brought over given (so the store need not be held while the files are looked at).
pub fn waiting_among(known: &HashSet<String>, files: &[PathBuf]) -> usize {
    files.iter().filter(|f| !is_known(known, &source_of(f)) && has_message(f)).count()
}

/// What bringing the chats over came to.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    pub found: usize,
    pub imported: usize,
    pub messages: usize,
    /// Brought over before.
    pub already: usize,
    /// Sessions with no message to bring.
    pub empty: usize,
    /// Files that are no session of the old program's.
    pub not_sessions: usize,
    /// Messages that could not be read and were left, and lines that were not JSON.
    pub skipped_messages: usize,
    pub bad_lines: usize,
    /// Lines longer than `ca_session::legacy::MOST_LINE`, passed unread.
    pub too_long: usize,
    /// Chats with a message or more that could not be read.
    pub with_losses: usize,
    pub problems: Vec<String>,
}

/// The folder a session is listed under here: the old program's, as the real path when it is still there.
fn folder_of(cwd: Option<&str>) -> String {
    let Some(cwd) = cwd.filter(|c| !c.trim().is_empty()) else { return String::new() };
    let path = Path::new(cwd);
    std::fs::canonicalize(path)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| cwd.trim_end_matches(['/', '\\']).to_string())
}

/// Brings the files' sessions into the store (or, with `dry_run`, only counts what would come).
pub fn bring_over(store: &Store, files: &[PathBuf], dry_run: bool) -> Report {
    let mut r = Report { found: files.len(), ..Default::default() };
    let known = store.imported_sources().unwrap_or_default();
    let mut seen = HashSet::new();
    for file in files {
        let source = source_of(file);
        let id = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if is_known(&known, &source) || !seen.insert(source.clone()) {
            r.already += 1;
            continue;
        }
        let session = match legacy::read(file) {
            Ok(s) => s,
            Err(e) => {
                r.problems.push(format!("{id}: could not be read ({})", e.kind()));
                continue;
            }
        };
        if !session.header && session.messages.is_empty() && session.skipped == 0 {
            r.not_sessions += 1;
            continue;
        }
        if session.messages.is_empty() {
            r.empty += 1;
            continue;
        }
        r.skipped_messages += session.skipped;
        r.bad_lines += session.bad_lines;
        r.too_long += session.too_long;
        if session.skipped + session.bad_lines + session.too_long > 0 {
            r.with_losses += 1;
        }
        if dry_run {
            r.imported += 1;
            r.messages += session.messages.len();
            continue;
        }
        match store.import_legacy(&source, &folder_of(session.cwd.as_deref()), "ask", &session) {
            Ok(Imported::New(_)) => {
                r.imported += 1;
                r.messages += session.messages.len();
            }
            Ok(Imported::Already(_)) => r.already += 1,
            Err(e) => r.problems.push(format!("{id}: could not be written ({e})")),
        }
    }
    r
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The report in plain words (never a chat's words).
pub fn render(r: &Report, dry_run: bool, looked: &[PathBuf]) -> String {
    let mut s = String::new();
    if r.found == 0 {
        s.push_str("No chats of the older Code Arena (.NET) were found. Looked in:\n");
        looked.iter().for_each(|d| s.push_str(&format!("  {}\n", d.display())));
        s.push_str("If they are elsewhere: code-arena import legacy --from FOLDER (or a .jsonl file).\n");
        return s;
    }
    s.push_str(&format!("Found {} of the older Code Arena (.NET).\n", plural(r.found, "file", "files")));
    let verb = if dry_run { "Would bring over" } else { "Brought over" };
    s.push_str(&format!(
        "{verb} {} ({}).\n",
        plural(r.imported, "chat", "chats"),
        plural(r.messages, "message", "messages")
    ));
    if r.already > 0 {
        s.push_str(&format!("{} brought over before: left as they are.\n", r.already));
    }
    if r.empty > 0 {
        s.push_str(&format!("{} with no message: nothing to bring.\n", plural(r.empty, "chat", "chats")));
    }
    if r.not_sessions > 0 {
        s.push_str(&format!("{} not of the older Code Arena: left.\n", plural(r.not_sessions, "file", "files")));
    }
    if r.skipped_messages + r.bad_lines > 0 {
        s.push_str(&format!(
            "{} could not be read and {} left out, in {}.\n",
            plural(r.bad_lines, "line", "lines"),
            plural(r.skipped_messages, "message", "messages"),
            plural(r.with_losses, "chat", "chats"),
        ));
    }
    if r.too_long > 0 {
        s.push_str(&format!(
            "{} too long to be read (over {} MiB) left out.\n",
            plural(r.too_long, "line", "lines"),
            ca_session::legacy::MOST_LINE / (1024 * 1024)
        ));
    }
    for p in &r.problems {
        s.push_str(&format!("Problem: {p}\n"));
    }
    if dry_run {
        s.push_str("Nothing was written. Run code-arena import legacy to bring them over.\n");
    } else if r.imported > 0 {
        s.push_str(
            "They are listed with your other sessions (code-arena --resume, the IDE's Sessions) and go on with any model. \
             The old files were not touched. They are not joined to any chat in Arena, and nothing of them is sent.\n",
        );
    }
    s
}

/// `code-arena import legacy`: the text and the exit status.
pub fn command(store: &Store, places: &Places, from: Option<&Path>, dry_run: bool) -> (String, i32) {
    let looked = match from {
        Some(f) => vec![f.to_path_buf()],
        None => locations(places),
    };
    if let Some(f) = from
        && !f.exists()
    {
        return (format!("{} is not there.\n", f.display()), 2);
    }
    let files = session_files(&looked);
    let r = bring_over(store, &files, dry_run);
    let code = i32::from(!r.problems.is_empty());
    (render(&r, dry_run, &looked), code)
}

/// Old chats found that were not told of before: how many, and the person is not told again. None: none, or told
/// already.
pub fn announce(store: &Store, places: &Places) -> Option<usize> {
    let marker = places.data.join(ASKED);
    if marker.exists() {
        return None;
    }
    let files = session_files(&locations(places));
    let n = waiting(store, &files);
    if n == 0 {
        return None;
    }
    let _ = std::fs::create_dir_all(&places.data).and_then(|()| std::fs::write(&marker, n.to_string()));
    Some(n)
}

/// The line the terminal says once.
pub fn hint(n: usize) -> String {
    format!(
        "Found {} from the older Code Arena (.NET). To bring {} over (nothing is changed or sent): code-arena import legacy",
        plural(n, "chat", "chats"),
        if n == 1 { "it" } else { "them" }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, cwd: &str, text: &str) -> String {
        format!(
            "{{\"type\":\"session\",\"id\":\"{id}\",\"cwd\":\"{cwd}\",\"model\":\"m\",\"created\":\"2026-11-07T10:00:00+00:00\",\"version\":\"7.8.3\"}}\n{text}"
        )
    }

    fn message(n: usize, role: &str, content: &str) -> String {
        format!(
            "{{\"type\":\"message\",\"at\":\"2026-11-07T10:0{n}:00+00:00\",\"n\":{n},\"message\":{{\"role\":\"{role}\",\"content\":\"{content}\"}}}}\n"
        )
    }

    fn setup() -> (tempfile::TempDir, Places, PathBuf) {
        let d = tempfile::tempdir().expect("dir");
        let data = d.path().join("home").join(".local").join("share").join("code-arena");
        let sessions = data.join("sessions");
        std::fs::create_dir_all(&sessions).expect("sessions");
        let places = Places {
            data: data.clone(),
            home: Some(d.path().join("home")),
            xdg_data: None,
            local_app_data: None,
            code_arena_home: None,
            arena_code_home: None,
            windows: false,
        };
        (d, places, sessions)
    }

    #[test]
    fn the_usual_places_are_the_old_programs_and_each_is_listed_once() {
        let (_d, mut p, _) = setup();
        let l = locations(&p);
        assert_eq!(l[0], p.data.join("sessions"));
        assert!(l.iter().any(|d| d.ends_with("arena-code/sessions")));
        assert_eq!(l.iter().filter(|d| d.ends_with("share/code-arena/sessions")).count(), 1, "{l:?}");
        p.windows = true;
        p.local_app_data = Some(PathBuf::from("C:/Local"));
        assert!(locations(&p).contains(&PathBuf::from("C:/Local/code-arena/sessions")));
        // A portable home keeps everything in it: the person's own folders are not looked in.
        p.code_arena_home = Some(PathBuf::from("/portable"));
        assert_eq!(locations(&p), [p.data.join("sessions"), PathBuf::from("/portable/data/sessions")]);
    }

    #[test]
    fn chats_come_over_once_whole_and_the_old_files_are_left_as_they_were() {
        let (_d, p, sessions) = setup();
        let a = session("a", "/gone/project", &(message(1, "user", "hello") + &message(2, "assistant", "hi")));
        std::fs::write(sessions.join("20261107-100000-aaaaaa.jsonl"), &a).expect("a");
        std::fs::write(sessions.join("20261107-100001-bbbbbb.jsonl"), session("b", "/gone/project", "")).expect("b");
        std::fs::write(sessions.join("20261107-100002-cccccc.jsonl"), "not a session at all\n").expect("c");
        std::fs::write(sessions.join("notes.txt"), "x").expect("txt");
        let broken = session(
            "d",
            "/gone/project",
            &(message(1, "user", "kept") + "{\"type\":\"message\",\"message\":{\"role\":\"user\",\"con"),
        );
        std::fs::write(sessions.join("20261107-100003-dddddd.jsonl"), broken).expect("d");
        let before: Vec<_> = std::fs::read_dir(&sessions)
            .expect("dir")
            .flatten()
            .map(|e| std::fs::read(e.path()).expect("read"))
            .collect();
        let store = Store::in_memory().expect("store");

        let (said, code) = command(&store, &p, None, true);
        assert_eq!(code, 0);
        assert!(said.contains("Would bring over 2 chats (3 messages)"), "{said}");
        assert!(said.contains("Nothing was written"), "{said}");
        assert!(store.list("/gone/project", 10).expect("list").is_empty(), "a dry run writes nothing");

        let (said, _) = command(&store, &p, None, false);
        assert!(said.contains("Brought over 2 chats (3 messages)"), "{said}");
        assert!(said.contains("1 chat with no message"), "{said}");
        assert!(said.contains("1 file not of the older Code Arena"), "{said}");
        assert!(said.contains("1 line could not be read"), "{said}");
        assert!(!said.contains("hello") && !said.contains("/gone"), "no chat's words or folders: {said}");
        let listed = store.list("/gone/project", 10).expect("list");
        assert_eq!(listed.len(), 2);

        let (again, _) = command(&store, &p, None, false);
        assert!(again.contains("Brought over 0 chats"), "{again}");
        assert!(again.contains("2 brought over before"), "{again}");
        assert_eq!(store.list("/gone/project", 10).expect("list").len(), 2, "no duplicates");

        let after: Vec<_> = std::fs::read_dir(&sessions)
            .expect("dir")
            .flatten()
            .map(|e| std::fs::read(e.path()).expect("read"))
            .collect();
        assert_eq!(before, after, "the old files are as they were");
    }

    #[test]
    fn a_folder_or_a_file_is_taken_by_from_and_a_missing_one_is_said() {
        let (d, p, _) = setup();
        let other = d.path().join("usb").join("data").join("sessions");
        std::fs::create_dir_all(&other).expect("usb");
        std::fs::write(other.join("20261107-100000-aaaaaa.jsonl"), session("a", "/w", &message(1, "user", "q")))
            .expect("file");
        let store = Store::in_memory().expect("store");
        let (said, code) = command(&store, &p, Some(&d.path().join("usb")), false);
        assert_eq!(code, 0);
        assert!(said.contains("Brought over 1 chat (1 message)"), "{said}");
        let (said, code) = command(&store, &p, Some(&d.path().join("nowhere")), false);
        assert_eq!(code, 2, "{said}");
        let (said, _) = command(&store, &p, None, false);
        assert!(said.starts_with("No chats of the older Code Arena"), "{said}");
    }

    #[test]
    fn the_person_is_told_once_and_only_of_chats_not_yet_brought_over() {
        let (_d, p, sessions) = setup();
        let store = Store::in_memory().expect("store");
        assert_eq!(announce(&store, &p), None, "nothing old: nothing said");
        std::fs::write(sessions.join("20261107-100000-aaaaaa.jsonl"), session("a", "/w", &message(1, "user", "q")))
            .expect("a");
        std::fs::write(sessions.join("20261107-100001-bbbbbb.jsonl"), session("b", "/w", "")).expect("b");
        assert_eq!(announce(&store, &p), Some(1), "the one with a message");
        assert_eq!(announce(&store, &p), None, "said once");
        assert!(hint(1).contains("code-arena import legacy"));
    }

    #[test]
    fn a_chat_already_brought_over_is_not_counted_as_waiting() {
        let (_d, p, sessions) = setup();
        std::fs::write(sessions.join("20261107-100000-aaaaaa.jsonl"), session("a", "/w", &message(1, "user", "q")))
            .expect("a");
        let store = Store::in_memory().expect("store");
        let files = session_files(&locations(&p));
        assert_eq!(waiting(&store, &files), 1);
        let _ = command(&store, &p, None, false);
        assert_eq!(waiting(&store, &files), 0);
    }

    #[test]
    fn two_different_files_with_one_generic_name_are_both_brought_over_and_a_copy_of_one_is_not() {
        let (d, p, _) = setup();
        let one = d.path().join("usb1");
        let two = d.path().join("usb2");
        for dir in [&one, &two] {
            std::fs::create_dir_all(dir).expect("dir");
        }
        std::fs::write(one.join("session.jsonl"), session("a", "/w", &message(1, "user", "first chat"))).expect("one");
        std::fs::write(
            two.join("session.jsonl"),
            session("b", "/w", &(message(1, "user", "second") + &message(2, "assistant", "x"))),
        )
        .expect("two");
        let store = Store::in_memory().expect("store");
        let (said, _) = command(&store, &p, Some(&one), false);
        assert!(said.contains("Brought over 1 chat"), "{said}");
        let (said, _) = command(&store, &p, Some(&two), false);
        assert!(said.contains("Brought over 1 chat (2 messages)"), "a different file of the same name: {said}");
        // A copy of the first, found again: known by its name, size and first line.
        let copy = d.path().join("copy");
        std::fs::create_dir_all(&copy).expect("copy");
        std::fs::copy(one.join("session.jsonl"), copy.join("session.jsonl")).expect("copy");
        let (said, _) = command(&store, &p, Some(&copy), false);
        assert!(said.contains("Brought over 0 chats") && said.contains("1 brought over before"), "{said}");
        assert_eq!(store.list("/w", 10).expect("list").len(), 2);
    }

    #[test]
    fn a_generic_named_chat_that_grows_is_the_same_chat_and_is_not_brought_over_again() {
        let (d, p, _) = setup();
        let dir = d.path().join("usb");
        std::fs::create_dir_all(&dir).expect("dir");
        let file = dir.join("session.jsonl");
        std::fs::write(&file, session("a", "/w", &message(1, "user", "first"))).expect("written");
        let before = source_of(&file);
        let store = Store::in_memory().expect("store");
        let (said, _) = command(&store, &p, Some(&dir), false);
        assert!(said.contains("Brought over 1 chat"), "{said}");
        // The old program wrote more to it.
        let mut grown = session("a", "/w", &message(1, "user", "first"));
        grown.push_str(&message(2, "assistant", "more"));
        grown.push_str(&message(3, "user", "and more"));
        std::fs::write(&file, grown).expect("grown");
        assert_eq!(source_of(&file), before, "the size is no part of what names it");
        assert_eq!(waiting_among(&store.imported_sources().expect("known"), std::slice::from_ref(&file)), 0);
        let (said, _) = command(&store, &p, Some(&dir), false);
        assert!(said.contains("Brought over 0 chats") && said.contains("1 brought over before"), "{said}");
        assert_eq!(store.list("/w", 10).expect("list").len(), 1);
    }

    #[test]
    fn the_old_programs_own_names_are_known_by_the_name_as_ever_and_a_generic_name_brought_over_before_is_not_twice() {
        assert_eq!(source_of(Path::new("/x/20261107-100000-aaaaaa.jsonl")), "dotnet:20261107-100000-aaaaaa");
        assert!(is_old_id("20261107-100000-aaaaaa") && !is_old_id("session") && !is_old_id("2026-11-07-ab"));
        let known: HashSet<String> = ["dotnet:session".to_string()].into();
        assert!(is_known(&known, "dotnet:session#00ff"), "an earlier import by the bare name");
        assert!(!is_known(&known, "dotnet:other#00ff"));
        // A source an earlier build kept with the size in it is the same file by its hash.
        let sized: HashSet<String> = ["dotnet:session#1234-00ff".to_string()].into();
        assert!(is_known(&sized, "dotnet:session#00ff"));
        assert!(!is_known(&sized, "dotnet:session#00fe") && !is_known(&sized, "dotnet:other#00ff"));
    }

    #[test]
    fn a_line_too_long_to_read_is_counted_and_said_apart_from_damaged_lines() {
        let r = Report { found: 1, imported: 1, messages: 1, too_long: 2, with_losses: 1, ..Default::default() };
        let said = render(&r, false, &[]);
        assert!(said.contains("2 lines too long to be read (over 32 MiB) left out."), "{said}");
    }
}

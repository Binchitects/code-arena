//! The script after the end of the last Code Arena, run by Windows' own PowerShell with stand-ins in a folder of its own:
//! the manager and Code Arena's program are batch files that write down what they are asked, and what runs is this
//! test's program under names that no other program has.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::{After, at_end, hidden, script};
use crate::installed::Manager;

const NEVER: Duration = Duration::from_secs(120);

/// Runs until the file it was given is gone, and writes down that it ended.
#[test]
#[ignore = "a stand-in for a Code Arena that runs: started by the tests below"]
fn stands_in() {
    let Some(file) = std::env::var_os("STANDS_IN_UNTIL_GONE").map(PathBuf::from) else { return };
    let end = Instant::now() + NEVER;
    while file.exists() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    let log = file.with_file_name("log.txt");
    let _ = std::fs::write(&log, std::fs::read_to_string(&log).unwrap_or_default() + "gone\r\n");
}

struct Place {
    dir: tempfile::TempDir,
    /// The names of what runs here, and of the lock.
    name: String,
    runs: Vec<Child>,
}

impl Drop for Place {
    fn drop(&mut self) {
        for c in &mut self.runs {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Place {
    /// `asked` is how the process that answers phones answers, `manager` how the manager ends.
    fn new(asked: u8, manager: u8) -> Place {
        let dir = tempfile::Builder::new().prefix("after it's over ").tempdir().expect("folder");
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let p = Place { name: format!("ca-stand-in-{}-{n}", std::process::id()), dir, runs: Vec::new() };
        for folder in [r"scoop\apps\code-arena\2.13.0", r"scoop\apps\code-arena\current", r"scoop\shims"] {
            std::fs::create_dir_all(p.at(folder)).expect("folder");
        }
        let log = p.at("log.txt").display().to_string();
        let lets_go = format!("if \"%2\"==\"make-room\" if {asked}==0 del \"{}\"", p.at("phones").display());
        let program = |which: &str| {
            format!(
                "@echo off\r\necho {which} %1 %2>>\"{log}\"\r\n{lets_go}\r\nif \"%2\"==\"make-room\" exit /b {asked}\r\nexit /b 0\r\n"
            )
        };
        std::fs::write(p.exe(), program("old")).expect("written");
        std::fs::write(p.at(r"scoop\apps\code-arena\current\code-arena.cmd"), program("new")).expect("written");
        let scoop =
            format!("@echo off\r\necho scoop %*>>\"{log}\"\r\necho words of the manager\r\nexit /b {manager}\r\n");
        std::fs::write(p.at(r"scoop\shims\scoop.cmd"), scoop).expect("written");
        p
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn exe(&self) -> PathBuf {
        self.at(r"scoop\apps\code-arena\2.13.0\code-arena.cmd")
    }

    /// A Code Arena that runs until the file `until` is gone; its number.
    fn begins(&mut self, until: &str) -> u32 {
        let program = self.at(&format!("{}.exe", self.name));
        if !program.exists() {
            std::fs::copy(std::env::current_exe().expect("this program"), &program).expect("copied");
        }
        std::fs::write(self.at(until), "").expect("written");
        let mut c = Command::new(program);
        c.args(["ide_update::managers::on_windows::stands_in", "--exact", "--ignored"]);
        c.env("STANDS_IN_UNTIL_GONE", self.at(until)).current_dir(self.dir.path());
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        self.runs.push(c.spawn().expect("starts"));
        self.runs.last().expect("one").id()
    }

    /// The process that answers phones, as its file names it.
    fn phones(&mut self) {
        let pid = self.begins("phones");
        self.names(pid);
    }

    fn names(&self, pid: u32) {
        let text = serde_json::json!({"format": 1, "port": 1, "key": "k", "pid": pid});
        std::fs::write(self.at("phone.instance"), text.to_string()).expect("written");
    }

    /// The program in `current`, which is the one Scoop starts.
    fn current(&self) -> PathBuf {
        self.at(r"scoop\apps\code-arena\current\code-arena.cmd")
    }

    fn started(&self, wait: u32) -> Child {
        self.started_by(&self.exe(), wait)
    }

    /// The script of a Code Arena that was started as `exe`.
    fn started_by(&self, exe: &Path, wait: u32) -> Child {
        let (exe, said, lock) = (exe.to_path_buf(), self.at("said.txt"), format!(r"Local\{}", self.name));
        let run = at_end(Manager::Scoop, &exe).expect("Scoop's");
        let after = After { exe: &exe, data: self.dir.path(), said: &said, names: &self.name, lock: &lock, wait };
        hidden(&script(Manager::Scoop, &run, &after), self.dir.path()).spawn().expect("PowerShell starts")
    }

    /// The script run to its end: what was asked of whom, in order.
    fn after(&self, wait: u32) -> Vec<String> {
        ends(&mut self.started(wait));
        self.log()
    }

    fn log(&self) -> Vec<String> {
        let text = std::fs::read_to_string(self.at("log.txt")).unwrap_or_default();
        text.lines().map(|l| l.trim().to_string()).collect()
    }

    /// Waits until so many lines are written down.
    fn has(&self, lines: usize) {
        let end = Instant::now() + NEVER;
        while self.log().len() < lines {
            assert!(Instant::now() < end, "{:?}", self.log());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn said(&self) -> bool {
        std::fs::read_to_string(self.at("said.txt")).is_ok_and(|said| said.contains("words of the manager"))
    }

    fn all_run(&mut self) -> bool {
        self.runs.iter_mut().all(|c| c.try_wait().expect("asked").is_none())
    }
}

fn ends(c: &mut Child) {
    let end = Instant::now() + NEVER;
    while c.try_wait().expect("asked").is_none() {
        if Instant::now() > end {
            let _ = c.kill();
            panic!("the script did not end");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

const WHOLE: [&str; 4] = ["old phone make-room", "gone", "scoop update code-arena", "new phone come-back"];

#[test]
fn what_answers_phones_makes_room_for_the_manager_and_the_new_program_brings_it_back() {
    // The manager did it, or failed: phones are answered again either way.
    for ends in [0, 1] {
        let mut p = Place::new(0, ends);
        p.phones();
        let log = p.after(60);
        assert_eq!(log, WHOLE, "the manager's words were kept: {}", p.said());
        assert!(p.said());
    }
}

/// Another one that is there when the process that answers phones has just gone, and goes itself a moment later, as one
/// asked for a word does: the update is made all the same.
#[test]
fn one_that_is_there_for_a_moment_more_does_not_put_the_update_off() {
    let mut p = Place::new(0, 0);
    p.phones();
    // It only writes down that it was asked: this test says when the process goes.
    let asked = format!("@echo off\r\necho old %1 %2>>\"{}\"\r\nexit /b 0\r\n", p.at("log.txt").display());
    std::fs::write(p.exe(), asked).expect("written");
    let mut script = p.started(60);
    p.has(1);
    p.begins("another");
    std::fs::remove_file(p.at("phones")).expect("goes");
    p.has(2);
    std::thread::sleep(Duration::from_millis(500));
    std::fs::remove_file(p.at("another")).expect("goes");
    ends(&mut script);
    assert_eq!(p.log(), [WHOLE[0], WHOLE[1], WHOLE[1], WHOLE[2], WHOLE[3]]);
}

#[test]
fn with_no_new_program_there_the_one_before_brings_it_back() {
    let mut p = Place::new(0, 1);
    p.phones();
    std::fs::remove_dir_all(p.at(r"scoop\apps\code-arena\current")).expect("removed");
    assert_eq!(p.after(60), [WHOLE[0], WHOLE[1], WHOLE[2], "old phone come-back"]);
}

/// Scoop starts the program in `current`: an update that took that folder away and put none in its place leaves the
/// versions' own folders to look through.
#[test]
fn with_current_gone_after_the_manager_a_versions_own_program_brings_it_back() {
    let mut p = Place::new(0, 1);
    p.phones();
    let (log, current) = (p.at("log.txt"), p.at(r"scoop\apps\code-arena\current"));
    let scoop = format!(
        "@echo off\r\necho scoop %*>>\"{}\"\r\nrmdir /s /q \"{}\"\r\nexit /b 1\r\n",
        log.display(),
        current.display()
    );
    std::fs::write(p.at(r"scoop\shims\scoop.cmd"), scoop).expect("written");
    ends(&mut p.started_by(&p.current(), 60));
    assert_eq!(p.log(), ["new phone make-room", WHOLE[1], WHOLE[2], "old phone come-back"]);
}

/// A program that is there and does not bring phones back (a file half written, say) is followed by the next.
#[test]
fn a_new_program_that_does_not_bring_it_back_is_followed_by_the_one_before() {
    let mut p = Place::new(0, 0);
    p.phones();
    let broken = format!("@echo off\r\necho broken %1 %2>>\"{}\"\r\nexit /b 1\r\n", p.at("log.txt").display());
    std::fs::write(p.current(), broken).expect("written");
    let log = p.after(60);
    assert_eq!(log[..4], [WHOLE[0], WHOLE[1], WHOLE[2], "broken phone come-back"], "{log:?}");
    // It may be found twice, by two spellings of its path; the one that did it is asked once, and nothing after it.
    assert!(log[4..log.len() - 1].iter().all(|l| l == "broken phone come-back"), "{log:?}");
    assert_eq!(log[4..].iter().filter(|l| *l == "old phone come-back").count(), 1, "{log:?}");
    assert_eq!(log.last().map(String::as_str), Some("old phone come-back"), "{log:?}");
}

#[test]
fn with_another_code_arena_open_or_a_phones_work_going_on_nothing_is_done() {
    let mut open = Place::new(0, 0);
    open.phones();
    open.begins("window");
    assert!(open.after(2).is_empty(), "{:?}", open.log());
    assert!(open.all_run() && !open.said());

    let mut works = Place::new(3, 0);
    works.phones();
    assert_eq!(works.after(60), ["old phone make-room"]);
    assert!(works.all_run() && !works.said());
}

#[test]
fn with_no_phones_the_manager_alone_is_asked_also_when_a_file_names_one_that_ended() {
    let p = Place::new(0, 0);
    assert_eq!(p.after(60), ["scoop update code-arena"]);
    // The number of this test's own program, which is not one of the names.
    let p = Place::new(0, 0);
    p.names(std::process::id());
    assert_eq!(p.after(60), ["scoop update code-arena"]);
}

#[test]
fn of_two_scripts_at_once_one_does_the_work() {
    let mut p = Place::new(0, 0);
    p.phones();
    p.begins("window");
    let mut both = [p.started(60), p.started(60)];
    let end = Instant::now() + NEVER;
    // One goes at once; the other waits for the window.
    let left = loop {
        assert!(Instant::now() < end, "neither went");
        if let Some(gone) = both.iter_mut().position(|c| c.try_wait().expect("asked").is_some()) {
            break 1 - gone;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(p.log().is_empty(), "{:?}", p.log());
    std::fs::remove_file(p.at("window")).expect("closed");
    ends(&mut both[left]);
    let log = p.log();
    assert_eq!(log.iter().filter(|l| l.starts_with("scoop")).count(), 1, "{log:?}");
    assert_eq!(log.iter().filter(|l| l.ends_with("come-back")).count(), 1, "{log:?}");
    assert!(Path::new(&p.at("said.txt")).exists());
}

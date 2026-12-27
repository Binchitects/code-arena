//! What listens on a host, said to the window on it, which opens it here or forwards it. One of the IDE's areas:
//! `ide_ext` says how an area joins the driver.
//!
//! - `ports{items: [{port, program, offer}]}`: the ports at the host's localhost that programs of this session listen
//!   on, by number. Said when it is another list than before, and again after each `state` a window asks for. `offer`:
//!   the window may ask once whether to open it there.
//! - `ports_never{port}` [T]: that port is not offered again in this folder (kept in `ports/` of the data folder).
//!
//! Only what this session started is listed: what is below the driver, or was begun by something that was (it has the
//! driver's own variable, `login_env::mark`; Linux only says so). Other people's programs on the host, and the person's
//! own from elsewhere, are nobody's business here. Of those listed, one is offered when it was started in a terminal
//! or a task, or by a command of the agent's, was there at two looks, and is at a port somebody chose: a test's
//! server at a port the system picked is not, nor a language server's or a tool server's own.
//!
//! Linux says it in `/proc/net/tcp`, macOS through `ps` and `lsof`; a Windows host says nothing. A look is made every
//! [`EVERY`], off the driver's loop, and more seldom where it is slow (a host with very many connections). Only in the
//! driver of a window on another computer.
//!
//! A program's name is its own to choose: it is said short and without control characters, never with its arguments.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::ide_ext::{Area, Rule, Shared, kind, send};

/// This area in the driver.
pub struct Here;

/// How often is looked, and how much of the time a look may take.
const EVERY: Duration = Duration::from_secs(2);
const ONE_IN: u32 = 50;
/// How long after a `state` was asked for the list is said: it is to come after it.
const AFTER_STATE: Duration = Duration::from_millis(200);
/// The most that are listed, the lowest first.
const MOST: usize = 100;

/// A port that a program of the session's listens on.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(unix), allow(dead_code))]
struct Open {
    port: u16,
    program: String,
    /// Started in a terminal, a task or a command, not one of the IDE's own helpers.
    by_hand: bool,
}

/// What is known of this folder's ports.
#[derive(Default)]
struct Ports {
    now: BTreeMap<u16, Open>,
    /// Those that were there at the look before too.
    lasting: BTreeSet<u16>,
    never: BTreeSet<u16>,
    /// The ports from here on are the system's to pick.
    picked_from: u16,
    file: PathBuf,
}

impl Ports {
    fn looked(&mut self, open: Vec<Open>) {
        let now: BTreeMap<u16, Open> = open.into_iter().map(|o| (o.port, o)).collect();
        // Another program at the same port is another offer.
        self.lasting = now.iter().filter(|(p, o)| self.now.get(p) == Some(o)).map(|(p, _)| *p).collect();
        self.now = now;
    }

    fn items(&self) -> Value {
        let offer = |o: &Open| {
            o.by_hand && o.port < self.picked_from && self.lasting.contains(&o.port) && !self.never.contains(&o.port)
        };
        self.now.values().take(MOST).map(|o| json!({"port": o.port, "program": o.program, "offer": offer(o)})).collect()
    }
}

/// What this area keeps for the driver's life.
#[derive(Default)]
struct Kept {
    ports: Mutex<Ports>,
    /// The looks, ended when they begin again for another session or folder.
    work: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// A window asked for the state: all is said again. Also: a port was refused.
    asked: Arc<tokio::sync::Notify>,
    writes: Mutex<()>,
    /// What there is to say once of the variables this driver has (`login_env::words`) was said.
    told: std::sync::atomic::AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether this process is the driver of a window on another computer.
fn on_a_host() -> bool {
    use crate::remote_face as face;
    face::serving() && !face::editor() && !face::quiet() && !face::phone()
}

/// Where the ports that a folder's windows are not to offer are kept, on the host.
fn file_of(data: &Path, folder: &str) -> PathBuf {
    let look = crate::ide_view_state::file_of(data, Path::new(folder));
    data.join("ports").join(look.file_name().unwrap_or_default())
}

fn never_of(file: &Path) -> BTreeSet<u16> {
    std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// `port` put with what the file has (another window's of the folder too).
fn never_again(file: &Path, port: u16) -> std::io::Result<()> {
    if file.as_os_str().is_empty() {
        return Ok(());
    }
    let mut all = never_of(file);
    all.insert(port);
    ca_core::durable::write_private(file, &serde_json::to_vec(&all)?)
}

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[("ports_never", Rule::Turn)];

    fn start(sh: &Shared) {
        let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
        if !on_a_host() {
            return;
        }
        let kept = sh.kept.of::<Kept>();
        let file = file_of(&sh.paths.data, &sh.folder);
        if let Some(how) = crate::login_env::how() {
            crate::log::line(&format!("the variables of the login shell: {how:?}"));
        }
        *lock(&kept.ports) = Ports { never: never_of(&file), picked_from: picked_from(), file, ..Ports::default() };
        let (mine, out) = (kept.clone(), sh.out.clone());
        let work = rt.spawn(async move {
            let mut seen = Seen::default();
            let mut said = None;
            loop {
                let began = Instant::now();
                let looked = tokio::task::spawn_blocking(move || {
                    let open = look(&mut seen, std::process::id());
                    (seen, open)
                });
                let Ok((back, open)) = looked.await else { return };
                seen = back;
                let items = {
                    let mut p = lock(&mine.ports);
                    p.looked(open);
                    p.items()
                };
                if said.as_ref() != Some(&items) && (said.is_some() || items != json!([])) {
                    send(&out, json!({"type": "ports", "items": items}));
                }
                said = Some(items);
                let rest = EVERY.max(began.elapsed() * ONE_IN);
                if tokio::time::timeout(rest, mine.asked.notified()).await.is_ok() {
                    tokio::time::sleep(AFTER_STATE).await;
                    let items = lock(&mine.ports).items();
                    send(&out, json!({"type": "ports", "items": items}));
                    said = Some(items);
                    if !mine.told.swap(true, std::sync::atomic::Ordering::Relaxed)
                        && let Some(w) = crate::login_env::words()
                    {
                        crate::ide_ext::say(&out, &w);
                    }
                }
            }
        });
        if let Some(before) = lock(&kept.work).replace(work) {
            before.abort();
        }
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        if kind(m) != "ports_never" {
            return false;
        }
        let Some(port) = m["port"].as_u64().and_then(|p| u16::try_from(p).ok()) else { return true };
        let kept = sh.kept.of::<Kept>();
        let file = {
            let mut p = lock(&kept.ports);
            p.never.insert(port);
            p.file.clone()
        };
        kept.asked.notify_one();
        let write = move || {
            let _one_at_a_time = lock(&kept.writes);
            if let Err(e) = never_again(&file, port) {
                crate::log::line(&format!("the port not to be offered could not be kept: {e}"));
            }
        };
        match tokio::runtime::Handle::try_current() {
            Ok(rt) => drop(rt.spawn_blocking(write)),
            Err(_) => write(),
        }
        true
    }

    /// A window that has just come has none of what was said before.
    fn state(sh: &Shared, _: Option<&crate::session::Prepared>, _: &mut Value) {
        if on_a_host() {
            sh.kept.of::<Kept>().asked.notify_one();
        }
    }
}

/// The first of the ports that the system gives to a program that names none.
fn picked_from() -> u16 {
    let said = if cfg!(target_os = "linux") {
        std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range").unwrap_or_default()
    } else {
        String::new()
    };
    // macOS' own (and IANA's) begin here.
    said.split_whitespace().next().and_then(|w| w.parse().ok()).unwrap_or(49152)
}

/// What a program is called: the last part of the path it was started by.
#[cfg_attr(not(unix), allow(dead_code))]
fn name_of(program: &str) -> String {
    let name = program.rsplit('/').next().unwrap_or("").split_whitespace().next().unwrap_or("");
    let name = crate::remote_face::plain(name.trim_start_matches('-'));
    if name.is_empty() { "?".into() } else { name }
}

/// Whether these are the words of a command line given to a shell, in the agent's sandbox or outside it.
#[cfg_attr(not(unix), allow(dead_code))]
fn is_command<'a>(words: impl Iterator<Item = &'a str>) -> bool {
    let words: Vec<&str> = words.take(3).collect();
    let last = |w: &str| w.rsplit('/').next().unwrap_or("").to_string();
    if words.iter().any(|w| matches!(last(w).as_str(), "bwrap" | "sandbox-exec")) {
        return true;
    }
    let shell = words.first().is_some_and(|w| last(w).ends_with("sh"));
    shell && words[1..].iter().any(|w| w.starts_with('-') && !w.starts_with("--") && w.contains('c'))
}

/// A process, as both systems say it.
#[derive(Debug, Clone, Default)]
#[cfg_attr(not(unix), allow(dead_code))]
struct Process {
    parent: u32,
    /// It has a terminal.
    terminal: bool,
}

/// The processes below `top`, however deep, each with the one of them that `top` itself started.
#[cfg_attr(not(unix), allow(dead_code))]
fn below(all: &BTreeMap<u32, Process>, top: u32) -> BTreeMap<u32, u32> {
    let mut under: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (pid, p) in all.iter().filter(|(pid, p)| **pid != p.parent) {
        under.entry(p.parent).or_default().push(*pid);
    }
    let mut found = BTreeMap::new();
    let mut next: Vec<(u32, u32)> = under.get(&top).into_iter().flatten().map(|p| (*p, *p)).collect();
    while let Some((pid, first)) = next.pop() {
        if pid != top && found.insert(pid, first).is_none() {
            next.extend(under.get(&pid).into_iter().flatten().map(|p| (*p, first)));
        }
    }
    found
}

#[cfg(target_os = "linux")]
use linux::{Seen, look};
#[cfg(all(unix, not(target_os = "linux")))]
use listed::{Seen, look};

/// A Windows host says nothing of its ports.
#[cfg(not(unix))]
#[derive(Default)]
struct Seen {}
#[cfg(not(unix))]
fn look(_: &mut Seen, _: u32) -> Vec<Open> {
    Vec::new()
}

/// `/proc`.
#[cfg(target_os = "linux")]
mod linux {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;

    use super::{Open, Process, below, is_command, name_of};

    /// The sockets looked at before, by their inodes: none where it is not the session's. A socket has one owner for
    /// its life, so that only a new one has the processes gone through.
    #[derive(Default)]
    pub struct Seen(BTreeMap<u64, Option<Open>>);

    /// The sockets of `uid`'s that listen at the host's localhost, as `/proc/net/tcp` and `tcp6` say them.
    pub(super) fn listening(table: &str, uid: u32) -> Vec<(u64, u16)> {
        const LISTENS: &str = "0A";
        let local = |ip: &str| {
            matches!(
                ip,
                "00000000"
                    | "0100007F"
                    | "00000000000000000000000000000000"
                    | "00000000000000000000000001000000"
                    | "0000000000000000FFFF00000100007F"
            )
        };
        let one = |line: &str| {
            let mut w = line.split_whitespace();
            let (ip, port) = w.nth(1)?.rsplit_once(':')?;
            // After the address: the other end's, the state, the queues, the timer, the retries, whose it is, the
            // time-out, the inode.
            let state = w.nth(1)?;
            let whose: u32 = w.nth(3)?.parse().ok()?;
            let inode: u64 = w.nth(1)?.parse().ok()?;
            let port = u16::from_str_radix(port, 16).ok()?;
            (state == LISTENS && whose == uid && local(ip)).then_some((inode, port))
        };
        table.lines().skip(1).filter_map(one).collect()
    }

    fn at(pid: u32, what: &str) -> PathBuf {
        PathBuf::from(format!("/proc/{pid}/{what}"))
    }

    /// The process of a `/proc/PID/stat`: after the name, which may hold anything, the state, the parent, the group,
    /// the session and the terminal.
    pub(super) fn process(stat: &str) -> Option<Process> {
        let mut w = stat.rsplit(')').next()?.split_whitespace();
        Some(Process { parent: w.nth(1)?.parse().ok()?, terminal: w.nth(2)? != "0" })
    }

    fn processes() -> BTreeMap<u32, Process> {
        let pid = |e: std::fs::DirEntry| e.file_name().to_str()?.parse::<u32>().ok();
        let one = |pid| Some((pid, process(&std::fs::read_to_string(at(pid, "stat")).ok()?)?));
        std::fs::read_dir("/proc").into_iter().flatten().flatten().filter_map(pid).filter_map(one).collect()
    }

    fn command_line(pid: u32) -> String {
        std::fs::read(at(pid, "cmdline")).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
    }

    /// The inodes of the sockets `pid` has open.
    fn sockets(pid: u32) -> Vec<u64> {
        let link = |e: std::fs::DirEntry| std::fs::read_link(e.path()).ok();
        let inode = |l: PathBuf| l.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok();
        std::fs::read_dir(at(pid, "fd")).into_iter().flatten().flatten().filter_map(link).filter_map(inode).collect()
    }

    pub fn look(seen: &mut Seen, top: u32) -> Vec<Open> {
        let uid = nix::unistd::getuid().as_raw();
        let read = |f: &str| std::fs::read_to_string(f).unwrap_or_default();
        let mut now = listening(&read("/proc/self/net/tcp"), uid);
        now.extend(listening(&read("/proc/self/net/tcp6"), uid));
        let there: BTreeSet<u64> = now.iter().map(|(i, _)| *i).collect();
        seen.0.retain(|i, _| there.contains(i));
        let new: BTreeMap<u64, u16> = now.into_iter().filter(|(i, _)| !seen.0.contains_key(i)).collect();
        if !new.is_empty() {
            whose(seen, &new, top);
        }
        let mut open: Vec<Open> = seen.0.values().flatten().cloned().collect();
        // The one asked for last wins a port that two addresses have.
        open.sort_by_key(|o| (o.port, o.by_hand));
        open
    }

    /// Finds the session's processes that hold the `new` sockets.
    fn whose(seen: &mut Seen, new: &BTreeMap<u64, u16>, top: u32) {
        let all = processes();
        let mut ours = below(&all, top);
        // What left its parent is the session's still.
        for pid in crate::login_env::mark().map(|m| ca_pty::contain::started_with(&m)).unwrap_or_default() {
            ours.entry(pid).or_insert(pid);
        }
        for inode in new.keys() {
            seen.0.insert(*inode, None);
        }
        // What the driver listens on itself is its own, though a program it is just starting has it for a moment too.
        let own: BTreeSet<u64> = sockets(top).into_iter().collect();
        // Lowest number last: of a server and the workers it shares its socket with, the server is named.
        for (pid, first) in ours.iter().rev() {
            for inode in sockets(*pid) {
                let Some(port) = new.get(&inode).filter(|_| !own.contains(&inode)) else { continue };
                let line = command_line(*pid);
                let program = name_of(line.split('\0').next().unwrap_or(""));
                let by_hand = all.get(pid).is_some_and(|p| p.terminal)
                    || is_command(command_line(*first).split('\0'))
                    || std::fs::read(at(*pid, "environ")).is_ok_and(|e| in_our_terminal(&e));
                seen.0.insert(inode, Some(Open { port: *port, program, by_hand }));
            }
        }
    }

    /// Whether these variables are those of something started in a terminal of the IDE's (one that left it since).
    fn in_our_terminal(vars: &[u8]) -> bool {
        vars.split(|b| *b == 0).any(|v| v == b"TERM_PROGRAM=code-arena")
    }
}

/// `ps` and `lsof`: macOS. Compiled for the tests on Linux, which has both.
#[cfg(any(all(unix, not(target_os = "linux")), all(test, unix)))]
mod listed {
    use std::collections::BTreeMap;
    use std::path::Path;
    use std::process::{Command, Stdio};

    use super::{Open, Process, below, is_command, name_of};

    /// Nothing is kept from one look to the next.
    #[derive(Default)]
    pub struct Seen {}

    fn said(program: &str, args: &[&str]) -> String {
        // The PATH ssh gives may be without `/usr/sbin`, where macOS has lsof.
        let system = ["/usr/sbin", "/usr/bin", "/bin"].map(|d| Path::new(d).join(program));
        let program = system.into_iter().find(|p| p.is_file()).unwrap_or_else(|| program.into());
        let out = Command::new(program).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output();
        out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
    }

    /// Lines of `ps -A -o pid=,ppid=,tty=,args=`: each process, and its command line.
    pub(super) fn processes(ps: &str) -> (BTreeMap<u32, Process>, BTreeMap<u32, String>) {
        let one = |l: &str| {
            let mut w = l.split_whitespace();
            let (pid, parent) = (w.next()?.parse().ok()?, w.next()?.parse().ok()?);
            let terminal = !matches!(w.next()?, "?" | "??" | "-");
            Some((pid, Process { parent, terminal }, w.collect::<Vec<_>>().join(" ")))
        };
        ps.lines().filter_map(one).map(|(pid, p, line)| ((pid, p), (pid, line))).unzip()
    }

    /// Lines of `lsof -Fpn`: which process listens at which port of the host's localhost.
    pub(super) fn listening(lsof: &str) -> Vec<(u32, u16)> {
        let (mut pid, mut found) = (None, Vec::new());
        for l in lsof.lines() {
            if let Some(p) = l.strip_prefix('p') {
                pid = p.parse().ok();
            } else if let (Some(pid), Some((ip, port))) = (pid, l.strip_prefix('n').and_then(|n| n.rsplit_once(':')))
                && matches!(ip, "*" | "127.0.0.1" | "[::1]" | "[::]" | "0.0.0.0")
                && let Ok(port) = port.parse()
            {
                found.push((pid, port));
            }
        }
        found
    }

    pub fn look(_: &mut Seen, top: u32) -> Vec<Open> {
        let (all, lines) = processes(&said("ps", &["-A", "-o", "pid=,ppid=,tty=,args="]));
        let ours = below(&all, top);
        if ours.is_empty() {
            return Vec::new();
        }
        let pids = ours.keys().map(u32::to_string).collect::<Vec<_>>().join(",");
        let lsof = said("lsof", &["-w", "-nP", "-a", "-p", &pids, "-iTCP", "-sTCP:LISTEN", "-Fpn"]);
        let line = |pid: &u32| lines.get(pid).map(String::as_str).unwrap_or_default();
        // Lowest number last, as the last of a port is the one kept.
        let mut open: Vec<(u32, Open)> = listening(&lsof)
            .into_iter()
            .filter_map(|(pid, port)| {
                let by_hand = all.get(&pid)?.terminal || is_command(line(ours.get(&pid)?).split(' '));
                let program = name_of(line(&pid).split(' ').next().unwrap_or(""));
                Some((pid, Open { port, program, by_hand }))
            })
            .collect();
        open.sort_by_key(|(pid, _)| std::cmp::Reverse(*pid));
        open.into_iter().map(|(_, o)| o).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(port: u16, program: &str, by_hand: bool) -> Open {
        Open { port, program: program.into(), by_hand }
    }

    fn offered(p: &Ports) -> Vec<u64> {
        let items = p.items();
        let of = |i: &&Value| i["offer"] == true;
        items.as_array().expect("a list").iter().filter(of).map(|i| i["port"].as_u64().expect("a port")).collect()
    }

    #[test]
    fn a_port_is_offered_once_it_lasts_was_asked_for_and_was_not_refused() {
        let mut p = Ports { picked_from: 32768, never: BTreeSet::from([8080]), ..Ports::default() };
        let all = || {
            vec![
                open(5173, "node", true),
                open(8080, "java", true),
                open(6010, "gopls", false),
                open(41000, "python3", true),
            ]
        };
        p.looked(all());
        assert_eq!(offered(&p), [0u64; 0], "a server of a moment is not");
        p.looked(all());
        assert_eq!(offered(&p), [5173]);
        assert_eq!(p.items().as_array().map(Vec::len), Some(4), "all are listed");
        assert_eq!(p.items()[0], json!({"port": 5173, "program": "node", "offer": true}));
        // Another program at the port is another offer.
        p.looked(vec![open(5173, "python3", true)]);
        assert_eq!(offered(&p), [0u64; 0]);
        p.looked(vec![]);
        assert_eq!(p.items(), json!([]));
        p.looked((1..=1000).map(|n| open(n, "x", true)).collect());
        assert_eq!(p.items().as_array().map(Vec::len), Some(MOST));
    }

    #[test]
    fn a_program_is_said_by_its_name_alone() {
        for (line, name) in [
            ("/usr/bin/node", "node"),
            ("next-server (v15.1)", "next-server"),
            ("-bash", "bash"),
            ("", "?"),
            ("/opt/a\u{1b}[31mred", "a[31mred"),
        ] {
            assert_eq!(name_of(line), name);
        }
        assert_eq!(name_of(&"x".repeat(5000)).len(), 80);
    }

    #[test]
    fn a_command_line_is_told_from_a_helper_of_the_ides() {
        let is = |l: &str| is_command(l.split(' '));
        for yes in [
            "/bin/bash -c npm run dev",
            "sh -lc x",
            "/usr/bin/bwrap --unshare-pid -- bash -c x",
            "/bin/sh /usr/bin/bwrap --seccomp 9",
            "/usr/bin/zsh -l -c x",
        ] {
            assert!(is(yes), "{yes}");
        }
        for no in ["node server.js -c x", "gopls serve", "/bin/sh server.sh", "bash --rcfile x", ""] {
            assert!(!is(no), "{no}");
        }
    }

    #[test]
    fn those_below_the_driver_are_found_and_nobody_elses() {
        let p = |parent| Process { parent, terminal: false };
        let all =
            BTreeMap::from([(1, p(0)), (10, p(1)), (11, p(10)), (12, p(11)), (13, p(12)), (20, p(1)), (21, p(20))]);
        assert_eq!(below(&all, 10), BTreeMap::from([(11, 11), (12, 11), (13, 11)]));
        // Numbers used again may make a ring: it has an end.
        let ring = BTreeMap::from([(2, p(3)), (3, p(2)), (4, p(4))]);
        assert_eq!(below(&ring, 2), BTreeMap::from([(3, 3)]));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn proc_net_tcp_is_read_for_what_the_person_has_at_localhost() {
        let head = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n";
        let v4 = [
            "   0: 0100007F:1435 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 101 1 0 100 0 0 10 0",
            "   1: 00000000:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 102 1 0 100 0 0 10 0",
            // Another person's; one at an address of the network's alone; a connection; 127.0.0.53.
            "   2: 0100007F:0CEA 00000000:0000 0A 00000000:00000000 00:00000000 00000000   999        0 103 1 0 100 0 0 10 0",
            "   3: 0A00A8C0:0050 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 104 1 0 100 0 0 10 0",
            "   4: 0100007F:1435 0100007F:C001 01 00000000:00000000 02:000A 00000000  1000        0 105 1 0 100 0 0 10 0",
            "   5: 3500007F:0035 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 106 1 0 100 0 0 10 0",
            "   6: half a line",
        ];
        assert_eq!(linux::listening(&format!("{head}{}", v4.join("\n")), 1000), [(101, 0x1435), (102, 8080)]);
        let v6 = |ip: &str| {
            let none = "0".repeat(32);
            format!(
                "{head}   0: {ip}:0BB8 {none}:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 7 1 0 100\n"
            )
        };
        for (ip, is) in [
            ("00000000000000000000000000000000", true),
            ("00000000000000000000000001000000", true),
            ("0000000000000000FFFF00000100007F", true),
            ("000080FE00000000FF005450B6AD1DFE", false),
        ] {
            assert_eq!(linux::listening(&v6(ip), 1000), if is { vec![(7, 3000)] } else { vec![] }, "{ip}");
        }
        assert_eq!(linux::listening("", 1000), []);
        let p = linux::process("77 (a ) b) S 12 77 77 34816 77 4194304").expect("read");
        assert_eq!((p.parent, p.terminal), (12, true));
        assert!(!linux::process("77 (a) S 12 77 77 0 -1 4194304").expect("read").terminal);
    }

    #[cfg(unix)]
    #[test]
    fn what_ps_and_lsof_say_is_read() {
        let (all, lines) = listed::processes(
            "    1     0 ??       /sbin/launchd\n  501     1 ttys003  -zsh\n  777   501 ttys003  node server.js --port 1\nx\n",
        );
        assert_eq!(all.len(), 3);
        assert!(all[&501].terminal && !all[&1].terminal);
        assert_eq!((all[&777].parent, lines[&777].as_str()), (501, "node server.js --port 1"));
        let lsof =
            "p777\nf21\nn127.0.0.1:5173\nf22\nn[::1]:5173\nn*:3000\nn192.168.0.9:80\np778\nf3\nn*:*\nn[::1]:8000\n";
        assert_eq!(listed::listening(lsof), [(777, 5173), (777, 5173), (777, 3000), (778, 8000)]);
    }

    /// A program that listens at a port of 127.0.0.1 and says which, below this process.
    #[cfg(unix)]
    fn a_server(before: &str) -> Option<(std::process::Child, u16)> {
        use std::io::BufRead as _;
        let python = "import socket,sys,time\ns=socket.create_server(('127.0.0.1',0))\nprint(s.getsockname()[1],flush=True)\ntime.sleep(60)";
        let mut c = std::process::Command::new("sh");
        c.args(["-c", &format!("{before} python3 -c \"{python}\"; true")]);
        let mut child = c.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().ok()?;
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take()?).read_line(&mut line).ok()?;
        match line.trim().parse() {
            Ok(port) => Some((child, port)),
            Err(_) => {
                eprintln!("skipped: no python3 here");
                let _ = child.wait();
                None
            }
        }
    }

    #[cfg(unix)]
    fn end(mut child: std::process::Child) {
        let all = ca_pty::contain::descendants(child.id());
        for p in all {
            ca_pty::contain::kill_one(p);
        }
        let _ = child.kill();
        let _ = child.wait();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_server_the_session_started_is_found_in_proc_and_no_other() {
        let Some((child, port)) = a_server("") else { return };
        // A server of this very process is the driver's own.
        let own = std::net::TcpListener::bind("127.0.0.1:0").expect("bound");
        let mut seen = linux::Seen::default();
        // A program that has the driver's socket too, as each has that is just being started.
        let too = std::os::fd::OwnedFd::from(own.try_clone().expect("the same socket"));
        let mut holds = std::process::Command::new("sleep").arg("60").stdin(too).spawn().expect("sleep");
        let found = linux::look(&mut seen, std::process::id());
        let _ = holds.kill().and_then(|()| holds.wait());
        assert!(found.contains(&open(port, "python3", true)), "{found:?}");
        let own = own.local_addr().expect("bound").port();
        assert!(found.iter().all(|o| o.port != own), "{found:?}");
        // The next look says the same from what it knows.
        assert!(linux::look(&mut seen, std::process::id()).contains(&open(port, "python3", true)));
        // Of another session it is not.
        let others = linux::look(&mut linux::Seen::default(), child.id() + 1_000_000);
        assert!(others.iter().all(|o| o.port != port), "{others:?}");
        let mut child = child;
        for p in linux_below(child.id()) {
            ca_pty::contain::kill_one(p);
        }
        let _ = child.wait();
        assert!(linux::look(&mut seen, std::process::id()).iter().all(|o| o.port != port), "it has ended");
    }

    /// As [`ca_pty::contain::descendants`], where there is no `ps`.
    #[cfg(target_os = "linux")]
    fn linux_below(top: u32) -> Vec<u32> {
        let stat = |e: std::fs::DirEntry| {
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            Some((pid, linux::process(&std::fs::read_to_string(e.path().join("stat")).ok()?)?))
        };
        let all = std::fs::read_dir("/proc").expect("/proc").flatten().filter_map(stat).collect();
        below(&all, top).into_keys().collect()
    }

    #[cfg(unix)]
    #[test]
    fn a_server_the_session_started_is_found_by_lsof_where_there_is_one() {
        if !["/usr/sbin/lsof", "/usr/bin/lsof"].iter().any(|p| Path::new(p).exists()) {
            return eprintln!("skipped: no lsof here");
        }
        let Some((child, port)) = a_server("") else { return };
        let found = listed::look(&mut listed::Seen {}, std::process::id());
        let others = listed::look(&mut listed::Seen {}, child.id() + 1_000_000);
        end(child);
        let it = found.iter().find(|o| o.port == port).unwrap_or_else(|| panic!("{found:?}"));
        assert!(it.by_hand && it.program.to_lowercase().starts_with("python"), "{it:?}");
        assert!(others.is_empty(), "{others:?}");
    }

    #[test]
    fn a_port_refused_is_refused_in_that_folder_alone() {
        let data = tempfile::tempdir().expect("data");
        let (one, other) = (file_of(data.path(), "/w/one"), file_of(data.path(), "/w/other"));
        assert_ne!(one, other);
        never_again(&one, 8080).expect("kept");
        never_again(&one, 5173).expect("kept");
        assert_eq!(never_of(&one), BTreeSet::from([5173, 8080]));
        assert!(never_of(&other).is_empty());
        std::fs::write(&one, "{half").expect("written");
        assert!(never_of(&one).is_empty(), "a file that cannot be read refuses nothing");
    }
}

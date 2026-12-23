//! `/resolve [PATH]`: the files in conflict of the merge, rebase, cherry-pick or revert under way, given to the agent
//! ([`Desk`]).
//!
//! It edits them and runs the tests; the person stages and finishes. While its turn runs, the git commands that would
//! stage, commit, continue or abort are refused whatever the mode and the rules say (`Policy::not_for_now`), and
//! `git.autoCommit` leaves the turn alone. Which commands those are is read off their words: a script that calls git by
//! itself is not seen, so the end of the turn also says when the branch moved.
//!
//! What it is not given is named for the person with why: a binary file, one deleted on a side, a link, a submodule,
//! one too large. After the turn each file is read again, and one that still has a conflict's marker lines is said.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ca_agent::Mode;
use ca_agent::context::Window;
use ca_workspace::Workspace;
use serde_json::Value;

use crate::forge::visible;
use crate::ide_git::{git, merge_info};
use crate::session::Prepared;

/// How the message to the agent begins ([`is_asked`]).
const ASKS: &str = "Resolve the conflicts of the ";

/// The largest file the agent is given: it reads one with its own tools, part by part.
const LARGEST: u64 = 2 << 20;

/// The share of the window, in percent, that the list of the files takes at most, and the fewest characters of it.
const SHARE: u64 = 8;
const FEWEST: usize = 1_500;

/// How many places of a file are named by their line.
const PLACES: usize = 8;

/// What git does that ends a conflict, or drops a side of it.
const VERBS: &[&str] = &[
    "add",
    "am",
    "apply *--cached",
    "apply *--index",
    "apply *--3way",
    "apply *-3",
    "checkout",
    "clean",
    "commit",
    "commit-tree",
    "mergetool",
    "mv",
    "pull",
    "push",
    "read-tree",
    "reset",
    "restore",
    "rm",
    "stage",
    "stash",
    "switch",
    "symbolic-ref",
    "update-index",
    "update-ref",
];
/// These only with an option (`--continue`, `--abort`): `git merge-base` and the like read.
const UNDER_WAY: &[&str] = &["merge", "rebase", "cherry-pick", "revert"];

const HELD: &str = "the person stages and finishes what is in conflict, not you: only edit the files, and say at the end what you did. `git show :2:./PATH` and `git show :3:./PATH` print the two sides";

/// Whether a message is one of these, for what follows a turn.
pub fn is_asked(message: &str) -> bool {
    message.starts_with(ASKS)
}

/// The request of one of these that a turn which begins with `message` goes on with, once it was cut off.
fn goes_on_with(p: &Prepared, message: &str) -> Option<String> {
    let store = p.store.lock().ok()?;
    crate::session::cut_off::request_of(&store, &p.session, message).filter(|of| is_asked(of))
}

/// Whether the turn of this message is one of these, or goes on with one that was cut off.
pub fn is_of_one(p: &Prepared, message: &str) -> bool {
    is_asked(message) || goes_on_with(p, message).is_some()
}

/// Whether a line is `/resolve` of the chat's own: a command or a skill of that name goes on being theirs.
pub fn is_ours(line: &str, sources: &[ca_agent::library::Source]) -> bool {
    line.split_whitespace().next() == Some("/resolve") && {
        let lib = ca_agent::library::load(sources);
        !lib.commands.iter().any(|c| c.name == "resolve") && !lib.skills.iter().any(|s| s.name == "resolve")
    }
}

/// How often a line that looks like a marker stands in a file for itself.
type Own = BTreeMap<String, usize>;

/// The rules of what is not the agent's to run meanwhile.
fn held_rules() -> Vec<String> {
    let verbs = VERBS.iter().flat_map(|v| ["git ", "git -* "].map(|g| [format!("{g}{v}"), format!("{g}{v} *")]));
    let under_way = UNDER_WAY.iter().map(|v| ["git ", "git -* "].map(|g| format!("{g}{v} --*")));
    verbs.chain(under_way).flatten().map(|r| format!("run_shell({r})")).collect()
}

/// A file with conflicts to resolve.
#[derive(Debug, Clone, PartialEq, Eq)]
struct File {
    /// From the repository's top.
    path: String,
    /// As the agent's tools name it.
    shown: String,
    /// The lines its conflicts begin at.
    places: Vec<usize>,
    /// Lines that look like a marker and are a side's own, each with how often it stands there with both changes in.
    own: Own,
}

/// What is in conflict.
#[derive(Debug, Default)]
struct Found {
    top: PathBuf,
    /// The folder the agent works in is inside of it.
    inside: bool,
    /// `merge`, `rebase`, `cherry-pick`, `revert`, `am`; empty: none is under way (a stash or a patch that was applied).
    kind: &'static str,
    current: String,
    incoming: String,
    files: Vec<File>,
    /// Those the agent is not given, each with why.
    persons: Vec<(String, &'static str)>,
    head: String,
}

/// What `/resolve` came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Begun {
    /// Words back, and no turn.
    Said(String),
    /// A turn with this message, after what is said to the person (empty: nothing).
    Turn { said: String, message: String },
}

/// The conflicts a chat has the agent resolve.
#[derive(Default)]
pub struct Desk(Mutex<State>);

#[derive(Default)]
struct State {
    given: Option<(Found, String)>,
    working: Option<Found>,
}

fn text(o: Vec<u8>) -> String {
    String::from_utf8_lossy(&o).trim().to_string()
}

/// A line of a conflict's markers: seven of its sign, then nothing or a space.
fn is_marker(line: &str) -> bool {
    ["<<<<<<<", "|||||||", "=======", ">>>>>>>"]
        .iter()
        .any(|m| line.strip_prefix(m).is_some_and(|r| r.is_empty() || r.starts_with(' ')))
}

/// The lines of a text that look like a marker and stand there more often than the file has them for itself: each with
/// where (from 1), and whether some of them are the file's own.
fn more_than_own<'t>(text: &'t str, own: &Own) -> Vec<(&'t str, Vec<usize>, bool)> {
    let mut all: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (n, l) in text.lines().enumerate().filter(|(_, l)| is_marker(l)) {
        all.entry(l).or_default().push(n + 1);
    }
    let of = |l: &str| own.get(l).copied().unwrap_or(0);
    all.into_iter().filter(|(l, at)| at.len() > of(l)).map(|(l, at)| (l, at, of(l) > 0)).collect()
}

/// What is said of the markers left in a text; none are: nothing.
fn left(text: &str, own: &Own) -> Option<String> {
    let found = more_than_own(text, own);
    if let Some(first) = found.iter().filter(|(_, _, some)| !some).filter_map(|(_, at, _)| at.first()).min() {
        return Some(format!("a marker is left at line {first}"));
    }
    // A heading underlined with ======= is no marker: which of the lines is one cannot be told.
    let (line, at, _) = found.first()?;
    let at: Vec<String> = at.iter().take(PLACES).map(usize::to_string).collect();
    Some(format!("a marker is left: one of its `{line}` lines (line {}) is none of the file's own", at.join(", ")))
}

/// What git calls a side: its branch or short hash.
fn side(v: &Value) -> String {
    let name = v["name"].as_str().filter(|n| !n.is_empty()).or(v["short"].as_str());
    visible(name.unwrap_or("")).replace('`', "'")
}

/// What is in conflict in a repository: each path with its stages' modes (1 what both began from, 2 the current side, 3
/// the incoming one).
fn unmerged(top: &Path) -> Result<BTreeMap<String, [Option<String>; 3]>, String> {
    let listed = git(top, &["ls-files", "-u", "-z"], None)?;
    let mut stages: BTreeMap<String, [Option<String>; 3]> = BTreeMap::new();
    for entry in String::from_utf8_lossy(&listed).split('\0') {
        let Some((what, path)) = entry.split_once('\t') else { continue };
        let what: Vec<&str> = what.split(' ').collect();
        if let [mode, _, stage] = what.as_slice()
            && let Some(at) = stage.parse::<usize>().ok().and_then(|n| n.checked_sub(1)).filter(|n| *n < 3)
        {
            stages.entry(path.to_string()).or_default()[at] = Some(mode.to_string());
        }
    }
    Ok(stages)
}

/// Looks for what is in conflict: in the repository of the folder the agent works in, or in that of `path` and only
/// there. Blocks.
fn look(ws: &Workspace, path: &str) -> Result<Found, String> {
    let (at, only) = if path.is_empty() {
        (ws.cwd().to_path_buf(), None)
    } else {
        // A file deleted on a side may not be there: its folder is.
        let real = ws.resolve(path).map_err(|e| e.to_string())?;
        let folder = real.ancestors().find(|p| p.is_dir()).unwrap_or(ws.cwd()).to_path_buf();
        (folder, Some(real))
    };
    let top = git(&at, &["rev-parse", "--show-toplevel"], None).map(text);
    let top = PathBuf::from(top.map_err(|_| "The folder is not in a git repository.".to_string())?);
    let top = std::fs::canonicalize(&top).unwrap_or(top);
    let mut stages = unmerged(&top)?;
    if let Some(only) = &only {
        stages.retain(|p, _| {
            let file = top.join(p);
            file.starts_with(only) || std::fs::canonicalize(&file).is_ok_and(|f| f.starts_with(only))
        });
    }
    let head = git(&top, &["rev-parse", "HEAD"], None).map(text).unwrap_or_default();
    let mut found = Found { inside: ws.cwd().starts_with(&top), top, head, ..Found::default() };
    let Some(first) = stages.keys().next() else { return Ok(found) };
    let info = merge_info(&found.top, first);
    found.kind = under_way(&found.top);
    (found.current, found.incoming) = (side(&info["current"]), side(&info["incoming"]));
    for (path, stages) in stages {
        let file = found.top.join(&path);
        // One outside the folders the agent works in cannot be written by it.
        let real = ws.resolve(&file.to_string_lossy());
        let shown = visible(&ws.display(real.as_deref().unwrap_or(&file)));
        match (real, of_file(&found.top, &path, &stages, &file)) {
            (Err(_), _) => found.persons.push((shown, "outside the folders the agent works in")),
            (_, Err(why)) => found.persons.push((shown, why)),
            (Ok(_), Ok((places, own))) => found.files.push(File { path, shown, places, own }),
        }
    }
    Ok(found)
}

/// The places of a file's conflicts, and its sides' own lines that look like a marker; else why it is the person's.
fn of_file(
    top: &Path,
    path: &str,
    stages: &[Option<String>; 3],
    file: &Path,
) -> Result<(Vec<usize>, Own), &'static str> {
    match stages {
        [_, None, None] => return Err("deleted or renamed on both sides"),
        [_, None, _] => return Err("deleted on the current side, changed on the incoming one"),
        [_, _, None] => return Err("changed on the current side, deleted on the incoming one"),
        _ => {}
    }
    let is = |mode: &str| stages.iter().flatten().any(|m| m == mode);
    if is("160000") {
        return Err("a submodule");
    }
    if is("120000") {
        return Err("a symbolic link");
    }
    if std::fs::metadata(file).map_err(|_| "not there any more")?.len() > LARGEST {
        return Err("too large");
    }
    let bytes = std::fs::read(file).map_err(|_| "it cannot be read")?;
    let Some(now) = String::from_utf8(bytes).ok().filter(|t| !t.contains('\0')) else {
        return Err("binary, or not in UTF-8");
    };
    if !now.lines().any(is_marker) {
        return Err("no conflict marked in it: resolved already, or git kept one side whole");
    }
    let mut each: BTreeMap<String, [usize; 3]> = BTreeMap::new();
    for n in 0..3 {
        let kept = git(top, &["cat-file", "blob", &format!(":{}:{path}", n + 1)], None).unwrap_or_default();
        for l in String::from_utf8_lossy(&kept).lines().filter(|l| is_marker(l)) {
            each.entry(l.to_string()).or_default()[n] += 1;
        }
    }
    // What both sides added to it stands there twice once both changes hold.
    let own: Own = each.into_iter().map(|(l, [b, c, i])| (l, (c + i).saturating_sub(b).max(c).max(i))).collect();
    let begins = more_than_own(&now, &own).into_iter().filter(|(l, _, _)| l.starts_with("<<<<<<<"));
    let mut places: Vec<usize> = begins.flat_map(|(_, at, _)| at).collect();
    places.sort_unstable();
    if places.is_empty() {
        return Err("no conflict marked in it: resolved already, or git kept one side whole");
    }
    Ok((places, own))
}

/// What is under way in a repository; empty: nothing.
fn under_way(top: &Path) -> &'static str {
    let there = |name: &str| {
        let at = git(top, &["rev-parse", "--git-path", name], None).map(text);
        at.is_ok_and(|p| top.join(p).exists())
    };
    if there("rebase-apply/applying") {
        "am"
    } else if there("rebase-merge") || there("rebase-apply") {
        "rebase"
    } else if there("CHERRY_PICK_HEAD") {
        "cherry-pick"
    } else if there("REVERT_HEAD") {
        "revert"
    } else if there("MERGE_HEAD") {
        "merge"
    } else {
        ""
    }
}

impl Found {
    fn name(&self) -> &'static str {
        match self.kind {
            "" => "changes applied here (a stash or a patch)",
            "am" => "patches being applied (git am)",
            k => k,
        }
    }

    /// What the agent is asked, its list of files no longer than its share of the window; the files that did not fit
    /// are dropped from what is worked on. And how many.
    fn ask(&mut self, window: &Window) -> (String, usize) {
        let room = ((window.size * SHARE / 100) as f64 * window.chars_per_token) as usize;
        let (mut room, mut fit) = (room.max(FEWEST), 0);
        let mut list = String::new();
        for f in &self.files {
            let places: Vec<String> = f.places.iter().take(PLACES).map(usize::to_string).collect();
            let more = if f.places.len() > PLACES { " and more" } else { "" };
            let line = format!("\n- {:?}: conflicts at line {}{more}", f.shown, places.join(", "));
            if fit > 0 && line.len() > room {
                break;
            }
            room = room.saturating_sub(line.len());
            list += &line;
            fit += 1;
        }
        let over = self.files.len() - fit;
        self.files.truncate(fit);
        let sides = match (self.current.as_str(), self.incoming.as_str()) {
            ("", _) | (_, "") => String::new(),
            (c, i) => format!(" The side above ======= is the current one, `{c}`; below it the incoming one, `{i}`."),
        };
        // From its own folder git takes a path as the tools do; from another it is told where to work.
        let show = if self.inside {
            "`git show :1:./PATH` prints what both began from, :2: the current side, :3: the incoming one.".to_string()
        } else {
            format!(
                "`git -C {:?} show :1:PATH`, PATH from that folder, prints what both began from, :2: the current side, :3: the incoming one.",
                self.top.to_string_lossy().trim_start_matches(r"\\?\")
            )
        };
        let persons = if self.persons.is_empty() {
            String::new()
        } else {
            " Other files are in conflict too (binary, deleted on a side and such): leave those as they are.".into()
        };
        let message = format!(
            "{ASKS}{} in these files:{list}\n\n{}{show}\n\nFind out what each side meant, and edit each file so that both changes hold and no marker line is left. Where they cannot both hold, choose what fits the rest of the code and tell me. Then run the tests or the build that cover them. Do not stage, commit, continue or abort: I do that.{persons} At the end say for each file how you resolved it, and what I should look at.",
            self.name(),
            if sides.is_empty() { String::new() } else { format!("{} ", sides.trim_start()) },
        );
        (message, over)
    }

    /// The files that are the person's, one a line.
    fn persons_said(&self) -> String {
        const SHOWN: usize = 20;
        let mut lines: Vec<String> = self.persons.iter().take(SHOWN).map(|(f, why)| format!("  {f}: {why}")).collect();
        if self.persons.len() > SHOWN {
            lines.push(format!("  and {} more", self.persons.len() - SHOWN));
        }
        lines.join("\n")
    }

    /// How the person ends it.
    fn finish(&self) -> String {
        match self.kind {
            "" => "stage the files (git add) or take them back out".into(),
            "merge" => "stage the files (git add), then git commit; git merge --abort drops the merge".into(),
            k => format!("stage the files (git add), then git {k} --continue; git {k} --abort drops it"),
        }
    }

    /// What the files are now. Blocks.
    fn after(&self) -> String {
        let (mut good, mut marked, mut said) = (Vec::new(), Vec::new(), Vec::new());
        for f in &self.files {
            match std::fs::read(self.top.join(&f.path)) {
                Ok(b) => match left(&String::from_utf8_lossy(&b), &f.own) {
                    None => good.push(f.shown.clone()),
                    Some(why) => marked.push(format!("  {}: {why}", f.shown)),
                },
                Err(_) => marked.push(format!("  {}: it is not there any more", f.shown)),
            }
        }
        if !marked.is_empty() {
            said.push(format!("Not resolved yet:\n{}", marked.join("\n")));
        }
        if !good.is_empty() {
            said.push(format!("No conflict is marked any more in {}. Read them before you go on.", good.join(", ")));
        }
        if !self.persons.is_empty() {
            said.push(format!("Yours to resolve:\n{}", self.persons_said()));
        }
        let head = git(&self.top, &["rev-parse", "HEAD"], None).map(text).unwrap_or_default();
        let still = unmerged(&self.top).unwrap_or_default();
        let staged = self.files.iter().any(|f| !still.contains_key(&f.path));
        if staged || head != self.head || under_way(&self.top) != self.kind {
            said.push(format!(
                "The {} did not stay as it was while the agent worked: a file was staged, a commit was made, or it was continued or dropped. Look at git status and git log.",
                self.name()
            ));
        } else {
            let first = if marked.is_empty() { "To finish" } else { "Once every file is" };
            said.push(format!("Nothing was staged or committed for you. {first}: {}.", self.finish()));
        }
        said.join("\n")
    }
}

impl Desk {
    fn held(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `/resolve`, with the path after it (empty: all that is in conflict).
    pub async fn begin(&self, p: &Prepared, path: &str) -> Begun {
        self.held().given = None;
        if p.agent.policy.mode() == Mode::Plan {
            return Begun::Said(
                "In plan mode the agent changes nothing, so it could resolve nothing: choose another mode (/mode), then /resolve."
                    .into(),
            );
        }
        let (ws, path) = (p.agent.ctx.workspace.clone(), path.trim().trim_matches('"').to_string());
        let found = tokio::task::spawn_blocking(move || look(&ws, &path)).await;
        let mut found = match found.unwrap_or_else(|e| Err(format!("It ended unexpectedly: {e}"))) {
            Ok(f) => f,
            Err(e) => return Begun::Said(e),
        };
        if found.files.is_empty() && found.persons.is_empty() {
            return Begun::Said("Nothing is in conflict here.".into());
        }
        if found.files.is_empty() {
            return Begun::Said(format!(
                "There is nothing here for the agent. Yours to resolve:\n{}\nThen {}.",
                found.persons_said(),
                found.finish()
            ));
        }
        let (message, over) = found.ask(&p.agent.window);
        let mut said = Vec::new();
        if !found.persons.is_empty() {
            said.push(format!("The agent leaves these to you:\n{}", found.persons_said()));
        }
        if over > 0 {
            said.push(format!("{over} more files are in conflict: /resolve again after these."));
        }
        self.held().given = Some((found, message.clone()));
        Begun::Turn { said: said.join("\n"), message }
    }

    /// The question of such a turn is asked again, as the model read it then: it is one of these again, with the files
    /// as they are now. Without this the turn could stage and commit.
    pub async fn again(&self, p: &Prepared, message: &str) {
        self.take_up(p, message, message).await;
    }

    /// The files that `asked` names are given again, in the turn that begins with `message`.
    async fn take_up(&self, p: &Prepared, asked: &str, message: &str) {
        let ws = p.agent.ctx.workspace.clone();
        let Ok(Ok(mut found)) = tokio::task::spawn_blocking(move || look(&ws, "")).await else { return };
        // Only of the files it names; the others were said the first time.
        found.files.retain(|f| asked.contains(&format!("\n- {:?}: ", f.shown)));
        self.held().given = Some((found, message.to_string()));
    }

    /// A turn begins with this message: when it is the one given last, nothing in it stages or finishes. Nor
    /// in one that goes on with such a turn after it was cut off, though the desk ended with the program.
    pub async fn before(&self, p: &mut Prepared, message: &str) {
        if let Some(asked) = goes_on_with(p, message) {
            self.take_up(p, &asked, message).await;
        }
        let mut st = self.held();
        if st.given.as_ref().is_none_or(|(_, m)| m != message) {
            return;
        }
        st.working = st.given.take().map(|(f, _)| f);
        let rules = held_rules();
        // The turn's crew, and with it each sub-agent, is made with it.
        p.agent.policy.not_for_now(&rules.iter().map(String::as_str).collect::<Vec<_>>(), HELD);
    }

    /// Whether the turn that runs, or has just ended, resolves conflicts.
    pub fn working(&self) -> bool {
        self.held().working.is_some()
    }

    /// The turn is over, however it ended: what its files are now, when it was one that resolves.
    pub async fn after(&self, p: &mut Prepared) -> Option<String> {
        let found = self.held().working.take()?;
        p.agent.policy.asked_as_ever();
        // A loop's run may begin before the next turn makes the crew anew.
        if let Ok(mut c) = p.crew.lock()
            && let Some(crew) = c.as_mut()
        {
            crew.policy.asked_as_ever();
        }
        tokio::task::spawn_blocking(move || found.after()).await.ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::fake::{git as run, git_says};

    /// A repository with a merge in conflict: a text both sides changed, a picture both changed, a file one side
    /// deleted.
    fn conflicted() -> tempfile::TempDir {
        let d = tempfile::tempdir().expect("ok");
        let p = d.path();
        assert!(run(p, &["init", "-q", "-b", "main"]));
        let write = |f: &str, b: &[u8]| std::fs::write(p.join(f), b).expect("written");
        let commit = |m: &str| assert!(run(p, &["add", "-A"]) && run(p, &["commit", "-qm", m]));
        write("a b.txt", b"one\nHeading\n=======\ntwo\n");
        write("p.bin", b"\0base");
        write("gone.txt", b"x\n");
        commit("base");
        assert!(run(p, &["checkout", "-qb", "feature"]));
        write("a b.txt", b"theirs\nHeading\n=======\ntwo\n");
        write("p.bin", b"\0theirs");
        write("gone.txt", b"changed\n");
        commit("feature");
        assert!(run(p, &["checkout", "-q", "main"]));
        write("a b.txt", b"ours\nHeading\n=======\ntwo\n");
        write("p.bin", b"\0ours");
        std::fs::remove_file(p.join("gone.txt")).expect("gone");
        commit("main");
        assert!(!run(p, &["merge", "-q", "feature"]), "in conflict");
        d
    }

    fn found(at: &Path, path: &str) -> Found {
        look(&Workspace::open(at, &[]).expect("ws"), path).expect("looked")
    }

    #[test]
    fn the_agent_is_given_the_marked_files_and_the_rest_is_named_for_the_person() {
        let d = conflicted();
        let mut f = found(d.path(), "");
        assert_eq!((f.kind, f.current.as_str(), f.incoming.as_str()), ("merge", "main", "feature"));
        assert_eq!(f.files.len(), 1, "{f:?}");
        assert_eq!((f.files[0].shown.as_str(), f.files[0].places.as_slice()), ("a b.txt", &[1][..]));
        assert_eq!(
            f.persons,
            [
                ("gone.txt".into(), "deleted on the current side, changed on the incoming one"),
                ("p.bin".into(), "binary, or not in UTF-8")
            ]
        );
        let (ask, over) = f.ask(&Window::default());
        assert!(is_asked(&ask) && ask.contains("- \"a b.txt\": conflicts at line 1") && over == 0, "{ask}");
        assert!(ask.contains("`main`") && ask.contains("`feature`") && !ask.contains("p.bin"), "{ask}");
        assert!(ask.contains("Do not stage, commit, continue or abort"));
    }

    #[test]
    fn a_path_names_one_file_or_folder_and_a_clean_folder_has_nothing() {
        let d = conflicted();
        assert_eq!(found(d.path(), "a b.txt").files.len(), 1);
        let one = found(d.path(), "gone.txt");
        assert_eq!((one.files.len(), one.persons.len()), (0, 1));
        std::fs::create_dir(d.path().join("sub")).expect("made");
        let none = found(d.path(), "sub");
        assert!(none.files.is_empty() && none.persons.is_empty());
        // From a folder of the repository git's own names and the tools' are not the same.
        let sub = found(&d.path().join("sub"), "");
        assert!(sub.files.is_empty() && sub.persons.iter().all(|(_, why)| why.starts_with("outside")), "{sub:?}");
        let clean = tempfile::tempdir().expect("ok");
        let ws = Workspace::open(clean.path(), &[]).expect("ws");
        assert!(look(&ws, "").expect_err("no repository").contains("not in a git repository"));
    }

    #[test]
    fn after_the_turn_a_marker_left_is_said_and_a_heading_of_the_files_own_is_none() {
        let d = conflicted();
        let f = found(d.path(), "");
        let said = f.after();
        assert!(said.contains("a b.txt: a marker is left at line 1"), "{said}");
        assert!(said.contains("p.bin: binary") && said.contains("Once every file is: stage"), "{said}");
        // Half resolved.
        std::fs::write(d.path().join("a b.txt"), "both\n>>>>>>> feature\nHeading\n=======\ntwo\n").expect("written");
        assert!(f.after().contains("a marker is left at line 2"));
        // The line between the sides left alone, in a file that has one like it for itself.
        std::fs::write(d.path().join("a b.txt"), "ours\n=======\ntheirs\nHeading\n=======\ntwo\n").expect("written");
        assert!(
            f.after().contains("one of its `=======` lines (line 2, 5) is none of the file's own"),
            "{}",
            f.after()
        );
        std::fs::write(d.path().join("a b.txt"), "both\nHeading\n=======\ntwo\n").expect("written");
        let said = f.after();
        assert!(said.contains("No conflict is marked any more in a b.txt") && !said.contains("Not resolved"), "{said}");
        assert!(said.contains("Nothing was staged or committed") && said.contains("git merge --abort"), "{said}");
        assert_eq!(found(d.path(), "a b.txt").persons.len(), 1, "resolved already: only to be staged");
        // Something staged it, or finished it, all the same.
        assert!(run(d.path(), &["add", "a b.txt"]));
        assert!(f.after().contains("a file was staged") && !f.after().contains("Nothing was staged"), "{}", f.after());
        assert!(run(d.path(), &["add", "-A"]) && run(d.path(), &["commit", "-qm", "merged"]));
        assert!(f.after().contains("did not stay as it was"));
    }

    #[test]
    fn a_file_that_shows_a_conflict_as_text_still_has_its_own_conflict_found() {
        let d = tempfile::tempdir().expect("ok");
        let p = d.path();
        let shown = "<<<<<<< HEAD\n=======\n>>>>>>> feature\n";
        let commit = |t: &str| {
            std::fs::write(p.join("a.md"), format!("{t}\n\n\n\n{shown}")).expect("written");
            assert!(run(p, &["add", "-A"]) && run(p, &["commit", "-qm", t]));
        };
        assert!(run(p, &["init", "-q", "-b", "main"]));
        commit("base");
        assert!(run(p, &["checkout", "-qb", "feature"]));
        commit("theirs");
        assert!(run(p, &["checkout", "-q", "main"]));
        commit("ours");
        assert!(!run(p, &["merge", "-q", "feature"]), "in conflict");
        let f = found(p, "");
        assert_eq!((f.files.len(), f.files[0].places.first()), (1, Some(&1)), "{f:?}");
        assert!(f.after().contains("a marker is left"));
        std::fs::write(p.join("a.md"), format!("both\n\n\n\n{shown}")).expect("written");
        assert!(f.after().contains("No conflict is marked any more"), "{}", f.after());
    }

    #[test]
    fn what_stages_or_finishes_is_held_and_what_reads_is_not() {
        use ca_agent::policy::{Decision, Policy, Rules};
        let mut p = Policy::new(Mode::Yolo, Rules::default());
        let rules = held_rules();
        p.not_for_now(&rules.iter().map(String::as_str).collect::<Vec<_>>(), HELD);
        let said = |c: &str| p.decide("run_shell", ca_tools::Kind::Shell, c);
        for c in [
            "git add .",
            "git commit",
            "git -C sub commit -m x",
            "git -c core.editor=true rebase --continue",
            "GIT_EDITOR=true git merge --continue",
            "/usr/bin/git merge --abort",
            "cargo test && git stash",
            "sh -c 'git checkout --theirs a.txt'",
            "git cherry-pick --skip",
            "git apply --cached a.patch",
            "git apply -v --index a.patch",
            "git read-tree HEAD",
            "git update-ref HEAD abc",
            "git mergetool",
            "git pull",
        ] {
            assert!(matches!(said(c), Decision::Refuse(_)), "{c}");
        }
        for c in [
            "git diff",
            "git show :2:./src/add.rs",
            "git log --merge -p",
            "git merge-base --all a b",
            "git status",
            "git apply a.patch",
            "cargo add serde",
        ] {
            assert_eq!(said(c), Decision::Run, "{c}");
        }
    }

    #[test]
    fn a_rebase_a_cherry_pick_and_a_stash_are_told_apart() {
        let d = conflicted();
        let p = d.path();
        assert!(run(p, &["merge", "--abort"]) && !run(p, &["cherry-pick", "feature"]));
        assert_eq!(found(p, "").kind, "cherry-pick");
        assert!(run(p, &["cherry-pick", "--abort"]) && !run(p, &["rebase", "feature"]));
        let f = found(p, "");
        assert_eq!((f.kind, f.incoming.as_str()), ("rebase", "main"));
        assert!(f.finish().contains("git rebase --continue"));
        assert!(run(p, &["rebase", "--abort"]));
        std::fs::write(p.join("a b.txt"), "mine\nHeading\n=======\ntwo\n").expect("written");
        assert!(run(p, &["stash"]) && run(p, &["checkout", "-q", "feature"]) && !run(p, &["stash", "pop"]));
        let mut f = found(p, "");
        assert_eq!((f.kind, f.files.len()), ("", 1), "{}", git_says(p, &["status"]));
        assert!(f.ask(&Window::default()).0.starts_with("Resolve the conflicts of the changes applied here"));
    }

    #[test]
    fn a_long_list_keeps_to_its_share_of_a_small_window() {
        let file = |n: usize| {
            let path = format!("src/some/folder/of/the/project/file{n}.rs");
            File { shown: path.clone(), path, places: (1..40).collect(), own: Own::new() }
        };
        let mut f = Found { inside: true, files: (0..500).map(file).collect(), kind: "merge", ..Found::default() };
        let (ask, over) = f.ask(&Window { size: 16_384, ..Window::default() });
        assert!(ask.chars().count() < 6_500, "{}", ask.chars().count());
        assert!(over > 0 && f.files.len() + over == 500, "those left are not worked on");
    }
}

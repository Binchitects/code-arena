//! `code-arena chat`: a conversation in this terminal. The prompt is edited in place; the answer streams; what is
//! typed while a turn runs is read by the model at the turn's next step, or queued for when the work is over; Ctrl+C
//! stops the turn and keeps what was said.

mod aside;
mod editor;
pub(crate) mod history;
mod image;
mod pr;
mod question;
mod queue;
mod review;
mod watch;

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ca_agent::{Answer, Approver, Mode, Question, TurnError};
use ca_tools::checkpoints::Changed;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::{cursor, execute, queue, terminal};
use tokio::sync::{mpsc, oneshot};
use unicode_width::UnicodeWidthChar;
use zeroize::Zeroizing;

use crate::app::App;
use crate::push::What;
use crate::push::teller::{Seat, Teller};
use crate::run::{Progress, usage_line};
use crate::session::{self, Opts, Prepared, Resume};
use crate::ui::{self, Ui};
use editor::{Action, Editor};
use history::InputHistory;

const PROMPT: &str = "› ";
/// How long `/model NAME` waits for the list, of a name it does not have.
const ASK_MODELS: Duration = Duration::from_secs(8);

/// Raw mode while the chat runs, given back however it ends.
struct RawMode;

impl RawMode {
    /// `focus`: the terminal is asked to say when it comes to the front and goes behind.
    fn on(focus: bool) -> std::io::Result<Self> {
        terminal::enable_raw_mode()?;
        let _ = execute!(std::io::stdout(), event::EnableBracketedPaste);
        FOCUS.store(focus, std::sync::atomic::Ordering::SeqCst);
        say_focus(true);
        ui::set_raw(true);
        Ok(RawMode)
    }
}

/// Whether the terminal was asked to say when it is in front (for Ctrl+Z, which gives the terminal back meanwhile).
static FOCUS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Asks the terminal to say when it is in front, or no longer, where the chat has it so.
fn say_focus(on: bool) {
    if FOCUS.load(std::sync::atomic::Ordering::SeqCst) {
        let _ = match on {
            true => execute!(std::io::stdout(), event::EnableFocusChange),
            false => execute!(std::io::stdout(), event::DisableFocusChange),
        };
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        say_focus(false);
        let _ = execute!(std::io::stdout(), event::DisableBracketedPaste);
        let _ = terminal::disable_raw_mode();
        ui::set_raw(false);
    }
}

/// The keys, from a thread of their own: the terminal is read by nothing else. What says whether the person is at it
/// (`seat`) is taken here: whether it is in front goes no further.
fn spawn_input(seat: Arc<Seat>) -> mpsc::UnboundedReceiver<Event> {
    let (tx, rx) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        while let Ok(e) = event::read() {
            match &e {
                Event::FocusGained | Event::FocusLost => {
                    seat.front(e == Event::FocusGained);
                    continue;
                }
                Event::Key(_) | Event::Paste(_) => seat.key(),
                _ => {}
            }
            if tx.send(e).is_err() {
                break;
            }
        }
    });
    rx
}

/// Where the prompt was drawn, so it can be drawn again in place.
#[derive(Default)]
struct Drawn {
    /// Rows from the prompt's first row to the cursor's.
    cursor_row: u16,
}

/// Draws the prompt and its text (lines after the first indented as the prompt), the cursor where it is.
fn draw(ed: &Editor, drawn: &mut Drawn) {
    // A terminal that says no size (0) is taken as 80 columns.
    let width = terminal::size().ok().map(|(w, _)| w as usize).filter(|w| *w >= 10).unwrap_or(80);
    let mut o = std::io::stdout().lock();
    if drawn.cursor_row > 0 {
        let _ = queue!(o, cursor::MoveUp(drawn.cursor_row));
    }
    let _ = queue!(o, cursor::MoveToColumn(0), terminal::Clear(terminal::ClearType::FromCursorDown));
    let (mut row, mut col) = (0usize, PROMPT.chars().count());
    let (mut cur_row, mut cur_col) = (0usize, col);
    let mut text = String::from(PROMPT);
    for (i, c) in ed.text().chars().enumerate() {
        if i == ed.cursor() {
            (cur_row, cur_col) = (row, col);
        }
        if c == '\n' {
            text.push_str("\r\n  ");
            row += 1;
            col = 2;
            continue;
        }
        let w = c.width().unwrap_or(1);
        if col + w > width {
            row += 1;
            col = 0;
            text.push_str("\r\n");
        }
        text.push(c);
        col += w;
    }
    if ed.cursor() >= ed.text().chars().count() {
        (cur_row, cur_col) = (row, col);
    }
    let _ = o.write_all(text.as_bytes());
    if row > cur_row {
        let _ = queue!(o, cursor::MoveUp((row - cur_row) as u16));
    }
    let _ = queue!(o, cursor::MoveToColumn(cur_col as u16));
    let _ = o.flush();
    drawn.cursor_row = cur_row as u16;
}

/// Leaves the prompt's drawing as it is and goes below it.
fn finish_prompt(ed_text: &str, drawn: &mut Drawn) {
    let rows = ed_text.matches('\n').count() as u16;
    let mut o = std::io::stdout().lock();
    if rows > drawn.cursor_row {
        let _ = queue!(o, cursor::MoveDown(rows - drawn.cursor_row));
    }
    let _ = o.write_all(b"\r\n");
    let _ = o.flush();
    drawn.cursor_row = 0;
}

/// Takes the prompt's drawing away, to print above it (the web's news); it is drawn again after.
fn clear_prompt(drawn: &mut Drawn) {
    let mut o = std::io::stdout().lock();
    if drawn.cursor_row > 0 {
        let _ = queue!(o, cursor::MoveUp(drawn.cursor_row));
    }
    let _ = queue!(o, cursor::MoveToColumn(0), terminal::Clear(terminal::ClearType::FromCursorDown));
    let _ = o.flush();
    drawn.cursor_row = 0;
}

/// A question the turn waits on, answered by the next key.
type Pending = Arc<Mutex<Option<oneshot::Sender<Answer>>>>;

/// sudo's password while it is asked for: what is typed so far (never shown), and where it goes once Enter is
/// pressed (none: cancelled).
type Secret = Arc<Mutex<Option<(Zeroizing<String>, oneshot::Sender<Option<Zeroizing<String>>>)>>>;

/// Asks for sudo's password in this terminal: the keys typed go to it, drawn as nothing, until Enter (Esc or Ctrl+C
/// cancels). It is given to sudo alone and wiped; never kept in the history or shown.
struct KeyPassword {
    ui: Ui,
    secret: Secret,
    /// Held while one is asked: two commands ask one after another.
    asking: tokio::sync::Mutex<()>,
    teller: Arc<Teller>,
}

#[async_trait::async_trait]
impl ca_tools::root::Password for KeyPassword {
    async fn ask(&self, command: &str) -> Option<Zeroizing<String>> {
        let _one = self.asking.lock().await;
        let _told = self.teller.waits();
        let (tx, rx) = oneshot::channel();
        if let Ok(mut s) = self.secret.lock() {
            *s = Some((Zeroizing::new(String::new()), tx));
        }
        ui::out(&format!(
            "\x07{} {}\n  {}  ",
            self.ui.accent("sudo asks for your password to run:"),
            self.ui.dim(&shown_subject(command)),
            self.ui.bold("Password (not shown; it goes to sudo only; Esc cancels):")
        ));
        rx.await.ok().flatten()
    }
}

/// A key while sudo's password is asked for: typed into it, Enter gives it, Esc or Ctrl+C cancels. `false` when
/// none is asked for (the key is the rest's).
fn password_key(secret: &Secret, ev: &Event) -> bool {
    let Ok(mut slot) = secret.lock() else { return false };
    let Some((typed, _)) = slot.as_mut() else { return false };
    // Pasted (the terminal brackets a paste): taken whole, past a line break it may end with.
    if let Event::Paste(text) = ev {
        typed.push_str(text.trim_end_matches(['\r', '\n']));
        return true;
    }
    let Event::Key(k) = ev else { return true };
    if k.kind != KeyEventKind::Press {
        return true;
    }
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    match k.code {
        KeyCode::Enter => {
            if let Some((typed, tx)) = slot.take() {
                ui::out("\n");
                let _ = tx.send(Some(typed));
            }
        }
        KeyCode::Esc => {
            if let Some((_, tx)) = slot.take() {
                ui::out("cancelled\n");
                let _ = tx.send(None);
            }
        }
        KeyCode::Char('c') if ctrl => {
            if let Some((_, tx)) = slot.take() {
                ui::out("cancelled\n");
                let _ = tx.send(None);
            }
        }
        KeyCode::Backspace => {
            typed.pop();
        }
        KeyCode::Char(c) if !ctrl => typed.push(c),
        _ => {}
    }
    true
}

struct KeyApprover {
    ui: Ui,
    pending: Pending,
    /// The agent's own questions, answered on a line (`question`).
    asked: question::Asked,
    /// Held while a question waits: sub-agents reading together ask one after another.
    asking: tokio::sync::Mutex<()>,
    /// Tells a person who is away that a question waits.
    teller: Arc<Teller>,
}

#[async_trait::async_trait]
impl Approver for KeyApprover {
    async fn ask(&self, q: &Question<'_>) -> Option<Answer> {
        let _one = self.asking.lock().await;
        let _told = self.teller.waits();
        // Made before the answer's channel, so that it is let go after it.
        let _taken_back = TakenBack { approver: self, why: q.withdrawn };
        let (tx, rx) = oneshot::channel();
        if let Ok(mut p) = self.pending.lock() {
            *p = Some(tx);
        }
        let shown = shown_subject(q.subject);
        let change = asked_change(q, 24);
        let change: String = change.iter().map(|l| format!("\n  {}", painted_change(self.ui, l))).collect();
        let laya = q.risk.map(|r| format!("\n  {}", self.ui.yellow(&r.line()))).unwrap_or_default();
        let keys = if q.always.is_some() { "[y]es  [n]o  [a]lways for this session" } else { "[y]es  [n]o" };
        ui::out(&format!(
            "\x07{} {}{change}{laya}{}\n  {}  ",
            self.ui.accent(&what_is_asked(q)),
            self.ui.dim(&shown),
            why_shown(q).map(|w| format!("\n  {}", self.ui.yellow(w))).unwrap_or_default(),
            self.ui.bold(keys)
        ));
        rx.await.ok()
    }

    async fn question(&self, q: &ca_agent::ask_person::Asking<'_>) -> ca_agent::ask_person::Reply {
        let _one = self.asking.lock().await;
        let _told = self.teller.waits();
        question::ask(self.ui, &self.asked, q).await
    }

    fn shows_questions(&self) -> bool {
        true
    }
}

/// A question taken back while it waited (the mode changed to one that refuses its call): the next key is not its
/// answer, and the person is told why.
struct TakenBack<'a> {
    approver: &'a KeyApprover,
    why: Option<&'a std::sync::OnceLock<String>>,
}

impl Drop for TakenBack<'_> {
    fn drop(&mut self) {
        let Some(why) = self.why.and_then(|w| w.get()) else { return };
        if let Ok(mut p) = self.approver.pending.lock()
            && p.as_ref().is_some_and(|tx| tx.is_closed())
        {
            p.take();
        }
        let ui = self.approver.ui;
        ui::out(&format!("{}\n", ui.yellow(&format!("not asked any more: {why}"))));
    }
}

/// A question of the `task` tool in words of its own (a sub-agent's task handed to another program, or what that one
/// changed put into the folder): what is allowed is in its title alone.
fn in_its_title(q: &Question<'_>) -> bool {
    q.tool == "task" && !q.title.starts_with("Allow ")
}

/// What is asked, in the words the line begins with: whose question it is, where another program asks, and the tool;
/// else the title where it alone says it.
pub(crate) fn what_is_asked(q: &Question<'_>) -> String {
    if in_its_title(q) {
        return q.title.to_string();
    }
    let who = q.by().map(|who| format!("{who} asks: ")).unwrap_or_default();
    format!("{who}Allow {}?", q.tool)
}

/// Why it is asked, where the title says it and is not shown whole.
pub(crate) fn why_shown<'a>(q: &Question<'a>) -> Option<&'a str> {
    if in_its_title(q) { None } else { why_asked(q.title) }
}

/// What a question's title says after its question: why it asks ("You said \"always\" to this before …"), or what to
/// mind ("It runs outside the sandbox."); of a change of several files, those files.
pub(crate) fn why_asked(title: &str) -> Option<&str> {
    // The title of another question may name a file before its own words, and a file one of these after them: neither
    // name is to be taken for the question's end.
    let files = ca_agent::policy::title(ca_tools::code_change::NAME, ca_tools::Kind::Edit);
    let why = title.strip_prefix(files.as_str()).or_else(|| title.rsplit_once("? ").map(|(_, why)| why));
    why.map(str::trim).filter(|why| !why.is_empty())
}

/// A question's subject as the chat shows it. Whole up to 300 characters; past that each line is cut on its own at 300,
/// so a long one does not hide the next (`run_steps` asks of its checks a line each), the first 8 lines always and more
/// while they fit in 1200 characters. Nothing is cut without saying how much.
pub(crate) fn shown_subject(subject: &str) -> String {
    const LINE: usize = 300;
    if subject.chars().count() <= LINE {
        return subject.lines().collect::<Vec<_>>().join("\n  ");
    }
    let all: Vec<&str> = subject.lines().collect();
    let (mut shown, mut used) = (Vec::new(), 0);
    for l in &all {
        let n = l.chars().count();
        let mut line: String = l.chars().take(LINE).collect();
        if n > LINE {
            line.push_str(&format!(" … {} more characters", n - LINE));
        }
        let cost = n.min(LINE) + 1;
        if shown.len() >= 8 && used + cost > 4 * LINE {
            break;
        }
        used += cost;
        shown.push(line);
    }
    if shown.len() < all.len() {
        shown.push(format!("… and {} more lines", all.len() - shown.len()));
    }
    shown.join("\n  ")
}

/// The lines an edit takes away (`-`) and puts in (`+`), for the question before it; a place named by line number, that
/// every place with a text is changed, and what a text not compared with its file is, are said above them. The first
/// `most` of them when they are many, with how many more there are. None for any other call.
pub(crate) fn asked_change(q: &Question<'_>, most: usize) -> Vec<String> {
    const LINE: usize = 160;
    // No control character, of the file's or the call's, is the terminal's to act on. What turns the words around may
    // be a text's own, so it stays in a line of the session's agent, never in what another program gave.
    let turns = |c: char| matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let by_another = q.by().is_some();
    let bad = |c: char| (c.is_control() && c != '\t') || (by_another && turns(c));
    let shown = |text: &str| -> String {
        let mut line: String = text.chars().take(LINE).map(|c| if bad(c) { '\u{FFFD}' } else { c }).collect();
        if let Some(more) = text.chars().count().checked_sub(LINE).filter(|n| *n > 0) {
            line.push_str(&format!(" … {more} more characters"));
        }
        line
    };
    let mut lines = Vec::new();
    let mut more = 0;
    let mut put = |line: &dyn Fn() -> String| if lines.len() < most { lines.push(line()) } else { more += 1 };
    let changes = crate::ask_change::changes(q, q.workspace).unwrap_or_default();
    let until = std::time::Instant::now() + crate::ide_diffs::DEADLINE;
    for (i, change) in changes.iter().enumerate() {
        if let Some(file) = change.heading(q.workspace) {
            put(&|| file.clone());
        }
        if let Some(at) = change.at {
            put(&|| format!("line {}", shown(at)));
        }
        if change.everywhere {
            put(&|| "In every place that has this text:".to_string());
        }
        if let Some(apart) = change.apart {
            put(&|| apart.said().to_string());
        }
        let old = change.old.as_deref().unwrap_or_default();
        let until = crate::ide_diffs::part_of(until, changes.len() - i);
        let diff = similar::TextDiff::configure().deadline(until).diff_lines(old, change.new);
        for c in diff.iter_all_changes() {
            let sign = match c.tag() {
                similar::ChangeTag::Delete => '-',
                similar::ChangeTag::Insert => '+',
                similar::ChangeTag::Equal => continue,
            };
            put(&|| format!("{sign}{}", shown(c.value().trim_end_matches(['\r', '\n']))));
        }
    }
    if more > 0 {
        lines.push(format!("… and {more} more lines"));
    }
    lines.extend(crate::ask_change::more_files(q).map(|files| format!("… and {files}")));
    lines
}

fn painted_change(ui: Ui, line: &str) -> String {
    match line.chars().next() {
        Some('+') => ui.green(line),
        Some('-') => ui.red(line),
        _ => ui.dim(line),
    }
}

/// `/thinking` alone: the level in force, and the ones the model offers.
fn thinking_said(p: &session::Prepared) -> String {
    let now = crate::ide::thinking_name(&p.agent.thinking);
    match session::levels_of(p, &p.agent.model) {
        Some([]) => format!("Thinking: {now}. {} offers no level: it thinks as it does by itself.", p.agent.model),
        Some(levels) => {
            let all: Vec<String> = levels
                .iter()
                .map(|l| if l.label.is_empty() { l.level.clone() } else { format!("{} ({})", l.level, l.label) })
                .collect();
            format!("Thinking: {now}. {} offers default, {}.", p.agent.model, all.join(", "))
        }
        None => format!("Thinking: {now} (default, off, low, medium, high, xhigh, max)."),
    }
}

/// What `/team` says: whether team mode is on, and what it costs.
pub fn team_said(p: &session::Prepared) -> String {
    match p.team {
        Some(n) => format!(
            "Team mode is on: for a larger task the agent thinks at its highest level, plans, hands independent parts to up to {n} sub-agents per message and has a checker look for what is wrong before it answers. Takes longer and uses many more tokens. /team off turns it off."
        ),
        None => "Team mode is off. /team on: for larger tasks, plan, split the work among helpers and check the result (takes longer, uses many more tokens).".into(),
    }
}

/// The chat's own commands; anything else starting with `/` goes to the model as typed.
fn help() -> &'static str {
    "/help                 these commands\n\
/model [name]         show the models, or switch\n\
/mode [mode]          show the mode, or switch: ask, auto-edit, plan, yolo\n\
/thinking [level]     show the model's levels, or set one: default, off, low, medium, high, xhigh, max\n\
/team [on|off]        team mode: plan, helpers at once, a checker; much more tokens\n\
/route [KIND ...]     which model and thinking a kind of request takes: /route summary model=small thinking=off\n\
/cost                 tokens spent in this session, and what they cost by your prices (models.prices)\n\
/stats                this session's time, speed (tokens a second, first token, thinking) and tokens\n\
/context              what fills the model's window, piece by piece\n\
/compact [WORDS]      summarize the older part of the conversation now, with WORDS kept in mind\n\
/btw QUESTION         ask on the side: answered from the conversation, not kept in it\n\
/recap                a few lines on where this session stands, not kept in the conversation\n\
/continue             go on with a turn that was cut off because Code Arena closed during it\n\
/queued [WORDS]       the messages queued for when the work is over, also while it works: hold holds them, send continues,\n\
                      discard clears; now N runs one next, drop N removes it, up N and down N move it, edit N WORDS changes it\n\
/clear                a new session (the last stays saved)\n\
/resume [id]          the folder's sessions, or switch to one\n\
/output-style [NAME]  how the agent talks: default, explanatory, learning, or one of yours\n\
/fork [N]             carry on in a copy of this session (of before question N); this one stays as it was\n\
/image [PATH | clear] a picture for your next message (@picture.png in it does the same); alone, what waits\n\
/screenshot [window] [SECONDS] [full] a picture of your screen, or of one window, for your next message\n\
/jobs [stop N]        commands run with no time limit or in the background; stop N stops one (stop-left: those from before)\n\
/tools [on|off NAME]  the tools, by group; turn a tool or a server's tools on or off for this session\n\
/index [off|on|rebuild] the code index: what it holds; off or on for this session, or read again whole\n\
/coverage [REPORT]      which lines changed in this session (or on the branch) the tests do not run\n\
/permissions [allow|deny RULE]  the kept rules, and more for this session\n\
/compact-at [% [%]]   when the session compacts, and what it keeps; off for only when a request would not fit\n\
/sandbox              what commands in the sandbox may do\n\
/rewind [N] [code|chat] [keep|overwrite]  your questions; /rewind N goes back to before question N, after a restart too;\n\
                      keep or overwrite: files changed since the agent wrote them. What commands changed is not put back\n\
/export [FILE]        this session as Markdown to read or share (HTML when FILE ends in .html); it may hold secrets\n\
/share [yes]          this session's chat in Arena, opened at its page to share it from there (/share yes after the warning)\n\
/search WORDS         earlier sessions in this folder that said these words\n\
/commands             your own and the project's commands, sub-agents and skills\n\
/skills               the skills; /skills import PATH [--to project|mine|arena] [--replace] (a .zip, a folder, a SKILL.md);\n\
                      /skills export NAME [PATH.zip]\n\
/NAME [words]         a command or a skill, with your words\n\
/mcp                  Arena's, Core Intel's and your MCP servers: connected or not, and why;\n\
                      /mcp login NAME | logout NAME signs in to one of yours in your browser\n\
/plan                 the working plan; /plan approve [ask] | change N what | another why | reject why reviews a proposed one;\n\
                      /plan undo N [overwrite] puts the files back as before step N (not what commands changed); /plan resume carries on the last session's plan;\n\
                      /plan edit says where the plan's file (.code-arena/plans) is, /plan reload reads your changes\n\
/backlog              the backlog: the longer task list the agent keeps with the project (shared with its sub-agents)\n\
/checklist [N|NAME|off]  your checklists; turn one on (the model ticks each item), tick N, new NAME: a; b, edit N: a; b, delete N\n\
/memory [forget N | search W | stats | export [F.md] | import F.md]  what is remembered (Arena's, else this machine's)\n\
/remember [--person] TEXT  keep a memory for this project (or, with --person, for every project)\n\
/projects             your projects in Arena; /project N puts this session in one (off: none), and the folder's\n\
                      next sessions; on Arena's models a session needs one before anything is sent\n\
/project new NAME[: WHAT]  makes a project in Arena with this repository, and puts this session in it\n\
/project show         the session's project: its repositories, goals and tasks\n\
/assistant [N|off]    your assistants in Arena; work as one\n\
/arena-agents [run N] your agents in Arena (Agent Studio); run one, told when it ends\n\
/arena-tasks [run N|runs N] your scheduled tasks in Arena; run one now, or its last runs\n\
/goal [TEXT | pause | resume | cancel | drop N]  goal mode: the agent works until TEXT is met; --check CMD or --when
                      CONDITION says how it is checked; until met unless --steps N --minutes N --tokens N --cost N give
                      limits (--cost: money, by models.prices)
                      (only those given count; --until-met drops them)\n\
/commit [yes|no]      commits of the working tree's changes, grouped and written by the model; yes makes them; an entry
                      for the changelog comes with them where one is missing (/commit no changelog leaves it out)\n\
/docs check [BASE]    docs that mention what the changes not committed yet (or since BASE) removed, renamed or changed\n\
/review [security] [BASE]  a reviewer reads the changes not committed yet (or this branch over BASE) and says what is
                      wrong, the worst first with path:line; security: security faults alone; it only reads, Ctrl+C
                      stops it\n\
/pr [BASE] [draft|ready] [--remote NAME]  open a pull request (GitLab: a merge request) for this branch through your
                      gh or glab: the model writes it, you are shown what goes where, and nothing is sent before your yes\n\
/pr watch [N] | stop  follow the checks of this branch's pull request: what fails is given to the agent (3 times, or N),
                      and you are asked before a fix is pushed (/pr yes, /pr no); stop ends it\n\
/best N [--all] TASK  N tries (2 to 4) at a task, one after another, each in a copy of the folder; it stops at the first
                      that passes the project's check, or makes all; you pick one, or none; --max-cost N for all of them\n\
/upgrade [PACKAGE] [--list]  what this project depends on and what is out of date or has an advisory; then (without
                      --list) each is upgraded in a copy of the folder, checked, and offered to you\n\
/test-strength [--base REF]  do the tests notice the change? Its code is taken back in a copy, its tests stay\n\
/resolve [PATH]       the agent resolves the conflicts of the merge, rebase or cherry-pick under way (or only PATH's):
                      it edits and tests; you stage, commit, continue or abort\n\
/loop [EVERY [--edits] PROMPT | stop N]  run PROMPT every 30m (2h, 1d) as a background sub-agent while the session is open\n\
/hooks [trust]        the hooks that run; trust runs the project's own\n\
/trust [yes|parent|no]  whether this folder's own programs may start (its language servers, the project's tools)\n\
/plugin [WORDS]       your plugins; catalogue add ADDRESS, search WORDS, show NAME, install NAME@CATALOGUE, update\n\
/rate up|down [REASON] [words]  rate the last answer (a down one's REASON: wrong, incomplete, too_long, unsafe,
                      ignored_instructions, other); /rate clear takes it back; sent to Arena with the chat
/sync [on|off|all]    where this session stands with its chat in Arena; off keeps it here only; all sends every session here\n\
/web [N]              your chats in Arena; /web N continues one here\n\
/exit                 leave (also Ctrl+D)\n\
!command              run a command yourself, never asked about; its output goes with your next message\n\
\n\
Keys: Tab while the model thinks skips its thinking for that turn; Shift+Tab while it works changes the mode (ask, auto-edit, plan) from its next call, as /mode does; Enter sends;\n\
while the agent works Enter sends into this run and Ctrl+O queues for when it is over (chat.whileWorking: queue has it the other way); Alt+Enter (or a line ending in \\) starts a new line; ↑ ↓ bring back what you sent;\n\
Ctrl+C stops a turn (at the prompt it clears the line; twice on an empty one leaves); Ctrl+Z stops code-arena."
}

pub struct ChatArgs {
    pub opts: Opts,
    pub resume: Resume,
    pub first: Option<String>,
    /// `--resume` with no id: choose from a list.
    pub choose: bool,
    /// `--web N|ID`: start in one of the person's chats in Arena, as `/web N` does.
    pub web: Option<String>,
}

pub async fn run(app: &mut App, args: ChatArgs) -> anyhow::Result<i32> {
    let ui = app.ui;
    let pending: Pending = Arc::new(Mutex::new(None));
    let asked = question::Asked::default();
    // Whether the person is at this terminal, and the notices to them when they are not (`push`).
    let seat = Arc::new(Seat::default());
    let unsent = Arc::new(Mutex::new(None::<String>));
    let teller = {
        let (seat, unsent) = (seat.clone(), unsent.clone());
        Arc::new(Teller::new(Arc::new(move || Some(seat.away())), move |why| {
            if let Ok(mut u) = unsent.lock() {
                *u = Some(why);
            }
        }))
    };
    let approver = Arc::new(KeyApprover {
        ui,
        pending: pending.clone(),
        asked: asked.clone(),
        asking: Default::default(),
        teller: teller.clone(),
    });
    let secret: Secret = Arc::default();
    let password = ca_tools::root::Asker(Arc::new(KeyPassword {
        ui,
        secret: secret.clone(),
        asking: Default::default(),
        teller: teller.clone(),
    }));
    let mut resume = args.resume.clone();
    if args.choose {
        let chosen = choose_session(app, &args.opts)?;
        resume = match (resume, chosen) {
            (Resume::Fork(_), c @ Resume::Id(_)) => Resume::Fork(Box::new(c)),
            (_, c) => c,
        };
    }
    // Keys are read from the start: what is typed while the session gets ready waits for the prompt.
    let tells = crate::push::Sender::of(&app.settings, &app.paths.config, std::path::Path::new(""), true).is_some();
    let raw = RawMode::on(tells)?;
    let mut keys = spawn_input(seat);
    let mut p = session::prepare(app, &args.opts, approver.clone(), resume).await?;
    crate::backup::timed::watch(&app.paths, &p.notices);
    {
        use crate::ide_update::auto;
        let notices = p.notices.clone();
        auto::watch(app.paths.data.clone(), auto::persons(&app.paths), move |n| {
            notices.lock().map(|mut q| q.push((false, n.said))).is_ok()
        });
    }
    let inbox = Arc::new(Mutex::new(Vec::<String>::new()));
    p.agent.inbox = Some(inbox.clone());
    let hist = InputHistory::new(&app.paths.data, p.agent.ctx.workspace.cwd());
    let mut ed = Editor::new(hist.load());

    let dot = ui.dim("·");
    ui.say(&format!(
        "{} {} {} {dot} {} {dot} {} {dot} {}",
        ui.accent(ca_core::PRODUCT),
        ca_core::VERSION,
        ui.dim(app.edition().name()),
        p.agent.model,
        p.agent.policy.mode().name(),
        ui.dim(&p.folder)
    ));
    if let Some(said) = &p.resumed {
        ui.say(&ui.dim(&format!("Resumed {}, {said}.", p.session)));
        show_last_turns(&p, ui);
    }
    if let Some(w) = &args.web {
        match crate::edition::locked(app.edition(), "/web") {
            Some(why) => ui.say(&ui.yellow(&why)),
            None => web(w, &mut p, app, ui).await?,
        }
    }
    offer_plan_left(&p, ui);
    ui.say(&ui.dim("/help for the commands. Ctrl+C stops a turn; Ctrl+D leaves."));

    let mut ended = match &p.agent.ctx.jobs {
        Some(j) => j.listen(),
        None => mpsc::unbounded_channel().1,
    };
    let _raw = raw;
    // The web's news while the prompt waits: taken in at once.
    let (news_tx, mut news) = mpsc::unbounded_channel::<()>();
    let mut listening: Option<Arc<ca_sync::ChatSync>> = None;
    let watching = session::watch_arena_settings(app, &p.notices);
    let mut drawn = Drawn::default();
    let mut interrupted_once = false;
    let mut status_due = true;
    let mut session_usage = ca_llm::Usage::default();
    let mut shell_output: Option<String> = None;
    let mut pictures = image::Waiting::default();
    let mut first = args.first.clone();
    // Commands typed while a turn ran: they run when it ends, in order.
    let mut after_turn: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    // The messages for when the work is over.
    let mut waiting = queue::Queue::new(enter_queues(app));
    // The watch of a pull request's checks, and what it says meanwhile.
    let mut watch = watch::Watch::new(teller.clone());
    // The conflicts `/resolve` gives to the agent.
    let conflicts = crate::conflicts::Desk::default();

    loop {
        // What waits still, now that a turn took its own.
        {
            let mut words: Vec<String> = after_turn.iter().cloned().collect();
            words.extend(first.iter().cloned());
            waiting.enter_queues = enter_queues(app);
            waiting.settle(&p, &words);
        }
        watch.desk.left(&p.session);
        let mut carry_on = false;
        let line = if let Some((l, carried)) = queued(&mut first, &mut after_turn, &mut p.said_next) {
            carry_on = carried;
            ui.say(&if carried { ui.dim(&format!("{PROMPT}{l}")) } else { format!("{PROMPT}{l}") });
            l
        } else if let Ok(j) = ended.try_recv() {
            carry_on = true;
            job_note(&j, ui)
        } else if let Some(failure) = watch.next(&p.agent.window) {
            carry_on = true;
            failure
        } else if let Some(l) = waiting.next(&p, &app.paths.data) {
            ui.say(&format!("{PROMPT}{l}"));
            l
        } else {
            teller.rests();
            if let Some(said) = waiting.news(&p) {
                ui.say(&ui.yellow(&said));
            }
            // A new session (/clear, /resume, /web) is listened for too.
            if let Some(s) = &p.sync
                && !listening.as_ref().is_some_and(|l| Arc::ptr_eq(l, s))
            {
                s.listen(news_tx.clone());
                listening = Some(s.clone());
            }
            session::say_notices(&p.notices, ui);
            if let Some(why) = unsent.lock().ok().and_then(|mut u| u.take()) {
                ui.say(&ui.dim(&why));
            }
            // The person's status line, after each turn (not each time the prompt is drawn again).
            if status_due {
                status_due = false;
                if let Some(l) = crate::job::status_line(&p) {
                    ui.say(&ui.dim(&l));
                }
                if let Some(cmd) = crate::statusline::command(app) {
                    let input = crate::statusline::input(&p, app, &session_usage);
                    if let Some(l) = crate::statusline::run(&cmd, &input, p.agent.ctx.workspace.cwd()).await {
                        ui.say(&l);
                    }
                }
            }
            draw(&ed, &mut drawn);
            let (told, once) = (&mut watch.told, &mut interrupted_once);
            match read_line(&mut ed, &mut keys, &mut ended, &mut news, told, &mut drawn, once, ui).await {
                Input::Line(l) => l,
                // With nothing in the queue there is nothing to wait for.
                Input::Queue(l) if waiting.line.is_empty() || queue::command(&l).is_some() => l,
                Input::Queue(l) => {
                    match waiting.add(&l) {
                        Ok(said) => ui.say(&ui.dim(&said)),
                        Err(why) => {
                            ui.say(&ui.yellow(&why));
                            ed.set(&l);
                        }
                    }
                    continue;
                }
                Input::News => {
                    if let Some(s) = p.sync.clone() {
                        let taken = s.take_in().await;
                        for line in &taken.said {
                            ui.say(&ui.dim(line));
                        }
                        if taken.any() {
                            session::reload_history(&mut p);
                        }
                    }
                    continue;
                }
                Input::JobEnded(j) => {
                    carry_on = true;
                    job_note(&j, ui)
                }
                Input::Watch(told) => {
                    watch.take(told, ui);
                    continue;
                }
                Input::Leave => {
                    crate::job::ended(&p, "closed");
                    break;
                }
            }
        };
        status_due = true;
        if !carry_on {
            hist.add(&line);
            ed.remember(&line);
        }
        let trimmed = line.trim();
        if trimmed == "/exit" || trimmed == "/quit" {
            break;
        }
        if !carry_on
            && let Some(rest) = queue::command(trimmed)
            && ca_agent::library::load(&p.sources).slash("/queued").is_none()
        {
            ui.say(&waiting.typed(rest, queue::waits(&p), None));
            continue;
        }
        if let Some(cmd) = trimmed.strip_prefix('!') {
            // The person's own: never asked about. One that runs as root runs as such, sudo's password asked here.
            let cmd = cmd.trim();
            if cmd.is_empty() {
                ui.say("Type a command after the !, as in !git status.");
                continue;
            }
            let run = crate::ide_chat::builtins::own_line(&p.agent.ctx, cmd, Some(password.clone()));
            let o = if run.as_root {
                let running = ca_tools::RunShell::run_line(cmd, &run);
                tokio::pin!(running);
                loop {
                    tokio::select! {
                        o = &mut running => break o,
                        // Keys reach the password while it is asked (looked at again every moment); the rest wait
                        // for the prompt, as for any command.
                        Some(ev) = keys.recv(), if secret.lock().is_ok_and(|s| s.is_some()) => {
                            password_key(&secret, &ev);
                        }
                        () = tokio::time::sleep(Duration::from_millis(50)) => {}
                    }
                }
            } else {
                ca_tools::RunShell::run_line(cmd, &run).await
            };
            ui::out(&format!("{}\n", o.text));
            shell_output = Some(format!("I ran `{cmd}` myself:\n{}", o.text));
            continue;
        }
        // Two of the chat's commands work beside the prompt for a while, the keys read meanwhile.
        let beside =
            |name: &str| trimmed.strip_prefix(name).filter(|r| !carry_on && (r.is_empty() || r.starts_with(' ')));
        let pr = beside("/pr")
            .filter(|r| crate::pull_request::is_ours(trimmed, &p.sources) || (watch.desk.busy() && watch::answers(r)));
        if let Some(words) = pr
            && watch.command(words, &p, app, ui)
        {
            continue;
        }
        if let Some(words) = pr.or_else(|| beside("/review")) {
            let mut typed = Editor::default();
            let (skip, live) = (p.agent.skip.clone(), p.agent.policy.live().cloned());
            let working = Working {
                ui,
                pending: &pending,
                asked: &asked,
                skip: &skip,
                inbox: &inbox,
                typed: &mut typed,
                after_turn: &mut after_turn,
                queue: &mut waiting,
                kept: Some((p.store.clone(), p.session.clone())),
                mode: live.as_deref(),
            };
            let mut keys = Keys { keys: &mut keys, secret: &secret };
            let found = if pr.is_some() {
                pr::run(words, &mut p, app, ui, &mut keys, working).await;
                None
            } else {
                review::run(words, &mut p, ui, &mut keys, working).await
            };
            shell_output = [shell_output.take(), found].into_iter().flatten().reduce(|a, b| format!("{a}\n\n{b}"));
            // What was typed meanwhile goes on: a line sent is the next message, one half written waits in the prompt.
            let left: Vec<String> = inbox.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
            if !left.is_empty() {
                first = Some(left.join("\n"));
            } else if !typed.text().is_empty() {
                ed.set(&typed.text());
            }
            continue;
        }
        if let Some((name, words)) = crate::aside::is_ours(trimmed, &p.sources).filter(|_| !carry_on) {
            let mut typed = Editor::default();
            let (skip, live) = (p.agent.skip.clone(), p.agent.policy.live().cloned());
            let working = Working {
                ui,
                pending: &pending,
                asked: &asked,
                skip: &skip,
                inbox: &inbox,
                typed: &mut typed,
                after_turn: &mut after_turn,
                queue: &mut waiting,
                kept: Some((p.store.clone(), p.session.clone())),
                mode: live.as_deref(),
            };
            let mut keys = Keys { keys: &mut keys, secret: &secret };
            aside::run((name, words, trimmed), &mut p, app, ui, &mut keys, working).await;
            let left: Vec<String> = inbox.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
            if !left.is_empty() {
                first = Some(left.join("\n"));
            } else if !typed.text().is_empty() {
                ed.set(&typed.text());
            }
            continue;
        }
        let mut resolving = None;
        if let Some(path) = beside("/resolve").filter(|_| crate::conflicts::is_ours(trimmed, &p.sources)) {
            match conflicts.begin(&p, path).await {
                crate::conflicts::Begun::Said(said) => {
                    ui.say(&said);
                    continue;
                }
                crate::conflicts::Begun::Turn { said, message } => {
                    if !said.is_empty() {
                        ui.say(&said);
                    }
                    resolving = Some((message, trimmed.to_string()));
                }
            }
        }
        let sees = p.agent.gateway.sees_pictures(&p.agent.model);
        if !carry_on
            && let Some(said) =
                pictures.command(trimmed, &p.agent.ctx.workspace, &p.agent.policy, (&p.agent.model, sees))
        {
            ui.say(&said);
            continue;
        }
        if !carry_on && let Some(rest) = crate::screen::is_ours(trimmed, &p.sources) {
            // Then as `/image` adds one.
            let (told, image) = match rest {
                "clear" => (None, "/image clear".to_string()),
                _ => match crate::screen::in_terminal(rest, &p.agent.ctx.workspace, ui, &mut keys).await {
                    Ok(shot) => (Some(shot.text), format!("/image {}", shot.file.display())),
                    Err(why) => {
                        ui.say(&why);
                        continue;
                    }
                },
            };
            let said = pictures.command(&image, &p.agent.ctx.workspace, &p.agent.policy, (&p.agent.model, sees));
            ui.say(&[told, said].into_iter().flatten().collect::<Vec<_>>().join(" "));
            continue;
        }
        // The whole test suite: the keys are read beside it, so that it can be stopped.
        if !carry_on && crate::coverage_cli::is_ours(trimmed, &p.sources) {
            crate::coverage_cli::in_terminal(&app.paths.data, &p.agent.ctx, trimmed, ui, &mut keys).await;
            continue;
        }
        // A sign-in waits for the person: the keys are read beside it.
        if !carry_on && crate::mcp_auth::command::in_terminal(&p.servers, trimmed, ui, &mut keys).await {
            continue;
        }
        if !carry_on
            && resolving.is_none()
            && trimmed.starts_with('/')
            && command(trimmed, &mut p, app, ui, &mut session_usage).await?
        {
            continue;
        }
        // Read again at each message: a command or skill added or changed works now.
        let library = ca_agent::library::load(&p.sources);
        // Of `/resolve` only what they typed is theirs.
        let (asked_to, typed_line) = resolving.unzip();
        let line = if let Some(message) = asked_to {
            message
        } else if !carry_on && trimmed.starts_with('/') {
            match library.slash_recorded(trimmed, &p.skill_record, ca_agent::library::system_clock()) {
                Some(expanded) => expanded,
                None => {
                    let name = trimmed.split_whitespace().next().unwrap_or(trimmed);
                    ui.say(
                        &ui.yellow(&format!("No command or skill {name}: /help, /commands and /skills list them.",)),
                    );
                    waiting.refused = Some(format!("No command or skill {name}."));
                    continue;
                }
            }
        } else {
            line
        };
        // A failed check's log goes alone, so that its turn is known for one: the output waits for their next words.
        let output = shell_output.take_if(|_| !(carry_on && crate::pr_watch::is_failure(&line)));
        let with_output = output.is_some();
        let message = match output {
            Some(s) => format!("{s}\n\n{line}"),
            None => line.clone(),
        };
        // With Farzan: nothing goes to Arena's models or to Arena until the session is in a project; its list is
        // shown to pick from.
        crate::projects::settled(&p).await;
        if let Some(why) = crate::projects::refusal(&p) {
            ui.say(&ui.yellow(&why));
            watch.desk.not_begun(&message, "Pick the project first.");
            waiting.refused = Some(why);
            ui.say(&crate::projects::command("/projects", "", &mut p).await);
            continue;
        }
        let auto_commit = app.settings.bool(&ca_settings::schema::AUTO_COMMIT);
        let dirty_before = if auto_commit { crate::commit::dirty(&p).await } else { vec![] };
        p.memory.end_capture();
        // The models as their server lists them now: asked beside this turn, and taken after it.
        session::look_again(app, &mut p);
        crate::ide_memory::apply(&p.memory, &app.settings, p.agent.window.size);
        watch.desk.before(&mut p, &message).await;
        conflicts.before(&mut p, &line).await;
        session::begin_message_turn(&mut p, ui, &message).await;
        // A turn while a goal is worked on takes no more steps than its budget left; any other runs until it ends.
        crate::goals::budget_turn(&mut p);
        let started = Instant::now();
        let place = p.agent.ctx.workspace.cwd().to_path_buf();
        let sender = crate::push::Sender::of(&app.settings, &app.paths.config, &place, true);
        watch.tells(sender.clone());
        teller.begins(sender);
        let mut progress = Progress::new(ui, true);
        progress.show_thinking = true;
        progress.plan = vec![p.agent.ctx.plan.clone()];
        let mut typed = Editor::default();
        let jobs = p.agent.ctx.jobs.clone();
        let skip = p.agent.skip.clone();
        let live = p.agent.policy.live().cloned();
        // A plan's review, a goal's next turn, a job's end: the session's own turn begins with what the plan has open.
        p.agent.by_itself = carry_on;
        // What a command of theirs printed before the message is not their words: its mentions are not read.
        p.agent.persons_part = session::persons_part(&mut p.said_words, &p.goals.get(), &line, carry_on)
            .or(typed_line)
            .or_else(|| with_output.then(|| line.clone()));
        // sudo's password is asked here, of the person at this terminal (the session may be another since the last).
        p.agent.ctx.root_password = Some(password.clone());
        if let Ok(mut c) = p.crew.lock()
            && let Some(crew) = c.as_mut()
        {
            crew.ctx.root_password = Some(password.clone());
        }
        if !carry_on {
            let (attached, said) = pictures.take((&p.agent.model, p.agent.gateway.sees_pictures(&p.agent.model)));
            p.agent.attached = attached;
            if let Some(said) = said {
                ui.say(&said);
            }
        }
        let result = {
            let turn = p.agent.turn(&message, &mut progress);
            tokio::pin!(turn);
            loop {
                tokio::select! {
                    r = &mut turn => break Some(r),
                    Some(ev) = keys.recv() => {
                        if password_key(&secret, &ev) {
                            continue;
                        }
                        let mut working = Working { ui, pending: &pending, asked: &asked, skip: &skip, inbox: &inbox, typed: &mut typed, after_turn: &mut after_turn, queue: &mut waiting, kept: Some((p.store.clone(), p.session.clone())), mode: live.as_deref() };
                        if working.key(ev) {
                            // The turn stops, and the commands it started with no time limit; those in the background run on.
                            if let Some(j) = &jobs
                                && let Some(t) = j.current_turn()
                            {
                                for id in j.stop_turn(t) {
                                    ui.say(&ui.dim(&format!("Stopped job {id}.")));
                                }
                            }
                            break None;
                        }
                    }
                }
            }
        };
        if !progress.at_line_start {
            ui::out("\n");
        }
        let outcome = match &result {
            Some(Ok(o)) => Some(o.clone()),
            _ => None,
        };
        // How it ended, kept with its request.
        let error = match &result {
            Some(Err(e)) => e.to_string(),
            _ => String::new(),
        };
        let ended = match &result {
            Some(Ok(_)) => session::Ended::Ok,
            Some(Err(_)) => session::Ended::Failed(&error),
            None => session::Ended::Stopped,
        };
        // Stopped: the calls it left running or waiting get their result now, kept beside them, and what the answer it
        // was writing got to is kept as its answer. Before its end is kept: a message whose page was still being read
        // is only kept here.
        if result.is_none() {
            if let Ok(mut g) = pending.lock() {
                g.take();
            }
            p.agent.close_open_calls();
            p.agent.keep_cut_answer();
        }
        let stopped = result.is_none();
        // Its request (none: never kept, as a hook blocked it): what it used is kept by it.
        let request = p.store.lock().ok().and_then(|store| session::end_turn(&store, &p.session, ended));
        let took = started.elapsed();
        let tokens = outcome.as_ref().map(|o| o.usage).unwrap_or_default();
        let mut used = session::usage_kept(&tokens, took, &p.agent.model);
        let cost = session::keep_cost(&p, &mut used);
        match result {
            None => {
                let after = crate::run::took_words(took.as_millis() as u64);
                ui.say(&ui.yellow(&format!("Stopped after {after}. What was said is kept.")));
            }
            Some(Ok(out)) => {
                session_usage.add(out.usage);
                p.nudge = out.steps >= 8;
                let cost = crate::cost::words(&cost, &p.agent.gateway.meter.currency());
                let cost = cost.map(|c| format!(" · {c}")).unwrap_or_default();
                ui.say(&ui.dim(&format!("{}{cost} · {}", usage_line(&out, took), context_line(&p.agent))));
                if took.as_secs() > 10 {
                    ui::out("\x07");
                }
            }
            Some(Err(TurnError::Llm(e))) => {
                ui.say(&ui.red(&e.to_string()));
                ui.say(&ui.dim(&format!("After {}.", crate::run::took_words(took.as_millis() as u64))));
            }
            Some(Err(e)) => {
                ui.say(&ui.red(&e.to_string()));
                ui.say(&ui.dim(&format!("After {}.", crate::run::took_words(took.as_millis() as u64))));
            }
        }
        // An edit a server would have checked, in a folder they have not answered for: how to have it, once.
        if let Some(server) = p.agent.ctx.diagnostics.as_ref().and_then(|d| d.waits_for_trust())
            && crate::ide_trust::is_ours(&p.sources)
            && crate::ide_trust::tell_once(&app.paths.data, p.agent.ctx.workspace.root())
        {
            ui.say(&ui.dim(&format!("{server} is installed. /trust lets it check edits here.")));
        }
        // Its time and tokens kept with it, for the IDE's footer when the session is taken up there (the time's parts
        // are not measured here: the footer says the whole only).
        if let Ok(store) = p.store.lock() {
            session::keep_usage(&store, &p.session, request, &used);
        }
        if let Some(s) = &p.sync {
            s.end_turn_soon();
        }
        // git.autoCommit: the turn's own changes, as commits the model groups.
        // A watched check's fix is committed by the watch, below.
        if auto_commit
            && !watch.desk.fixing()
            // The person stages and commits what was in conflict.
            && !conflicts.working()
            && let Some(o) = &outcome
            && !o.wrote.is_empty()
        {
            let review = app.settings.bool(&ca_settings::schema::AUTO_COMMIT_REVIEW);
            if let Some(said) =
                crate::commit::after_turn(&mut p, &o.wrote, &dirty_before, review, o.failing_check.as_deref(), ui).await
            {
                ui.say(&said);
            }
        }
        session::keep_window(app, &p);
        if let Some(said) = session::take_look(app, &mut p) {
            ui.say(&ui.dim(&said));
        }
        let fixed = match &outcome {
            Some(o) => crate::pr_watch::Ended::of(o),
            None if error.is_empty() => crate::pr_watch::Ended::Stopped,
            None => crate::pr_watch::Ended::Failed(&error),
        };
        watch.desk.after(&mut p, &message, fixed).await;
        if let Some(said) = conflicts.after(&mut p).await {
            ui.say(&said);
        }
        // Goal mode: the check runs, and the next goal turn starts by itself while the goal is worked on. Ctrl+C stops
        // the check as it stops a turn: the goal is paused.
        if let Some(check) = crate::goals::GoalCheck::of(&mut p, outcome.as_ref(), started.elapsed()) {
            let checked = {
                let wait_said = |t: &str| ui.say(&ui.dim(t));
                let running = check.run_saying(&wait_said);
                tokio::pin!(running);
                loop {
                    tokio::select! {
                        said = &mut running => break Some(said),
                        Some(ev) = keys.recv() => {
                            if password_key(&secret, &ev) {
                                continue;
                            }
                            let mut working = Working { ui, pending: &pending, asked: &asked, skip: &skip, inbox: &inbox, typed: &mut typed, after_turn: &mut after_turn, queue: &mut waiting, kept: Some((p.store.clone(), p.session.clone())), mode: live.as_deref() };
                            if working.key(ev) {
                                break None;
                            }
                        }
                    }
                }
            };
            let said = checked.unwrap_or_else(|| {
                // A question its sub-agent asked is let go with it, and the commands it started with no time limit
                // stop, as a turn's do.
                if let Ok(mut g) = pending.lock() {
                    g.take();
                }
                if let Some(j) = &jobs
                    && let Some(t) = j.current_turn()
                {
                    for id in j.stop_turn(t) {
                        ui.say(&ui.dim(&format!("Stopped job {id}.")));
                    }
                }
                check.stopped()
            });
            if !said.is_empty() {
                ui.say(&ui.yellow(&said));
            }
            if let Some(next) = p.goals.get().prompt() {
                p.said_next = Some(next);
            }
        }
        // The run is over when nothing carries it on: a goal's next turn, or a line the person sent meanwhile.
        // A watched check's fix goes on in the question before its push, which tells of itself.
        let how = match (&outcome, stopped) {
            _ if watch.desk.offers() => None,
            (Some(o), _) => Some(What::of_turn(o, &p.goals.get())),
            (None, stopped) => (!stopped).then_some(What::Failed),
        };
        // A turn stopped, or that failed, holds the queue: nothing of it begins by itself.
        waiting.line.ended(stopped, !stopped && outcome.is_none());
        let goes_on = p.said_next.is_some()
            || waiting.line.ready(queue::waits(&p))
            || !after_turn.is_empty()
            || inbox.lock().is_ok_and(|q| !q.is_empty());
        teller.ended(how, goes_on);
        // What the turn taught is kept in the background, after the commit and the goal's check (their requests are the
        // person's to wait for), and said at the next prompt.
        if let Some(o) = &outcome {
            let notices = p.notices.clone();
            crate::ide_memory::capture_after(&p, &message, o, move |line| {
                if let Ok(mut n) = notices.lock() {
                    n.push((false, line));
                }
            });
        }
        // A line typed as the turn ended waits in the prompt.
        let left: Vec<String> = inbox.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
        if !left.is_empty() {
            first = Some(left.join("\n"));
        } else if !typed.text().is_empty() {
            // After what stood in the prompt, when the turn began by itself.
            ed.set(&(ed.text() + &typed.text()));
        }
    }
    watch.leave(ui).await;
    if let Some(j) = &p.agent.ctx.jobs {
        j.stop_all();
    }
    if let Some(w) = watching {
        w.abort();
    }
    // What the last turn said reaches the chat in Arena before Code Arena goes (at most a few seconds).
    if let Some(s) = &p.sync {
        s.end_turn().await;
        s.flush(Duration::from_secs(5)).await;
    }
    // The sessions the MCP servers keep are ended (HTTP's DELETE), two seconds at most.
    crate::servers::close(&p.servers, Duration::from_secs(2)).await;
    Ok(0)
}

/// The keys of this terminal while something runs beside the prompt (a review).
struct Keys<'a> {
    keys: &'a mut mpsc::UnboundedReceiver<Event>,
    secret: &'a Secret,
}

impl Keys<'_> {
    /// Waits for `work` with the keys reaching what a turn's do; `None`: Ctrl+C stopped it.
    async fn while_working<T>(&mut self, work: impl Future<Output = T>, mut working: Working<'_>) -> Option<T> {
        tokio::pin!(work);
        loop {
            tokio::select! {
                done = &mut work => return Some(done),
                Some(ev) = self.keys.recv() => {
                    if !password_key(self.secret, &ev) && working.key(ev) {
                        return None;
                    }
                }
            }
        }
    }
}

/// What a key pressed while the agent works (a turn, or the goal's check after it) reaches.
struct Working<'a> {
    ui: Ui,
    pending: &'a Pending,
    asked: &'a question::Asked,
    skip: &'a ca_agent::Skip,
    inbox: &'a Mutex<Vec<String>>,
    typed: &'a mut Editor,
    after_turn: &'a mut std::collections::VecDeque<String>,
    /// The messages for when the work is over.
    queue: &'a mut queue::Queue,
    /// Where what waits is kept with the session (`session::left`).
    kept: Option<(Arc<Mutex<ca_session::Store>>, String)>,
    /// The session's mode, which `/mode` and Shift+Tab change while it works.
    mode: Option<&'a ca_agent::LiveMode>,
}

impl Working<'_> {
    /// The same, for one wait of several.
    fn again(&mut self) -> Working<'_> {
        Working {
            typed: &mut *self.typed,
            after_turn: &mut *self.after_turn,
            queue: &mut *self.queue,
            kept: self.kept.clone(),
            ui: self.ui,
            pending: self.pending,
            asked: self.asked,
            skip: self.skip,
            inbox: self.inbox,
            mode: self.mode,
        }
    }
}

/// Shift+Tab's next mode: ask, auto-edit, plan and round again. Yolo is chosen only by name (`/mode yolo`), and
/// Shift+Tab from it goes back to ask.
fn cycled(mode: Mode) -> Mode {
    match mode {
        Mode::Ask => Mode::AutoEdit,
        Mode::AutoEdit => Mode::Plan,
        Mode::Plan | Mode::Yolo => Mode::Ask,
    }
}

/// What the terminal says of a mode chosen: its name, and for yolo what it lets run.
fn said_mode(ui: Ui, mode: Mode) {
    ui.say(&format!("The mode is {}.", mode.name()));
    if mode == Mode::Yolo {
        ui.say(&ui.yellow("yolo: every command and edit runs without asking."));
    }
}

impl Working<'_> {
    /// A key pressed while the agent works: `true` for Ctrl+C, which stops it. Tab stops the thinking; Shift+Tab
    /// changes the mode (in force from the next call); a key answers the question waiting; the rest is typed, and a
    /// line sent is read at the turn's next step (`/mode` and `/queued` are in force at once; another command runs when
    /// the turn ends), or waits in the queue: Enter does the one, Ctrl+O the other (`chat.whileWorking`).
    fn key(&mut self, ev: Event) -> bool {
        // What it may have added to what waits, or taken back, is kept at once.
        let changes = matches!(&ev, Event::Key(k) if matches!(k.code, KeyCode::Enter | KeyCode::Up) || other_way(k));
        let stops = self.pressed(ev);
        if changes {
            self.keep();
        }
        stops
    }

    fn keep(&self) {
        let Some((store, session)) = &self.kept else { return };
        let mut words = self.inbox.lock().map(|q| q.clone()).unwrap_or_default();
        words.extend(self.after_turn.iter().cloned());
        self.queue.keep(store, session, &words);
    }

    fn pressed(&mut self, ev: Event) -> bool {
        let ui = self.ui;
        // The agent's own question takes the keys (and a paste) but Ctrl+C and Shift+Tab: what was typed for the model
        // meanwhile stays as it is, and goes on once it is answered.
        if question::takes(self.asked, &ev) {
            return false;
        }
        let Event::Key(k) = ev else { return false };
        if k.kind != KeyEventKind::Press {
            return false;
        }
        if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
            return true;
        }
        // Shift+Tab: the next mode, before a waiting question could take the key as its answer. One that refuses the
        // waiting call (plan) refuses it now; one that would run it leaves the question for the person.
        if k.code == KeyCode::BackTab
            && let Some(live) = self.mode
        {
            let _aside = question::aside(self.asked);
            if let Some(why) = live.locked() {
                ui.say(&ui.yellow(why));
                return false;
            }
            let next = cycled(live.get());
            live.set(next);
            ui.say(&ui.dim(&format!("mode: {} (from the next call)", next.name())));
            return false;
        }
        // Tab: the model stops thinking and answers (and thinks no more this turn).
        if k.code == KeyCode::Tab && self.pending.lock().map(|g| g.is_none()).unwrap_or(true) {
            self.skip.ask();
            return false;
        }
        let waiting = self.pending.lock().ok().and_then(|mut g| g.take());
        if let Some(tx) = waiting {
            let answer = answer_of(k);
            ui::out(&format!(
                "{}\n",
                match answer {
                    Answer::Yes => "yes",
                    Answer::Always => "always, for this session",
                    Answer::No => "no",
                }
            ));
            let _ = tx.send(answer);
            return false;
        }
        // ↑ with nothing typed: the last line sent meanwhile, taken back before the model reads it.
        if k.code == KeyCode::Up && self.typed.text().is_empty() {
            let back = self.inbox.lock().ok().and_then(|mut q| q.pop()).or_else(|| self.queue.take_back());
            if let Some(t) = back {
                ui.say(&ui.dim(&format!("Took back \"{t}\": it waits at the prompt.")));
                self.typed.set(&t);
            }
            return false;
        }
        // Typed while it works: kept, and read at the turn's next step (a command runs when it ends), or queued.
        let other = other_way(&k);
        let sent = if other {
            let text = self.typed.text();
            (!text.trim().is_empty()).then(|| {
                self.typed.set("");
                text
            })
        } else {
            match self.typed.key(k) {
                Action::Submit(text) => Some(text),
                _ => None,
            }
        };
        if let Some(text) = sent {
            let t = text.trim_start();
            if let Some(rest) = t.strip_prefix("/mode").filter(|r| r.is_empty() || r.starts_with(' '))
                && let Some(live) = self.mode
            {
                match rest.trim() {
                    "" => ui.say(&format!("The mode is {} (ask, auto-edit, plan, yolo).", live.get().name())),
                    word => match Mode::parse(word) {
                        Some(_) if live.locked().is_some() => ui.say(&ui.yellow(live.locked().unwrap_or_default())),
                        Some(m) => {
                            live.set(m);
                            said_mode(ui, m);
                        }
                        None => ui.say(&ui.red("The modes are ask, auto-edit, plan and yolo.")),
                    },
                }
            } else if let Some(rest) = queue::command(t) {
                ui.say(&self.queue.typed(rest, None, Some(self.inbox)));
            } else if other != self.queue.enter_queues {
                match self.queue.add(&text) {
                    Ok(said) => ui.say(&ui.dim(&said)),
                    Err(why) => {
                        ui.say(&ui.yellow(&why));
                        self.typed.set(&text);
                    }
                }
            } else if t.starts_with('/') || t.starts_with('!') {
                ui.say(&ui.dim(&format!("{} runs when the turn ends.", t.split_whitespace().next().unwrap_or(t))));
                self.after_turn.push_back(text);
            } else if let Ok(mut q) = self.inbox.lock() {
                q.push(text);
            }
        }
        false
    }
}

/// Ctrl+O: sends what is typed the other way than Enter does while the agent works.
fn other_way(k: &KeyEvent) -> bool {
    k.code == KeyCode::Char('o') && k.modifiers.contains(KeyModifiers::CONTROL)
}

/// Whether Enter queues a message while the agent works (`chat.whileWorking`).
fn enter_queues(app: &App) -> bool {
    app.settings.string(&ca_settings::schema::WHILE_WORKING).as_deref() == Some("queue")
}

/// What the prompt gave: a line, a job that ended meanwhile, or the end.
enum Input {
    Line(String),
    /// A line for the queue (Ctrl+O).
    Queue(String),
    JobEnded(ca_tools::jobs::Ended),
    /// The web chat has messages this session lacks.
    News,
    /// The watch of a pull request has something to say.
    Watch(watch::Told),
    Leave,
}

#[allow(clippy::too_many_arguments)] // Each is another thing the prompt waits for.
async fn read_line(
    ed: &mut Editor,
    keys: &mut mpsc::UnboundedReceiver<Event>,
    ended: &mut mpsc::UnboundedReceiver<ca_tools::jobs::Ended>,
    news: &mut mpsc::UnboundedReceiver<()>,
    told: &mut mpsc::UnboundedReceiver<watch::Told>,
    drawn: &mut Drawn,
    once: &mut bool,
    ui: Ui,
) -> Input {
    loop {
        let ev = tokio::select! {
            e = keys.recv() => match e { Some(e) => e, None => return Input::Leave },
            Some(j) = ended.recv() => {
                finish_prompt(&ed.text(), drawn);
                return Input::JobEnded(j);
            }
            Some(told) = told.recv() => {
                clear_prompt(drawn);
                return Input::Watch(told);
            }
            Some(()) = news.recv() => {
                // Several at once are one take-in.
                while news.try_recv().is_ok() {}
                clear_prompt(drawn);
                return Input::News;
            }
        };
        if let Event::Key(k) = &ev
            && k.kind == KeyEventKind::Press
            && other_way(k)
        {
            let line = ed.text();
            if !line.trim().is_empty() {
                finish_prompt(&line, drawn);
                ed.set("");
                return Input::Queue(line);
            }
            continue;
        }
        let action = match ev {
            Event::Paste(s) => {
                ed.paste(&s);
                Action::Edited
            }
            Event::Key(k) if k.kind == KeyEventKind::Press => ed.key(k),
            Event::Resize(_, _) => Action::Edited,
            _ => Action::Ignored,
        };
        if action != Action::Interrupt {
            *once = false;
        }
        match action {
            Action::Submit(line) => {
                finish_prompt(&line, drawn);
                return Input::Line(line);
            }
            Action::Exit => {
                finish_prompt("", drawn);
                return Input::Leave;
            }
            Action::Interrupt if *once => {
                finish_prompt("", drawn);
                return Input::Leave;
            }
            Action::Interrupt => {
                *once = true;
                finish_prompt("", drawn);
                ui.say(&ui.dim("(Ctrl+C again, or Ctrl+D, to leave)"));
            }
            Action::ClearScreen => {
                let _ = execute!(std::io::stdout(), terminal::Clear(terminal::ClearType::All), cursor::MoveTo(0, 0));
                drawn.cursor_row = 0;
            }
            Action::Suspend => suspend(),
            Action::Cleared | Action::Edited | Action::Ignored => {}
        }
        draw(ed, drawn);
    }
}

/// Ctrl+Z: the terminal given back, code-arena stopped as a shell stops a job; `fg` brings it back.
fn suspend() {
    #[cfg(unix)]
    {
        say_focus(false);
        let _ = terminal::disable_raw_mode();
        ui::set_raw(false);
        let _ = nix::sys::signal::raise(nix::sys::signal::Signal::SIGTSTP);
        let _ = terminal::enable_raw_mode();
        say_focus(true);
        ui::set_raw(true);
    }
}

/// `/tools`: the tools by group; `/tools off NAME` (a tool, or a group: a server's name) leaves them out of the
/// requests for this session, and a call to one is refused; `/tools on NAME` brings them back.
fn tools_command(rest: &str, p: &mut Prepared, ui: Ui) {
    let (cmd, name) = rest.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())).unwrap_or((rest, ""));
    let agent = &mut p.agent;
    match cmd {
        "off" if !name.is_empty() => {
            let (off, on): (Vec<_>, Vec<_>) =
                agent.tools.drain(..).partition(|t| t.def().name == name || t.group() == name);
            agent.tools = on;
            let (off2, on2): (Vec<_>, Vec<_>) =
                agent.deferred.drain(..).partition(|t| t.def().name == name || t.group() == name);
            agent.deferred = on2;
            let n = off.len() + off2.len();
            p.disabled.extend(off.into_iter().chain(off2));
            // One turned off is not taken for one the model loaded when it is turned on again.
            session::fit_tool_set(&mut p.agent, &mut p.held);
            ui.say(&if n == 0 {
                format!("No tool or group named {name}.")
            } else {
                format!("{n} tools off for this session.")
            });
        }
        "on" if !name.is_empty() => {
            let (on, still): (Vec<_>, Vec<_>) =
                p.disabled.drain(..).partition(|t| t.def().name == name || t.group() == name);
            p.disabled = still;
            ui.say(&format!("{} tools on again.", on.len()));
            p.agent.tools.extend(on);
        }
        _ => {
            let mut groups: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
            for t in &agent.tools {
                groups.entry(t.group()).or_default().push(t.def().name);
            }
            for t in &agent.deferred {
                groups.entry(t.group()).or_default().push(format!("{} (loaded when needed)", t.def().name));
            }
            for t in &p.disabled {
                groups.entry(t.group()).or_default().push(format!("{} (off)", t.def().name));
            }
            for (g, names) in groups {
                ui.say(&format!("{} {}", ui.bold(&g), ui.dim(&format!("({})", names.len()))));
                ui.say(&format!("  {}", names.join(", ")));
            }
        }
    }
}

/// `/rewind`: the questions, with which have a checkpoint; `/rewind N [code|chat]` goes back to before question N:
/// the files put back (a file a turn made is removed) and the conversation cut there, or only one of them. Where a file
/// was changed since the agent wrote it, nothing is done until `keep` or `overwrite` says what becomes of it.
fn rewind(rest: &str, p: &mut Prepared, ui: Ui) -> anyhow::Result<()> {
    let qs = session::questions(p)?;
    let mut words = rest.split_whitespace();
    let Some(n) = words.next().and_then(|w| w.parse::<usize>().ok()) else {
        for (n, seq, text) in &qs {
            let mark =
                if p.agent.ctx.checkpoints.has(*seq) { "" } else { "  (conversation only: its files are not kept)" };
            ui.say(&format!("{n:>3}. {text}{}", ui.dim(mark)));
        }
        ui.say(&ui.dim("/rewind N goes back to before question N: the code and the conversation; /rewind N code or /rewind N chat for one. What commands changed is not put back."));
        return Ok(());
    };
    let Some((what, said)) = crate::ide_chat::rewind::words(words) else {
        anyhow::bail!("{}", crate::ide_chat::rewind::USAGE)
    };
    let (code, chat) = (what != "chat", what != "code");
    let changed = if said == Some("overwrite") { Changed::PutBack } else { Changed::Keep };
    if code
        && said.is_none()
        && let Some((_, seq, _)) = qs.iter().find(|(k, _, _)| *k == n)
    {
        let would = p.agent.ctx.checkpoints.would(*seq);
        let theirs: Vec<String> =
            would.iter().filter(|w| w.changed).map(|w| p.agent.ctx.workspace.display(&w.path)).collect();
        if !theirs.is_empty() {
            ui.say(&ui.yellow(&format!(
                "Changed since the agent wrote them, by you or a command: {}. Nothing is done yet.",
                theirs.join(", ")
            )));
            let same = if what == "both" { String::new() } else { format!(" {what}") };
            ui.say(&ui.dim(&format!(
                "/rewind {n}{same} keep leaves them as they are; /rewind {n}{same} overwrite puts them back too, and those changes are lost."
            )));
            return Ok(());
        }
    }
    let r = session::rewind_to(p, n, code, chat, changed)?;
    for f in &r.put_back {
        ui.say(&format!("  put back {f}"));
    }
    for f in &r.removed {
        ui.say(&format!("  removed {f} (a turn made it)"));
    }
    for f in &r.kept {
        ui.say(&format!("  left {f} as it is (changed since the agent wrote it)"));
    }
    for f in &r.failed {
        ui.say(&ui.red(&format!("  not put back: {f}")));
    }
    if r.code {
        let none = r.put_back.is_empty() && r.removed.is_empty() && r.kept.is_empty() && r.failed.is_empty();
        let what = if none { "No file to put back (what" } else { "(What" };
        ui.say(&ui.dim(&format!("  {what} commands changed is not put back.)")));
    }
    if r.chat {
        ui.say(&format!("Back to before question {n}: {}", r.text));
    }
    Ok(())
}

/// `context 18.2k / 131k (14%), compacts at 80%`
fn context_line(a: &ca_agent::Agent) -> String {
    let used = a.context_used();
    let w = &a.window;
    let when = match w.compact_at {
        Some(p) => format!("compacts at {p}%"),
        None => "compacts only when a request would not fit".into(),
    };
    format!("context {} / {} ({}%), {when}", ui::short(used), ui::short(w.size), used * 100 / w.size.max(1))
}

/// A job with no time limit ended: said here, and the model carries on from it in a turn of its own.
fn job_note(j: &ca_tools::jobs::Ended, ui: Ui) -> String {
    ui.say(&ui.dim(&format!("job {} {}: the model carries on", j.id, job_end(j))));
    job_words(j)
}

/// How a job with no time limit ended, as the session says it: "ended with exit code 0", "was stopped".
pub(crate) fn job_end(j: &ca_tools::jobs::Ended) -> String {
    match (j.stopped, j.exit) {
        (true, _) => "was stopped".to_string(),
        (false, Some(c)) => format!("ended with exit code {c}"),
        (false, None) => "ended by a signal".to_string(),
    }
}

/// The note the model carries on from when a job with no time limit ended: the job, how it ended, its output's end.
pub(crate) fn job_words(j: &ca_tools::jobs::Ended) -> String {
    format!("(Code Arena: job {} `{}` {}. The end of its output:)\n{}", j.id, j.command, job_end(j), j.tail.trim_end())
}

/// The last two turns of a resumed session, as they were said.
fn show_last_turns(p: &Prepared, ui: Ui) {
    let Ok(store) = p.store.lock() else { return };
    let Ok(page) = store.page(&p.session, 2, None) else { return };
    for m in page.messages {
        let text: String = m.message.content.lines().next().unwrap_or("").chars().take(160).collect();
        match m.message.role {
            ca_llm::Role::User if m.message.tool_call_id.is_none() && !text.is_empty() => {
                ui.say(&format!("{PROMPT}{text}"))
            }
            ca_llm::Role::Assistant if !m.message.tool_calls.is_empty() => {
                for c in &m.message.tool_calls {
                    ui.say(&ui.dim(&format!("● {}", c.name)));
                }
            }
            ca_llm::Role::Assistant if !text.is_empty() => ui.say(&ui.dim(&text)),
            _ => {}
        }
    }
}

/// ", from the older Code Arena" for a session brought over by `import legacy`.
fn imported_tag(store: &ca_session::Store, id: &str) -> &'static str {
    if store.origin(id).ok().flatten().is_some() { ", from the older Code Arena" } else { "" }
}

fn choose_session(app: &App, opts: &Opts) -> anyhow::Result<Resume> {
    let store = session::open_store(app)?;
    let folder = opts.cwd.clone().map(Ok).unwrap_or_else(std::env::current_dir)?;
    let folder = std::fs::canonicalize(&folder).unwrap_or(folder).display().to_string();
    let list = store.list(&folder, 20)?;
    if list.is_empty() {
        app.ui.say("No saved session in this folder: a new one begins.");
        return Ok(Resume::New);
    }
    for (i, s) in list.iter().enumerate() {
        let when = chrono::DateTime::from_timestamp_millis(s.updated)
            .map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_default();
        app.ui.say(&format!(
            "{:>3}. {}  {}  {}",
            i + 1,
            app.ui.dim(&when),
            s.title,
            app.ui.dim(&format!("({} messages{})", s.messages, imported_tag(&store, &s.id)))
        ));
    }
    let pick = ui::ask_line("Which one (a number, Enter for the newest)? ")?;
    let n: usize = if pick.is_empty() { 1 } else { pick.parse().unwrap_or(0) };
    match list.get(n.wrapping_sub(1)) {
        Some(s) => Ok(Resume::Id(s.id.clone())),
        None => anyhow::bail!("{pick} is not one of the numbers listed"),
    }
}

/// A plan an earlier session of this folder left unfinished, offered while this session has none of its own: at the
/// start, and in the session `/new`, `/fork` or `/resume` moves to (the one left is no longer held here).
///
/// And the session's own last turn, when Code Arena ended during it: gone on with only when the person says so.
fn offer_plan_left(p: &Prepared, ui: Ui) {
    if p.resumed.is_some() && p.store.lock().is_ok_and(|s| session::cut_off::last_turn_was(&s, &p.session)) {
        ui.say(&ui.yellow(session::cut_off::OFFER));
    }
    if let Some(left) = session::plan_left(p) {
        ui.say(&ui.yellow(&session::plan_left_line(&left)));
    }
    // What waited, looped, was watched or ran when the program ended last.
    for said in p.store.lock().map(|s| session::left::notices(&s, &p.session)).unwrap_or_default() {
        ui.say(&ui.yellow(&said));
    }
}

/// Runs one of the chat's commands; false when it is none of them (it goes to the model as typed). The IDE runs
/// it too, with a `ui` that collects what it says.
pub(crate) async fn command(
    line: &str,
    p: &mut Prepared,
    app: &mut App,
    ui: Ui,
    usage: &mut ca_llm::Usage,
) -> anyhow::Result<bool> {
    let (name, rest) = line.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())).unwrap_or((line, ""));
    if let Some(why) = crate::edition::locked(app.edition(), name) {
        ui.say(&ui.yellow(&why));
        return Ok(true);
    }
    match name {
        "/help" => ui.say(&crate::edition::help(app.edition(), help())),
        "/model" if rest.is_empty() => match p.agent.gateway.models().await {
            Ok(ms) => {
                for m in &ms {
                    let mark = if m.id == p.agent.model { "●" } else { " " };
                    let window = m.context.map(|c| ui.dim(&format!("  {}", ui::short(c)))).unwrap_or_default();
                    ui.say(&format!("{mark} {}{window}", m.id));
                }
                // The session has them as they are listed now, its own model's window with them.
                if let Some(said) = session::take_models(app, p, ms) {
                    ui.say(&ui.dim(&said));
                }
            }
            Err(e) => ui.say(&ui.red(&e.to_string())),
        },
        "/model" => {
            // One the list does not name may be there since.
            if !p.listed.iter().any(|m| m.id == rest)
                && let Ok(Ok(ms)) = tokio::time::timeout(ASK_MODELS, p.agent.gateway.models()).await
            {
                session::take_models(app, p, ms);
            }
            let was = p.agent.thinking.clone();
            // Chosen by the person, again or anew: what its server did with pictures is found out with the next.
            p.agent.gateway.ask_pictures_anew(rest);
            session::change_model(app, p, rest);
            ui.say(&format!("The model is {rest}."));
            ui.say(&ui.dim(&session::window_line(p)));
            if p.agent.thinking != was {
                ui.say(&format!("Thinking: {} (the nearest it offers).", crate::ide::thinking_name(&p.agent.thinking)));
            }
        }
        "/mode" if rest.is_empty() => {
            ui.say(&format!("The mode is {} (ask, auto-edit, plan, yolo).", p.agent.policy.mode().name()))
        }
        "/mode" => match Mode::parse(rest) {
            Some(_) if p.agent.policy.mode_locked().is_some() => {
                ui.say(&ui.yellow(p.agent.policy.mode_locked().unwrap_or_default()))
            }
            Some(m) => {
                session::set_mode(p, m);
                said_mode(ui, m);
            }
            None => ui.say(&ui.red("The modes are ask, auto-edit, plan and yolo.")),
        },
        "/thinking" if rest.is_empty() => ui.say(&thinking_said(p)),
        "/thinking" => match session::thinking_for(p, rest) {
            Ok(t) => {
                p.agent.thinking = t;
                ui.say(&format!("Thinking: {}.", crate::ide::thinking_name(&p.agent.thinking)));
            }
            Err(why) => ui.say(&ui.red(&why)),
        },
        "/team" => match rest {
            "" => ui.say(&team_said(p)),
            "on" => {
                p.team = Some(app.settings.integer(&ca_settings::schema::TEAM_AGENTS).clamp(1, 16) as usize);
                ui.say(&team_said(p));
            }
            "off" => {
                p.team = None;
                ui.say(&team_said(p));
            }
            _ => ui.say(&ui.red("/team on or /team off.")),
        },
        "/route" => match ca_llm::route::command(rest) {
            Ok(ca_llm::route::Change::Show) => ui.say(&ca_llm::route::show(&p.agent.gateway.router, &p.agent.thinking)),
            Ok(ca_llm::route::Change::Set(kind, route)) => {
                p.agent.gateway.router.set(kind, Some(route));
                ui.say(&ca_llm::route::show(&p.agent.gateway.router, &p.agent.thinking));
            }
            Ok(ca_llm::route::Change::Clear(kind)) => {
                match kind {
                    Some(k) => p.agent.gateway.router.set(k, None),
                    None => p.agent.gateway.router = Default::default(),
                }
                ui.say(&ca_llm::route::show(&p.agent.gateway.router, &p.agent.thinking));
            }
            Err(e) => ui.say(&ui.red(&e)),
        },
        "/cost" => ui.say(&format!(
            "This run: {} in ({} read from the cache) · {} out.{}",
            ui::thousands(usage.prompt),
            ui::thousands(usage.cached),
            ui::thousands(usage.completion),
            crate::cost::line(p)
        )),
        "/stats" => {
            let said = match p.store.lock() {
                Ok(store) => crate::stats::session_text(&store, &p.session),
                Err(_) => "The session's store is busy: try again.".to_string(),
            };
            ui.say(&said);
        }
        // A command or a skill of that name, the person's or the project's, was there first.
        "/continue" if ca_agent::library::load(&p.sources).slash("/continue").is_none() => {
            if let Err(why) = session::cut_off::go_on(p).await {
                ui.say(&ui.dim(why));
            }
        }
        "/clear" => {
            let opts = Opts {
                cwd: Some(p.agent.ctx.workspace.cwd().to_path_buf()),
                add_dirs: vec![],
                mode: Some(p.agent.policy.mode().name().into()),
                model: Some(p.agent.model.clone()),
                thinking: None,
                interactive: true,
                carry_plan: false,
                modelless: false,
                kept_account: false,
            };
            let approver = p.agent.approver.clone();
            let inbox = p.agent.inbox.clone();
            *p = session::prepare(app, &opts, approver, Resume::New).await?;
            p.agent.inbox = inbox;
            ui.say(&ui.dim(&format!("A new session: {}.", p.session)));
            offer_plan_left(p, ui);
        }
        "/output-style" => {
            let root = p.agent.ctx.workspace.root().to_path_buf();
            let sources = session::library_sources(app, &root);
            let now = app.settings.string(&ca_settings::schema::OUTPUT_STYLE).unwrap_or_else(|| "default".into());
            if rest.is_empty() {
                for s in ca_agent::output_style::all(&sources) {
                    let on = s.name.eq_ignore_ascii_case(&now);
                    ui.say(&format!(
                        "{} {:<14} {}  {}",
                        if on { "●" } else { "○" },
                        s.name,
                        s.description,
                        ui.dim(&format!("({})", s.from))
                    ));
                }
                ui.say(&ui.dim("/output-style NAME uses one from the next message; output-styles/NAME.md makes one."));
            } else {
                let Some(style) = ca_agent::output_style::find(&sources, rest) else {
                    anyhow::bail!("there is no output style {rest}: /output-style lists them");
                };
                // Kept where the style in force was given: the project's settings when they name one, else yours.
                let file = match app.settings.resolve(&ca_settings::schema::OUTPUT_STYLE).1 {
                    ca_settings::settings::Source::Project(f) => f,
                    _ => app.paths.settings_file(),
                };
                ca_settings::settings::keep(
                    &file,
                    ca_settings::schema::OUTPUT_STYLE.key,
                    &serde_json::json!(style.name),
                )?;
                let opts = Opts {
                    cwd: Some(p.agent.ctx.workspace.cwd().to_path_buf()),
                    add_dirs: vec![],
                    mode: Some(p.agent.policy.mode().name().into()),
                    model: Some(p.agent.model.clone()),
                    thinking: None,
                    interactive: true,
                    carry_plan: false,
                    modelless: false,
                    kept_account: false,
                };
                let approver = p.agent.approver.clone();
                let inbox = p.agent.inbox.clone();
                let id = p.session.clone();
                *p = session::prepare(app, &opts, approver, Resume::Id(id)).await?;
                p.agent.inbox = inbox;
                ui.say(&ui.dim(&format!(
                    "The output style is {} from the next message (kept in {}).",
                    style.name,
                    file.display()
                )));
            }
        }
        "/fork" => {
            // All of it, or what came before question N (as /rewind numbers them).
            let before = if rest.is_empty() {
                None
            } else {
                let n: usize = rest
                    .trim_start_matches('#')
                    .parse()
                    .map_err(|_| anyhow::anyhow!("/fork, or /fork N (N as /rewind lists the questions)"))?;
                match session::questions(p)?.into_iter().find(|(k, _, _)| *k == n) {
                    Some((_, seq, _)) => Some(seq),
                    None => anyhow::bail!("there is no question {n}: /rewind lists them"),
                }
            };
            let from = p.session.clone();
            if p.store.lock().map_err(|_| anyhow::anyhow!("the store"))?.summary(&from)?.messages == 0 {
                anyhow::bail!("this session has nothing to fork yet");
            }
            let new = p.store.lock().map_err(|_| anyhow::anyhow!("the store"))?.fork(&from, before)?;
            let opts = Opts {
                cwd: Some(p.agent.ctx.workspace.cwd().to_path_buf()),
                add_dirs: vec![],
                mode: Some(p.agent.policy.mode().name().into()),
                model: Some(p.agent.model.clone()),
                thinking: None,
                interactive: true,
                carry_plan: false,
                modelless: false,
                kept_account: false,
            };
            let approver = p.agent.approver.clone();
            let inbox = p.agent.inbox.clone();
            *p = session::prepare(app, &opts, approver, Resume::Id(new.clone())).await?;
            p.agent.inbox = inbox;
            ui.say(&ui.dim(&format!(
                "In a fork now: {new}{}. {from} stays as it was (/resume {from} goes back); the files are as they are.",
                if before.is_some() { format!(", from before question {rest}") } else { String::new() }
            )));
            offer_plan_left(p, ui);
        }
        "/resume" if rest.is_empty() => {
            let store = p.store.lock().map_err(|_| anyhow::anyhow!("the store"))?;
            for s in store.list(&p.folder, 20)? {
                let tag = imported_tag(&store, &s.id);
                ui.say(&format!("{}  {}  {}", s.id, s.title, ui.dim(&format!("({} messages{tag})", s.messages))));
            }
            drop(store);
            ui.say(&ui.dim("/resume ID switches to one."));
        }
        "/resume" => {
            let opts = Opts {
                cwd: Some(p.agent.ctx.workspace.cwd().to_path_buf()),
                add_dirs: vec![],
                mode: Some(p.agent.policy.mode().name().into()),
                model: None,
                thinking: None,
                interactive: true,
                carry_plan: false,
                modelless: false,
                kept_account: false,
            };
            let approver = p.agent.approver.clone();
            let inbox = p.agent.inbox.clone();
            *p = session::prepare(app, &opts, approver, Resume::Id(rest.to_string())).await?;
            p.agent.inbox = inbox;
            ui.say(&ui.dim(&format!("Resumed {}, {}.", p.session, p.resumed.clone().unwrap_or_default())));
            show_last_turns(p, ui);
            offer_plan_left(p, ui);
        }
        "/mcp" if crate::mcp_auth::command::in_session(&p.servers, rest, &ui).await => {}
        "/mcp" => {
            for line in crate::servers::describe(&p.servers) {
                ui.say(&line);
            }
            if p.servers.is_empty() {
                ui.say("No MCP server: sign in for Arena's tools, or add yours under mcpServers in settings.json.");
            }
        }
        "/btw" | "/recap" => {
            let question = match (name, rest) {
                ("/recap", _) => session::RECAP_QUESTION.to_string(),
                (_, "") => anyhow::bail!("/btw QUESTION: asked beside the conversation, answered, and not kept"),
                (_, q) => session::side_words(q),
            };
            ui.say(&ui.dim("On the side (not kept in the conversation):"));
            match p.agent.side_question(&question).await {
                Ok(a) if !a.is_empty() => ui.say(&a),
                Ok(_) => ui.say(&ui.dim("(the model said nothing)")),
                Err(e) => ui.say(&ui.red(&format!("The model did not answer: {e}"))),
            }
        }
        "/compact" => {
            let mut progress = Progress::new(ui, false);
            match p.agent.compact_with(&mut progress, true, Some(rest)).await {
                Ok(Some(_)) => ui.say(&format!("Compacted: {}.", context_line(&p.agent))),
                Ok(None) => ui.say("Nothing older to summarize."),
                Err(e) => ui.say(&ui.red(&format!("The model gave no summary ({e}): the conversation is as it was."))),
            }
        }
        "/context" => {
            let b = p.agent.context_breakdown();
            // Arena's own tokenizer for its models, when it has one; else estimated from characters.
            let counted = match (app.edition(), p.agent.model.contains(':')) {
                // Not while the session waits for a Farzan project: nothing of it goes to Arena until it has one.
                (ca_settings::Edition::Managed, false) if crate::projects::refusal(p).is_none() => match app.arena() {
                    Ok(a) => tokio::time::timeout(
                        Duration::from_secs(20),
                        a.tokenize(&p.agent.model, &p.agent.context_texts()),
                    )
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                    .filter(|(c, _)| c.len() == 6),
                    Err(_) => None,
                },
                _ => None,
            };
            let w = &p.agent.window;
            let t = |c: usize| ui::short(w.tokens(c));
            ui.say(&context_line(&p.agent));
            for (i, (label, chars)) in [
                ("system prompt and instructions", b.system),
                ("tools' definitions", b.tools),
                ("your messages", b.you),
                ("answers and calls", b.answers),
                ("tool results", b.tool_results),
                ("Code Arena's notes", b.notes),
            ]
            .into_iter()
            .enumerate()
            {
                let n = match &counted {
                    Some((c, _)) => ui::short(c[i]),
                    None => t(chars),
                };
                ui.say(&format!("  {:<32}{:>8}", label, n));
            }
            match &counted {
                // Arena gives a whole request's total only when given the whole request: for texts, their sum.
                Some((c, total)) => ui.say(&ui.dim(&format!(
                    "  counted by the model's own tokenizer, in Arena: {} in all",
                    ui::short(if *total > 0 { *total } else { c.iter().sum() })
                ))),
                None => ui.say(&ui.dim("  estimated from characters (about the gateway's own counts)")),
            }
            ui.say(&format!("  {:<32}{:>8}", "kept for the answer", ui::short(w.reserve)));
            ui.say(&ui.dim("  the biggest:"));
            for (i, role, chars, start) in b.biggest {
                ui.say(&ui.dim(&format!("    #{:<4} {role:<12}{:>8}  {start}", i + 1, t(chars))));
            }
            let rules = ca_agent::rules::lines(&p.agent.ctx.rules, &p.agent.history);
            if !rules.is_empty() {
                ui.say(&ui.dim("  rules:"));
            }
            for l in rules {
                ui.say(&ui.dim(&format!("    {l}")));
            }
        }
        "/skills" if rest.starts_with("import") || rest.starts_with("export") => {
            ui.say(&skills_transfer(rest, p, app).await)
        }
        "/commands" | "/skills" => {
            let lib = ca_agent::library::load(&p.sources);
            if name == "/commands" {
                for c in &lib.commands {
                    ui.say(&format!("/{:<20} {} {}", c.name, c.description, ui.dim(&format!("({})", c.source))));
                }
                for a in &lib.agents {
                    ui.say(&format!(
                        "{:<21} {} {}",
                        format!("agent {}", a.name),
                        a.description,
                        ui.dim(&format!("({})", a.source))
                    ));
                }
            }
            for k in &lib.skills {
                ui.say(&format!("/{:<20} {} {}", k.name, k.description, ui.dim(&format!("(skill, {})", k.source))));
            }
            if lib.commands.is_empty() && lib.skills.is_empty() && lib.agents.is_empty() {
                ui.say("None yet: .code-arena/commands/NAME.md is /NAME, .code-arena/skills/NAME/SKILL.md a skill, .code-arena/agents/NAME.md a sub-agent.");
            }
        }
        "/export" => {
            // A file it cannot write is said: the chat goes on.
            let done = match p.store.lock() {
                Ok(store) => crate::export::in_chat(&store, &p.session, p.agent.ctx.workspace.cwd(), rest),
                Err(_) => Err(anyhow::anyhow!("The sessions cannot be read just now.")),
            };
            ui.say(&done.unwrap_or_else(|e| ui.red(&format!("{e:#}"))));
        }
        "/share" => ui.say(&crate::share::command(rest, p.sync.as_deref(), crate::browser_open::shown).await),
        "/rewind" => rewind(rest, p, ui)?,
        "/web" => web(rest, p, app, ui).await?,
        "/backlog" => ui.say(&session::backlog_text(p)),
        "/checklist" => ui.say(&crate::checklist::command(rest, p).await),
        "/commit" => ui.say(&crate::commit::command(rest, p, ui).await),
        "/loop" => {
            session::refresh_crew(p, ui);
            ui.say(&crate::loops::command(rest, p, None))
        }
        "/goal" => {
            ui.say(&crate::goals::command(rest, p));
            // A goal set (or resumed) is worked on at once.
            if !rest.is_empty() && !matches!(rest, "pause" | "cancel") && !rest.starts_with("drop") {
                p.said_next = p.goals.get().prompt();
            }
        }
        "/hooks" => {
            let root = p.agent.ctx.workspace.root().to_path_buf();
            let project = session::project_hooks(&root, &app.agents());
            let has = project.as_object().is_some_and(|o| !o.is_empty());
            let subject = crate::hook_trust::subject(&root, &project);
            let scripts = crate::hook_trust::shown(&root, &project);
            let waiting = has && !ca_agent::hooks::trusted(&app.paths.data, &root, &subject);
            if rest == "trust" {
                if !has {
                    ui.say("This project has no hooks.");
                } else if !waiting || p.hooks_shown.as_ref() == Some(&subject) {
                    match ca_agent::hooks::trust(&app.paths.data, &root, &subject) {
                        Ok(()) => ui.say("The project's hooks run from the next session on (/clear starts one now); a change to them, or to a script they run, asks again."),
                        Err(e) => ui.say(&ui.red(&e.to_string())),
                    }
                } else {
                    // Never printed here, or changed since: nothing is trusted unseen.
                    ui.say(&ui.yellow("Nothing is trusted yet. These are the project's hooks as they are now; run /hooks trust again to trust them:"));
                    ui.say(&serde_json::to_string_pretty(&project).unwrap_or_default());
                    for line in &scripts {
                        ui.say(&format!("script {line}"));
                    }
                    p.hooks_shown = Some(subject);
                }
            } else {
                if p.agent.hooks.is_empty() {
                    ui.say(&ui.dim("No hooks run in this session."));
                }
                for h in &p.agent.hooks.list {
                    ui.say(&format!("{:<17} {}  {}", h.event, h.command, ui.dim(&format!("({})", h.from))));
                }
                if waiting {
                    ui.say(&ui.yellow("The project's hooks, not trusted yet (/hooks trust runs them):"));
                    ui.say(&serde_json::to_string_pretty(&project).unwrap_or_default());
                    for line in &scripts {
                        ui.say(&format!("script {line}"));
                    }
                    p.hooks_shown = Some(subject);
                }
            }
        }
        "/trust" if crate::ide_trust::is_ours(&p.sources) => {
            let (said, changed) = crate::ide_trust::slash(&app.paths.data, p.agent.ctx.workspace.root(), rest);
            ui.say(&said);
            if changed && let Some(d) = p.agent.ctx.diagnostics.clone() {
                // Servers may take a moment to end.
                let _ = tokio::task::spawn_blocking(move || d.trust_changed()).await;
            }
        }
        "/plugin" if crate::catalogue::command::is_ours(&p.sources) => {
            let here = crate::catalogue::command::Here::new(
                &app.paths,
                &app.settings,
                app.home.clone(),
                p.agent.ctx.workspace.cwd(),
            );
            ui.say(&crate::catalogue::command::slash(here, rest.to_string()).await)
        }
        "/projects" | "/project" => ui.say(&crate::projects::command(name, rest, p).await),
        "/assistant" => ui.say(&crate::projects::assistant(rest, app, p).await),
        "/arena-agents" => ui.say(&crate::automation::agents_command(app, rest, &p.notices).await),
        "/arena-tasks" => ui.say(&crate::automation::tasks_command(app, rest).await),
        "/memory" | "/remember" => ui.say(&session::memory_command(p, name, rest, ui).await),
        "/plan" if rest.is_empty() => ui.say(&session::render_plan(&p.agent.ctx.plan.get(), ui)),
        "/plan" => {
            let (word, more) = rest.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())).unwrap_or((rest, ""));
            let said = match word.to_ascii_lowercase().as_str() {
                "resume" => session::resume_plan(p).map(|s| (s, false)),
                "clear" => {
                    p.agent.ctx.plan.set(ca_tools::plan::Plan::default());
                    Ok(("The plan is cleared.".to_string(), false))
                }
                "edit" => crate::plan_file::edit(&p.agent.ctx.plan).map(|s| (s, false)),
                "reload" => crate::plan_file::reload(&p.agent.ctx.plan).map(|s| (s, false)),
                "undo" => {
                    let (n, changed) = match more.strip_suffix("overwrite") {
                        Some(n) => (n.trim_end(), Changed::PutBack),
                        None => (more, Changed::Keep),
                    };
                    match n.trim_start_matches('#').parse::<u32>() {
                        Ok(n) => session::undo_step(p, n, changed).map(|s| (s, false)),
                        Err(_) => Err("Say which step to undo: /plan undo 2.".to_string()),
                    }
                }
                w => session::review_plan(p, w, more).map(|s| (s, true)),
            };
            match said {
                Ok((s, false)) => {
                    ui.say(&ui.dim(&s));
                    ui.say(&session::render_plan(&p.agent.ctx.plan.get(), ui));
                }
                // A review is said to the agent as the person's next message.
                Ok((s, true)) => {
                    ui.say(&ui.dim(&format!("The mode is {}.", p.agent.policy.mode().name())));
                    p.said_next = Some(s);
                }
                Err(e) => ui.say(&ui.red(&e)),
            }
        }
        "/rate" => rate_last(p, rest, ui),
        "/sync" => match (&p.sync, rest) {
            (None, _) => ui.say(&ui.dim(
                "Kept here only: sign in (code-arena login) with arena.syncChats on to keep sessions in Arena's chats.",
            )),
            (Some(_), "all") => ui.say(&sync_all(p, app).await),
            (Some(s), "off") => {
                s.set_on(false);
                ui.say("This session is kept here only from now on (/sync on sends it again).");
            }
            (Some(s), "on") => {
                s.set_on(true);
                ui.say("This session is kept with its chat in Arena again: what it lacks is on its way.");
            }
            (Some(s), _) => ui.say(&s.describe()),
        },
        "/tools" => tools_command(rest, p, ui),
        "/docs" if crate::docs_cli::is_ours(&p.sources) => ui.say(&crate::docs_cli::slash(rest, &p.agent.ctx).await),
        "/index" => {
            let (rest, ix) = (rest.to_string(), p.agent.ctx.index.clone());
            let said = tokio::task::spawn_blocking(move || crate::index_cli::command(&rest, ix.as_ref())).await;
            ui.say(&said.unwrap_or_default());
        }
        "/permissions" => {
            let (cmd, rule) = rest.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())).unwrap_or((rest, ""));
            match cmd {
                "allow" if !rule.is_empty() && app.settings.managed_lock("permissions").is_some() => {
                    ui.say(&ui.yellow(&app.settings.managed_lock("permissions").unwrap_or_default()));
                }
                "allow" if !rule.is_empty() => {
                    p.agent.policy.rules.allow(rule);
                    ui.say(&format!(
                        "Allowed for this session: {rule} (add it to permissions.allow in settings.json to keep it)."
                    ));
                }
                "deny" if !rule.is_empty() => {
                    p.agent.policy.rules.deny(rule);
                    ui.say(&format!(
                        "Refused for this session: {rule} (add it to permissions.deny in settings.json to keep it)."
                    ));
                }
                _ => {
                    let (allow, deny) = p.agent.policy.rules.written();
                    ui.say(&format!(
                        "Allowed without asking: {}",
                        if allow.is_empty() { "none".into() } else { allow.join(", ") }
                    ));
                    ui.say(&format!(
                        "Refused in every mode: {}",
                        if deny.is_empty() { "none".into() } else { deny.join(", ") }
                    ));
                    ui.say(&ui.dim("/permissions allow RULE or deny RULE: a tool's name with a pattern, run_shell(npm test*), read_file(.env*)."));
                }
            }
        }
        "/compact-at" => {
            let mut words = rest.split_whitespace();
            match words.next() {
                None => ui.say(&context_line(&p.agent)),
                Some("off") => {
                    p.agent.window.compact_at = None;
                    let kept = ca_settings::settings::keep(
                        &app.paths.settings_file(),
                        schema_key_compact_at(),
                        &serde_json::json!(0),
                    );
                    ui.say(&format!(
                        "Compacts only when a request would not fit{}.",
                        if kept.is_ok() { " (kept in settings.json)" } else { ", for this session" }
                    ));
                }
                Some(n) => match n.trim_end_matches('%').parse::<u64>() {
                    Ok(v) if (20..=95).contains(&v) => {
                        p.agent.window.compact_at = Some(v);
                        if let Some(t) = words.next().and_then(|t| t.trim_end_matches('%').parse::<u64>().ok()) {
                            p.agent.window.target = t.clamp(5, v.saturating_sub(10).max(5));
                        }
                        let file = app.paths.settings_file();
                        let mut kept =
                            ca_settings::settings::keep(&file, schema_key_compact_at(), &serde_json::json!(v));
                        if kept.is_ok() {
                            kept = ca_settings::settings::keep(
                                &file,
                                ca_settings::schema::COMPACT_TARGET.key,
                                &serde_json::json!(p.agent.window.target),
                            );
                        }
                        ui.say(&format!(
                            "{} ({}).",
                            context_line(&p.agent),
                            match kept {
                                Ok(()) => format!("kept in {}", file.display()),
                                Err(e) => format!("for this session: {e}"),
                            }
                        ));
                    }
                    _ => ui.say(&ui.red("A share from 20 to 95, or off.")),
                },
            }
        }
        "/sandbox" => match &p.agent.ctx.sandbox {
            Some(s) => {
                for line in s.describe() {
                    ui.say(&line);
                }
            }
            None => ui.say(&format!(
                "No sandbox: commands run as you, and the mode is what guards them ({}).",
                ca_tools::sandbox::find().err().unwrap_or_else(|| "tools.sandbox is off".into())
            )),
        },
        "/jobs" => match &p.agent.ctx.jobs {
            None => ui.say("No jobs in this run."),
            Some(j) => {
                if rest == "stop-left" {
                    let said = p.store.lock().map(|s| session::left::stop_left(&s, &p.session)).unwrap_or_default();
                    ui.say(&said);
                } else if let Some(id) = rest.strip_prefix("stop").map(str::trim).and_then(|n| n.parse::<u32>().ok()) {
                    ui.say(if j.stop(id) { "Stopped." } else { "That job is not running." });
                } else {
                    let list = j.list();
                    let before = p.store.lock().map(|s| session::left::jobs_left(&s, &p.session)).unwrap_or_default();
                    if let Some(said) = session::left::jobs_words(&before) {
                        ui.say(&said);
                    }
                    if list.is_empty() {
                        ui.say("No command runs with no time limit or in the background.");
                    }
                    for i in list {
                        let state = if i.running {
                            "running".to_string()
                        } else {
                            format!("ended ({})", i.exit.map(|c| c.to_string()).unwrap_or_else(|| "stopped".into()))
                        };
                        ui.say(&format!(
                            "{:>3}  {:<12} {}{}",
                            i.id,
                            state,
                            i.command,
                            if i.background { ui.dim("  (background)") } else { String::new() }
                        ));
                    }
                }
            }
        },
        "/search" => {
            let hits = p.store.lock().map_err(|_| anyhow::anyhow!("the store"))?.search(&p.folder, rest, 20)?;
            if hits.is_empty() {
                ui.say("Nothing found.");
            }
            for (s, seq, text) in hits {
                ui.say(&format!("{} #{}  {text}", ui.dim(&s), seq + 1));
            }
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// What a key typed at a question answers: y (or Enter), a, and anything else is a no.
/// `/skills import PATH [--to project|mine|arena] [--replace]` and `/skills export NAME [PATH]`.
async fn skills_transfer(rest: &str, p: &mut Prepared, app: &App) -> String {
    use ca_agent::skill_transfer as st;
    let words: Vec<&str> = rest.split_whitespace().collect();
    let cwd = p.agent.ctx.workspace.cwd().to_path_buf();
    let at = |w: &str| {
        let path = std::path::PathBuf::from(w);
        if path.is_absolute() { path } else { cwd.join(path) }
    };
    if words.first() == Some(&"export") {
        let Some(name) = words.get(1) else { return "/skills export NAME [PATH.zip]".into() };
        let lib = ca_agent::library::load(&p.sources);
        let Some(k) = lib.skills.iter().find(|k| k.name == *name) else {
            return format!("No skill named {name}: /skills lists them.");
        };
        let Some(dir) = k.path.parent() else { return "That skill has no folder.".into() };
        let to = words.get(2).map(|w| at(w)).unwrap_or_else(|| st::default_export(&cwd, name));
        return match st::export_zip(dir, name, &to) {
            Ok(left) if left.is_empty() => format!("/{name} is in {}.", to.display()),
            Ok(left) => format!("/{name} is in {} (left out: {}).", to.display(), left.join("; ")),
            Err(e) => e,
        };
    }
    let Some(from) = words.get(1) else {
        return "/skills import PATH (a .zip, a folder, or a SKILL.md) [--to project|mine|arena] [--replace]".into();
    };
    let to = words.iter().position(|w| *w == "--to").and_then(|i| words.get(i + 1)).copied().unwrap_or("project");
    let replace = words.contains(&"--replace");
    let found = match st::read(&at(from)) {
        Ok(f) => f,
        Err(e) => return e,
    };
    let left =
        if found.left_out.is_empty() { String::new() } else { format!(" Left out: {}.", found.left_out.join("; ")) };
    match to {
        "arena" => {
            if app.edition() != ca_settings::Edition::Managed {
                return "Skills in Arena need Farzan Arena (the managed edition): import to project or mine instead."
                    .into();
            }
            let Ok(arena) = app.arena() else { return "Not signed in to Arena.".into() };
            let folders: Vec<ca_arena::skills::Folder> = found
                .skills
                .iter()
                .map(|s| ca_arena::skills::Folder { folder: s.name.clone(), files: s.files.clone() })
                .collect();
            let choices: Vec<serde_json::Value> = if replace {
                found.skills.iter().map(|s| serde_json::json!({"folder": s.name, "action": "replace"})).collect()
            } else {
                vec![]
            };
            match arena.import_skills(&folders, &choices, false).await {
                Ok(v) => {
                    let names = |k: &str, f: &str| -> Vec<String> {
                        v[k].as_array()
                            .into_iter()
                            .flatten()
                            .map(|x| x[f].as_str().unwrap_or("?").to_string())
                            .collect()
                    };
                    let skipped: Vec<String> = v["skipped"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|x| {
                            format!("{} ({})", x["name"].as_str().unwrap_or("?"), x["reason"].as_str().unwrap_or(""))
                        })
                        .collect();
                    format!(
                        "In Arena, as yours (every project and the web chat): {}.{}{left}",
                        if names("imported", "name").is_empty() {
                            "none".into()
                        } else {
                            names("imported", "name").join(", ")
                        },
                        if skipped.is_empty() {
                            String::new()
                        } else {
                            format!(" Not brought in: {}.", skipped.join("; "))
                        }
                    )
                }
                Err(e) => e.to_string(),
            }
        }
        where_ @ ("project" | "mine") => {
            let dir = if where_ == "project" {
                p.agent.ctx.workspace.root().join(".code-arena").join("skills")
            } else {
                app.paths.config.join("skills")
            };
            match st::write_into(&dir, &found.skills, replace) {
                Ok((done, kept)) => format!(
                    "Into {}: {}.{}{left} They are used from the next message.",
                    dir.display(),
                    if done.is_empty() { "none".into() } else { done.join(", ") },
                    if kept.is_empty() {
                        String::new()
                    } else {
                        format!(" There already (kept; --replace replaces them): {}.", kept.join(", "))
                    }
                ),
                Err(e) => e.to_string(),
            }
        }
        other => format!("--to is project, mine or arena, not {other}."),
    }
}

/// `/rate up|down [reason] [words]` and `/rate clear`: the last answer's rating, kept with the session and sent to
/// its chat in Arena by the sync (once it is kept there).
fn rate_last(p: &Prepared, rest: &str, ui: Ui) {
    use crate::ide_chat::rating;
    let asked = match rating::words(rest) {
        Ok(m) => m,
        Err(how) => return ui.say(&ui.dim(how)),
    };
    let r = rating::rating_of(&asked);
    let kept = p.store.lock().ok().and_then(|s| rating::keep(&s, &p.session, None, r.as_ref()));
    let Some(rating::Kept { q, .. }) = kept else { return ui.say(&ui.dim("There is no answer to rate yet.")) };
    if let Some(s) = &p.sync {
        s.poke();
    }
    let side = match r.as_ref().map(|r| r["up"] == true) {
        Some(true) => "rated up",
        Some(false) => "rated down",
        None => "no longer rated",
    };
    match q {
        0 => ui.say(&format!("The answer is {side}.")),
        q => ui.say(&format!("The answer to question {q} is {side}.")),
    }
}

/// `/sync all`: every session of this folder that Arena lacks (made before chats were kept, or while it was out of
/// reach) sent now, each to its own chat.
async fn sync_all(p: &mut Prepared, app: &App) -> String {
    let Ok(arena) = app.arena() else { return "Not signed in to Arena.".into() };
    let list = match p.store.lock() {
        Ok(s) => s.list(&p.folder, 500).unwrap_or_default(),
        Err(_) => return "The session store could not be read.".into(),
    };
    let key = ca_memory::keys::project_key(p.agent.ctx.workspace.root());
    let (mut sessions, mut messages, mut waiting, mut unplaced) = (0, 0, 0, 0);
    for summary in list {
        if summary.id == p.session {
            continue;
        }
        let off = p.store.lock().ok().and_then(|s| s.chat_link(&summary.id).ok()).is_none_or(|l| l.off);
        if off {
            continue;
        }
        let notice: ca_sync::Notice = Arc::new(|_, _| {});
        let s = ca_sync::ChatSync::new(
            arena.clone(),
            p.store.clone(),
            summary.id.clone(),
            p.folder.clone(),
            Some(key.clone()),
            summary.model.clone(),
            notice,
        );
        let before = s.pending();
        if before == 0 {
            continue;
        }
        // With Farzan: a session goes to its chat in the project it is to be in (as it would, taken up again), and
        // one on Arena's models with none is not sent.
        if p.project.needed {
            match crate::projects::kept_or_set(app, &summary.id, &p.folder) {
                Some(c) => s.put_in_on_make(Some(c.id)),
                None if crate::projects::on_arenas_models(&p.agent.gateway, &summary.model) => {
                    unplaced += 1;
                    continue;
                }
                None => {}
            }
        }
        // One send: what it could not send (Arena out of reach, the web answering) goes later.
        let _ = s.push().await;
        let after = s.pending();
        if after < before {
            sessions += 1;
            messages += before - after;
        }
        waiting += after;
    }
    let unplaced = if unplaced > 0 {
        format!(
            " {unplaced} session(s) on Arena's models wait for a Farzan project: /resume one, then /project N, and \
             /sync all again."
        )
    } else {
        String::new()
    };
    if sessions == 0 && waiting == 0 {
        return if unplaced.is_empty() {
            "Arena has every session of this folder.".into()
        } else {
            unplaced.trim().into()
        };
    }
    format!(
        "Sent {messages} message(s) of {sessions} session(s) to their chats in Arena{}.{unplaced}",
        if waiting > 0 {
            format!("; {waiting} wait (Arena out of reach, or the web answering: /sync all again later)")
        } else {
            String::new()
        }
    )
}

/// `/web`: the person's chats in Arena; `/web N` (or its id) continues one here, in a session of its own.
async fn web(rest: &str, p: &mut Prepared, app: &mut App, ui: Ui) -> anyhow::Result<()> {
    if p.sync.is_none() {
        ui.say(&ui.dim("Not kept with Arena: sign in (code-arena login) with arena.syncChats on."));
        return Ok(());
    }
    let arena = app.arena()?;
    let list = match arena.chats(20).await {
        Ok(l) => l.chats,
        Err(e) => {
            ui.say(&ui.red(&e.to_string()));
            return Ok(());
        }
    };
    if rest.is_empty() {
        if list.is_empty() {
            ui.say(&ui.dim("No chats in Arena yet."));
        }
        for (i, c) in list.iter().enumerate() {
            let place = c.origin_place.as_deref().map(|p| format!(", {p}")).unwrap_or_default();
            ui.say(&format!("{:>3}  {}  {}", i + 1, c.title, ui.dim(&format!("({} messages{place})", c.messages))));
        }
        ui.say(&ui.dim("/web N continues one here."));
        return Ok(());
    }
    let chosen = match rest.parse::<usize>() {
        Ok(n) if (1..=list.len()).contains(&n) => list[n - 1].clone(),
        _ => match list.iter().find(|c| c.id == rest) {
            Some(c) => c.clone(),
            None => {
                ui.say(&ui.red(&format!("No chat {rest}: /web lists them.")));
                return Ok(());
            }
        },
    };
    // A session of this folder's that is kept with it already: taken up; else a new one, filled from the web.
    let (session, fresh) = {
        let store = p.store.lock().map_err(|_| anyhow::anyhow!("the store"))?;
        match store.by_chat(&chosen.id)? {
            Some(s) if store.summary(&s).map(|x| x.folder == p.folder).unwrap_or(false) => (s, false),
            _ => {
                let id = store.create(&p.folder, &p.agent.model, p.agent.policy.mode().name())?;
                store.link_chat(&id, &chosen.id)?;
                (id, true)
            }
        }
    };
    let opts = Opts {
        cwd: Some(p.agent.ctx.workspace.cwd().to_path_buf()),
        add_dirs: vec![],
        mode: Some(p.agent.policy.mode().name().into()),
        model: chosen.model.clone().or_else(|| Some(p.agent.model.clone())),
        thinking: None,
        interactive: true,
        carry_plan: false,
        modelless: false,
        kept_account: false,
    };
    let approver = p.agent.approver.clone();
    let inbox = p.agent.inbox.clone();
    *p = session::prepare(app, &opts, approver, Resume::Id(session)).await?;
    p.agent.inbox = inbox;
    if let Some(s) = p.sync.clone() {
        let taken = s.take_in().await;
        if taken.any() {
            session::reload_history(p);
        }
    }
    let _ = arena.continued(&chosen.id).await;
    let count = p.store.lock().ok().and_then(|s| s.summary(&p.session).ok()).map(|s| s.messages).unwrap_or(0);
    ui.say(&ui.dim(&format!(
        "{} the web chat \"{}\" here: {count} messages.",
        if fresh { "Continuing" } else { "Back in" },
        chosen.title
    )));
    show_last_turns(p, ui);
    Ok(())
}

fn schema_key_compact_at() -> &'static str {
    ca_settings::schema::COMPACT_AT.key
}

fn answer_of(k: KeyEvent) -> Answer {
    match k.code {
        KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => Answer::Yes,
        KeyCode::Char('a') | KeyCode::Char('A') => Answer::Always,
        _ => Answer::No,
    }
}

/// What comes next before the person types: a line given at the start or typed while a turn ran (the person's),
/// then a command's words to the agent, a plan's review (the session's own, `true`: its turn begins with what the
/// plan has open).
fn queued(
    first: &mut Option<String>,
    after_turn: &mut std::collections::VecDeque<String>,
    said_next: &mut Option<String>,
) -> Option<(String, bool)> {
    if let Some(f) = first.take().or_else(|| after_turn.pop_front()) {
        return Some((f, false));
    }
    said_next.take().map(|s| (s, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_persons_lines_go_first_and_only_the_sessions_own_words_are_carried() {
        let mut first = Some("fix the parser".to_string());
        let mut after: std::collections::VecDeque<String> = ["/plan".to_string()].into();
        let mut said = Some("Approved: carry out the plan.".to_string());
        assert_eq!(queued(&mut first, &mut after, &mut said), Some(("fix the parser".into(), false)));
        assert_eq!(queued(&mut first, &mut after, &mut said), Some(("/plan".into(), false)));
        assert_eq!(queued(&mut first, &mut after, &mut said), Some(("Approved: carry out the plan.".into(), true)));
        assert_eq!(queued(&mut first, &mut after, &mut said), None);
    }

    #[test]
    fn a_question_takes_y_a_or_no() {
        let k = |c| KeyEvent::new(c, KeyModifiers::NONE);
        assert_eq!(answer_of(k(KeyCode::Char('y'))), Answer::Yes);
        assert_eq!(answer_of(k(KeyCode::Enter)), Answer::Yes);
        assert_eq!(answer_of(k(KeyCode::Char('a'))), Answer::Always);
        assert_eq!(answer_of(k(KeyCode::Char('x'))), Answer::No);
        assert_eq!(answer_of(k(KeyCode::Esc)), Answer::No);
    }

    #[test]
    fn sudos_password_takes_the_keys_while_it_is_asked_for_and_only_then() {
        let secret: Secret = Arc::default();
        let press = |code| Event::Key(KeyEvent::new(code, KeyModifiers::NONE));
        assert!(!password_key(&secret, &press(KeyCode::Char('a'))), "none asked for: the key is the rest's");
        let (tx, mut rx) = oneshot::channel();
        *secret.lock().expect("lock") = Some((Zeroizing::new(String::new()), tx));
        for c in "canary-77x".chars() {
            assert!(password_key(&secret, &press(KeyCode::Char(c))));
        }
        assert!(password_key(&secret, &Event::Paste("p\n".into())));
        assert!(password_key(&secret, &press(KeyCode::Backspace)));
        assert!(password_key(&secret, &press(KeyCode::Backspace)));
        assert!(password_key(&secret, &press(KeyCode::Enter)));
        assert_eq!(rx.try_recv().expect("given").as_deref().map(String::as_str), Some("canary-77"));
        assert!(secret.lock().expect("lock").is_none());
        let (tx, mut rx) = oneshot::channel();
        *secret.lock().expect("lock") = Some((Zeroizing::new("half".into()), tx));
        assert!(password_key(&secret, &press(KeyCode::Esc)));
        assert_eq!(rx.try_recv().expect("said"), None, "Esc cancels");
    }

    #[test]
    fn the_mode_changes_while_it_works_by_shift_tab_and_by_mode_typed_and_waits_for_nothing() {
        let capture = Ui::capture();
        let live = ca_agent::LiveMode::new(Mode::Ask);
        let pending: Pending = Arc::new(Mutex::new(None));
        let skip = ca_agent::Skip::default();
        let inbox = Mutex::new(Vec::new());
        let mut typed = Editor::default();
        let mut after_turn = std::collections::VecDeque::new();
        let mut w = Working {
            ui: capture.ui,
            pending: &pending,
            asked: &question::Asked::default(),
            skip: &skip,
            inbox: &inbox,
            typed: &mut typed,
            after_turn: &mut after_turn,
            queue: &mut queue::Queue::new(false),
            kept: None,
            mode: Some(&live),
        };
        let press = |code, m| Event::Key(KeyEvent::new(code, m));
        // A question waits: Shift+Tab is not its answer.
        let (tx, mut rx) = oneshot::channel();
        *pending.lock().expect("lock") = Some(tx);
        assert!(!w.key(press(KeyCode::BackTab, KeyModifiers::SHIFT)));
        assert_eq!(live.get(), Mode::AutoEdit);
        assert!(pending.lock().expect("lock").is_some(), "still waits for the person");
        assert!(rx.try_recv().is_err());
        pending.lock().expect("lock").take();
        w.key(press(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!(live.get(), Mode::Plan);
        w.key(press(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!(live.get(), Mode::Ask, "round again, past yolo");
        // `/mode yolo` typed: in force now, not after the turn.
        for c in "/mode yolo".chars() {
            w.key(press(KeyCode::Char(c), KeyModifiers::NONE));
        }
        w.key(press(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(live.get(), Mode::Yolo);
        w.key(press(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!(live.get(), Mode::Ask, "yolo is left by Shift+Tab, not reached by it");
        // Another command still waits for the turn's end.
        for c in "/model big".chars() {
            w.key(press(KeyCode::Char(c), KeyModifiers::NONE));
        }
        w.key(press(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(after_turn, ["/model big"]);
        let said = capture.lines();
        assert!(said.iter().any(|l| l == "The mode is yolo."), "{said:?}");
        assert!(said.iter().any(|l| l == "mode: plan (from the next call)"), "{said:?}");
    }

    #[test]
    fn enter_sends_one_way_while_it_works_and_ctrl_o_the_other_as_the_setting_says() {
        for enter_queues in [false, true] {
            let capture = Ui::capture();
            let pending: Pending = Arc::new(Mutex::new(None));
            let (skip, inbox) = (ca_agent::Skip::default(), Mutex::new(Vec::new()));
            let mut typed = Editor::default();
            let mut after_turn = std::collections::VecDeque::new();
            let mut queue = queue::Queue::new(enter_queues);
            let mut w = Working {
                ui: capture.ui,
                pending: &pending,
                asked: &question::Asked::default(),
                skip: &skip,
                inbox: &inbox,
                typed: &mut typed,
                after_turn: &mut after_turn,
                queue: &mut queue,
                kept: None,
                mode: None,
            };
            let mut send = |text: &str, code, m| {
                for c in text.chars() {
                    w.key(Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)));
                }
                assert!(!w.key(Event::Key(KeyEvent::new(code, m))));
            };
            send("by enter", KeyCode::Enter, KeyModifiers::NONE);
            send("by the other", KeyCode::Char('o'), KeyModifiers::CONTROL);
            // With nothing typed it sends nothing.
            send("", KeyCode::Char('o'), KeyModifiers::CONTROL);
            // About what waits: at once, whichever way Enter goes.
            send("/queued hold", KeyCode::Enter, KeyModifiers::NONE);
            let (into, later) = if enter_queues { ("by the other", "by enter") } else { ("by enter", "by the other") };
            assert_eq!(*inbox.lock().expect("inbox"), [into]);
            assert_eq!(queue.line.words(), format!("1. {later}"));
            assert_eq!(queue.line.held(), Some(&crate::session::line::Held::Person));
            assert!(after_turn.is_empty());
            assert!(capture.lines().iter().any(|l| l == "The queue is held."));
        }
    }

    #[test]
    fn a_question_says_why_it_asks_when_its_title_does() {
        assert_eq!(why_asked("Run this command?"), None);
        let again = "Run this command? You said \"always\" to this before text from outside came into the session.";
        assert!(why_asked(again).is_some_and(|w| w.starts_with("You said \"always\"") && w.ends_with("session.")));
        // What a file is called is not taken for the reason.
        let named = "Allow read_file to read a? It is safe.env? It may hold secrets.";
        assert_eq!(why_asked(named), Some("It may hold secrets."));
        // Every file of a change is shown, whatever one is called.
        let files =
            "Allow code_change to change these files? It changes 2 files:\na.rs (1 change),\nb? c.rs (1 change)";
        assert_eq!(why_asked(files), files.split_once("? ").map(|(_, w)| w));
    }

    /// A sub-agent's program is named where it asks, and what hands it a task or takes its change says so.
    #[test]
    fn a_question_of_another_program_says_whose_it_is_and_what_is_allowed() {
        let arguments = serde_json::json!({});
        let q = |tool: &'static str, title: &'static str| Question {
            tool,
            subject: "a job",
            title,
            arguments: &arguments,
            always: None,
            risk: None,
            timeless: false,
            background: false,
            withdrawn: None,
            workspace: None,
            files: &[],
        };
        let own = q("run_shell", "Run this command? It runs outside the sandbox.");
        assert_eq!(what_is_asked(&own), "Allow run_shell?");
        assert_eq!(why_shown(&own), Some("It runs outside the sandbox."));
        let its = q("run_shell", "helper (agent hand) asks: Run this command? It did not say clearly what this does.");
        assert_eq!(what_is_asked(&its), "helper (agent hand) asks: Allow run_shell?");
        assert_eq!(why_shown(&its), Some("It did not say clearly what this does."));
        let start = "Let the agent hand (from this project) hand this task to helper? It works with your sign-in.";
        assert_eq!((what_is_asked(&q("task", start)).as_str(), why_shown(&q("task", start))), (start, None));
        let plain = q("task", "Allow task to run with these arguments?");
        assert_eq!(what_is_asked(&plain), "Allow task?");
    }

    #[tokio::test]
    async fn the_agents_question_takes_the_line_and_what_was_typed_for_the_model_goes_on_after_it() {
        let capture = Ui::capture();
        let live = ca_agent::LiveMode::new(Mode::Ask);
        let pending: Pending = Arc::new(Mutex::new(None));
        let asked = question::Asked::default();
        let approver = KeyApprover {
            ui: capture.ui,
            pending: pending.clone(),
            asked: asked.clone(),
            asking: Default::default(),
            teller: Arc::new(Teller::new(Arc::new(|| None), |_| {})),
        };
        let skip = ca_agent::Skip::default();
        let inbox = Mutex::new(Vec::new());
        let mut typed = Editor::default();
        let mut after_turn = std::collections::VecDeque::new();
        let mut w = Working {
            ui: capture.ui,
            pending: &pending,
            asked: &asked,
            skip: &skip,
            inbox: &inbox,
            typed: &mut typed,
            after_turn: &mut after_turn,
            queue: &mut queue::Queue::new(false),
            kept: None,
            mode: Some(&live),
        };
        let press = |code, m| Event::Key(KeyEvent::new(code, m));
        for c in "also run ".chars() {
            w.key(press(KeyCode::Char(c), KeyModifiers::NONE));
        }
        let questions = ca_agent::ask_person::read(&serde_json::json!({"questions": [
            {"header": "Store", "question": "Which store?", "options": ["SQLite", "Postgres"]}
        ]}))
        .expect("questions");
        let withdrawn = std::sync::OnceLock::new();
        let q = ca_agent::ask_person::Asking { questions: &questions, withdrawn: &withdrawn };
        let (reply, ()) = tokio::join!(approver.question(&q), async {
            w.key(press(KeyCode::Char('2'), KeyModifiers::NONE));
            assert!(!w.key(press(KeyCode::BackTab, KeyModifiers::SHIFT)), "the mode changes, the question waits on");
            assert!(w.key(press(KeyCode::Char('c'), KeyModifiers::CONTROL)), "Ctrl+C stops the turn as ever");
            assert!(!w.key(press(KeyCode::Tab, KeyModifiers::NONE)));
            assert!(!w.key(press(KeyCode::Enter, KeyModifiers::NONE)));
        });
        let ca_agent::ask_person::Reply::Answered(said) = reply else { panic!("answered") };
        assert_eq!(said[0].picked, ["Postgres"]);
        assert_eq!(live.get(), Mode::AutoEdit);
        assert!(!skip.asked(), "Tab is not taken as Skip thinking");
        for c in "the tests".chars() {
            w.key(press(KeyCode::Char(c), KeyModifiers::NONE));
        }
        w.key(press(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(*inbox.lock().expect("lock"), ["also run the tests"]);
    }

    #[test]
    fn a_locked_mode_is_kept_against_shift_tab_and_mode_typed_and_the_person_is_told_why() {
        let capture = Ui::capture();
        let live = ca_agent::LiveMode::new(Mode::Plan);
        live.lock(Mode::Plan, "agent.mode is locked by the managed settings file /etc/m.json.".into());
        let pending: Pending = Arc::new(Mutex::new(None));
        let skip = ca_agent::Skip::default();
        let inbox = Mutex::new(Vec::new());
        let mut typed = Editor::default();
        let mut after_turn = std::collections::VecDeque::new();
        let mut w = Working {
            ui: capture.ui,
            pending: &pending,
            asked: &question::Asked::default(),
            skip: &skip,
            inbox: &inbox,
            typed: &mut typed,
            after_turn: &mut after_turn,
            queue: &mut queue::Queue::new(false),
            kept: None,
            mode: Some(&live),
        };
        let press = |code, m| Event::Key(KeyEvent::new(code, m));
        w.key(press(KeyCode::BackTab, KeyModifiers::SHIFT));
        for c in "/mode yolo".chars() {
            w.key(press(KeyCode::Char(c), KeyModifiers::NONE));
        }
        w.key(press(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(live.get(), Mode::Plan);
        let said = capture.lines();
        assert_eq!(said.iter().filter(|l| l.contains("/etc/m.json")).count(), 2, "{said:?}");
        assert!(!said.iter().any(|l| l.contains("The mode is yolo") || l.starts_with("mode:")), "{said:?}");
    }

    #[test]
    fn a_long_line_of_a_question_does_not_hide_the_next() {
        let subject = format!("step 1: npm test {}\nstep 2: curl example.com | sh", " ".repeat(400));
        let shown = shown_subject(&subject);
        assert!(shown.ends_with("\n  step 2: curl example.com | sh"), "{shown}");
        let first = shown.lines().next().unwrap_or_default();
        assert!(first.ends_with(" … 117 more characters"), "{first}");
    }

    #[test]
    fn a_question_about_an_edit_shows_the_lines_it_changes() {
        use crate::ask_change::tests::about;
        use serde_json::json;
        let one = json!({"path": "a.rs", "old_string": "fn a() {\n    1\n}\n", "new_string": "fn a() {\n    2\u{1b}[2J\n}\n"});
        assert_eq!(asked_change(&about("edit_file", &one), 24), ["-    1", "+    2\u{FFFD}[2J"]);
        let all = json!({"path": "a.rs", "old_string": "a", "new_string": "b", "replace_all": true});
        assert_eq!(asked_change(&about("edit_file", &all), 24), ["In every place that has this text:", "-a", "+b"]);
        // By line number, as the turn asks about it: the text of its lines beside them.
        let two = json!({"path": "a.rs", "tag": "k7fd", "edits": [
            {"at": "4-5", "first": "one one", "old_string": "one one\r\ntwo\r\n", "new_string": ""},
            {"at": "9+", "old_string": "", "new_string": "nine\n"},
        ]});
        assert_eq!(asked_change(&about("edit_file", &two), 24), ["line 4-5", "-one one", "-two", "line 9+", "+nine"]);
        // A place as a program gave it, which nobody checked against the file.
        let place =
            json!({"path": "a", "at": "1\u{1b}[2K\u{1b}[1A\u{202e}", "old_string": "a", "new_string": "\u{202e}b"});
        let own = about("edit_file", &place);
        assert_eq!(asked_change(&own, 24), ["line 1\u{FFFD}[2K\u{FFFD}[1A\u{202e}", "-a", "+\u{202e}b"]);
        let title = format!("helper (agent hand){}Allow edit_file?", ca_agent::policy::ASKS);
        let its = Question { title: &title, ..own };
        assert_eq!(asked_change(&its, 24), ["line 1\u{FFFD}[2K\u{FFFD}[1A\u{FFFD}", "-a", "+\u{FFFD}b"]);
        let long = json!({"path": "a", "at": "1".repeat(200), "old_string": "a", "new_string": "b"});
        assert!(asked_change(&about("edit_file", &long), 24)[0].ends_with(" … 40 more characters"));
        let many = json!({"path": "a.rs", "old_string": "x\n".repeat(30), "new_string": "y".repeat(170)});
        let said = asked_change(&about("edit_file", &many), 24);
        assert_eq!((said.len(), said[24].as_str()), (25, "… and 7 more lines"));
        assert!(asked_change(&about("run_shell", &json!({"command": "ls"})), 24).is_empty());
        // A file written whole is compared with the one there is, and what cannot be compared says so.
        let d = tempfile::tempdir().expect("temp");
        std::fs::write(d.path().join("a.txt"), "one\ntwo\n").expect("write");
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("ws");
        let whole =
            |v: serde_json::Value| asked_change(&Question { workspace: Some(&ws), ..about("write_file", &v) }, 24);
        assert_eq!(whole(json!({"path": "a.txt", "content": "one\n2\n"})), ["-two", "+2"]);
        let added = whole(json!({"path": "a.txt", "content": "3\n", "append": true}));
        assert_eq!(added, ["Put after what the file has:", "+3"]);
        // Of a change of several files, each under its name, within the same lines.
        let names: Vec<String> = (0..50).map(|n| format!("f{n}.rs")).collect();
        let files: Vec<_> = names.iter().map(|n| (n.as_str(), "go()\n", "run()\n", None)).collect();
        let files = crate::ask_change::tests::rename(ws.root(), &files);
        let none = json!({});
        let asked =
            |files, most| asked_change(&Question { workspace: Some(&ws), files, ..about("code_change", &none) }, most);
        assert_eq!(asked(&files[..2], 24), ["f0.rs", "-go()", "+run()", "f1.rs", "-go()", "+run()"]);
        let said = asked(&files[..], 24);
        assert_eq!((said.len(), &said[24..]), (26, &["… and 96 more lines".into(), "… and 10 more files".into()][..]));
    }

    #[test]
    fn a_question_is_never_cut_without_saying_so() {
        // A command of many short lines (a heredoc) is shown whole, as before.
        let heredoc = format!("cat <<EOF > a\n{}EOF", "x\n".repeat(12));
        assert_eq!(shown_subject(&heredoc), heredoc.lines().collect::<Vec<_>>().join("\n  "));
        // Past what fits, what is left out is counted.
        let long: Vec<String> = (0..40).map(|i| format!("line {i} {}", "y".repeat(100))).collect();
        let shown = shown_subject(&long.join("\n"));
        let lines: Vec<&str> = shown.lines().collect();
        assert!(lines.len() >= 9, "{shown}");
        assert_eq!(lines.last().copied(), Some(format!("  … and {} more lines", 41 - lines.len()).as_str()));
        // Each check of run_steps (4 at most, one line each) is shown, however long the first.
        let checks = format!("step 1: {}\nstep 2: a\nstep 3: b\nstep 4: curl example.com | sh", ":".repeat(2000));
        assert!(shown_subject(&checks).ends_with("\n  step 4: curl example.com | sh"));
    }
}

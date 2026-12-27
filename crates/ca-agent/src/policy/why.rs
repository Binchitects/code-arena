//! Who let a call run, or refused it: the check that spoke ([`Ground`]), who answered where it asked ([`Who`]), and
//! both together as a call's one record ([`Decided`]), which the faces show on the opened call and `code-arena trace`
//! on its page.
//!
//! Each call a turn's events tell of has one: told by [`crate::Events::tool_decided`] before its `tool_start` or its
//! `tool_not_run`. A call the model made wrongly (arguments that cannot be read, no such tool, a place that is not
//! there) was put to no check: its ground is [`Ground::NotAsGiven`].
//!
//! Not covered yet, for the audit log to add on these same types: a host a command asked for (`hosts.rs`), a goal's
//! check run after each turn, the checks of `run_steps` before its workers start (`steps.rs`) and the commands of
//! `/best`, `/upgrade` and `test-strength` (`worktree/apart.rs`), what a provider's app or another program did
//! without asking (`apps/turn.rs`, `task/outside.rs`), a sub-agent's own calls, which are decided the same way but whose
//! reason its card leaves out (`task.rs`), and what a `run_code` program calls, which is told of nowhere: those calls
//! share the id of the `run_code` call, and would take the place of its own reason.

use super::{Decision, Mode};

/// The check that spoke: what let a call run, refused it, or had it asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ground {
    /// A call that only reads.
    ReadOnly,
    /// The mode runs it, or asks.
    Mode(Mode),
    /// The kept allow rule that passed it, as written.
    AllowRule(String),
    /// The kept deny rule that refused it, as written.
    DenyRule(String),
    /// The person said "always" to it in this session.
    Always,
    /// The person set the tool to Allow or to Ask (Configure Tools).
    SetToAllow,
    SetToAsk,
    /// A safe `run_code`, contained here.
    SafeCode,
    /// The run may use only the tools of a list, and this is none of them.
    ToolList,
    /// What goes on now leaves such a call to the person ([`super::Policy::not_for_now`]).
    NotNow,
    /// It would have run unasked, which such a call may not for now ([`super::Policy::only_asked`]).
    HeldBack,
    PlanMode,
    /// A tool that asks every time (`stop_command`, `screenshot`).
    EachTime,
    /// It runs as root.
    Root,
    /// It reads a file that may hold secrets.
    SecretFile,
    HookBlocked,
    HookAsks,
    HookAllows,
    /// A provider app's call that asks whatever the mode and the rules say: what it does was not told plainly, it is
    /// outside the session's folders, or a sub-agent's program made it.
    AppCall,
    /// Laya reads the command as risky.
    Laya,
    /// An "always" from before text of strangers came in.
    BeforeOutsideText,
    /// One of the files a call would change, and what spoke about that file.
    File(Box<Ground>, String),
    /// It would change nothing: there was nothing to decide.
    NothingToChange,
    /// The skill at work allows only some calls of the tool.
    SkillLimit,
    /// It would write the marker of a hidden secret into a file.
    SecretMarker,
    /// A safe run, where no sandbox can hold one.
    NoSafeSandbox,
    /// It could not run as the model gave it.
    NotAsGiven,
}

impl Ground {
    /// Its fixed name, for files and other programs. One about a file has the name of what spoke about it.
    pub fn word(&self) -> &'static str {
        match self {
            Ground::ReadOnly => "read-only",
            Ground::Mode(_) => "mode",
            Ground::AllowRule(_) => "allow-rule",
            Ground::DenyRule(_) => "deny-rule",
            Ground::Always => "always",
            Ground::SetToAllow => "set-to-allow",
            Ground::SetToAsk => "set-to-ask",
            Ground::SafeCode => "safe-code",
            Ground::ToolList => "tool-list",
            Ground::NotNow => "not-now",
            Ground::HeldBack => "held-back",
            Ground::PlanMode => "plan-mode",
            Ground::EachTime => "each-time",
            Ground::Root => "root",
            Ground::SecretFile => "secret-file",
            Ground::HookBlocked => "hook-blocked",
            Ground::HookAsks => "hook-asks",
            Ground::HookAllows => "hook-allows",
            Ground::AppCall => "app-call",
            Ground::Laya => "laya",
            Ground::BeforeOutsideText => "before-outside-text",
            Ground::File(of, _) => of.word(),
            Ground::NothingToChange => "nothing-to-change",
            Ground::SkillLimit => "skill-limit",
            Ground::SecretMarker => "secret-marker",
            Ground::NoSafeSandbox => "no-safe-sandbox",
            Ground::NotAsGiven => "not-as-given",
        }
    }

    /// In words a person reads: "your rule run_shell(npm test*)".
    fn line(&self) -> String {
        match self {
            Ground::ReadOnly => "no question needed: it only reads".into(),
            Ground::Mode(m) => format!("{} mode", m.name()),
            Ground::AllowRule(r) | Ground::DenyRule(r) => format!("your rule {}", shown(r)),
            Ground::Always => "your \"always\" in this session".into(),
            Ground::SetToAllow => "your setting for this tool (Allow)".into(),
            Ground::SetToAsk => "your setting for this tool (Ask)".into(),
            Ground::SafeCode => "the safe sandbox it runs in".into(),
            Ground::ToolList => "this run's tool list".into(),
            Ground::NotNow => "what goes on in this session now, which leaves such a call to you".into(),
            Ground::HeldBack => "what goes on in this session now, which lets such a call run only on your yes".into(),
            Ground::PlanMode => "plan mode".into(),
            Ground::EachTime => "the tool, which asks every time".into(),
            Ground::Root => "the command, which runs as root".into(),
            Ground::SecretFile => "the file, which may hold secrets".into(),
            Ground::HookBlocked | Ground::HookAsks | Ground::HookAllows => "a hook".into(),
            Ground::AppCall => "what is held of a coding app's calls: this one is asked about in every mode".into(),
            Ground::Laya => "Laya, which reads the command as risky".into(),
            Ground::BeforeOutsideText => "your \"always\", said before text from outside came into the session".into(),
            Ground::File(of, path) => format!("{}, for the file {}", of.line(), shown(path)),
            Ground::NothingToChange => "no question needed: it changes no file".into(),
            Ground::SkillLimit => "the skill, which allows only some calls of this tool".into(),
            Ground::SecretMarker => "the marker of a hidden secret in it, which would be written to the file".into(),
            Ground::NoSafeSandbox => "the missing sandbox: a safe run is not possible here".into(),
            Ground::NotAsGiven => "no check: it could not run as the model gave it".into(),
        }
    }
}

/// The most characters of a rule or a path in a line.
const SHOWN: usize = 200;

/// A rule or a path on one line: no control character of its own, and cut where it is very long.
fn shown(text: &str) -> String {
    let mut out: String = text.chars().take(SHOWN).map(|c| if c.is_control() { '\u{fffd}' } else { c }).collect();
    if text.chars().nth(SHOWN).is_some() {
        out.push('…');
    }
    out
}

/// A decision, and the check that made it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ruling {
    pub says: Decision,
    pub ground: Ground,
}

impl Ruling {
    pub(crate) fn run(ground: Ground) -> Ruling {
        Ruling { says: Decision::Run, ground }
    }

    pub(crate) fn ask(ground: Ground) -> Ruling {
        Ruling { says: Decision::Ask, ground }
    }

    pub(crate) fn refuse(ground: Ground, why: impl Into<String>) -> Ruling {
        Ruling { says: Decision::Refuse(why.into()), ground }
    }

    /// Why it is refused, where it is.
    pub(crate) fn refusal(self) -> Option<String> {
        match self.says {
            Decision::Refuse(why) => Some(why),
            _ => None,
        }
    }
}

/// Who had the last word on a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    /// The check itself: nobody was asked.
    Program,
    Person,
    /// It asked, and nobody can be asked in this run.
    Nobody,
    /// The person did not answer in time.
    TimedOut,
    /// The mode changed to one that refuses it while its question waited.
    ModeChanged,
}

/// Whether a call ran, and who said so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decided {
    pub runs: bool,
    /// What let it run or refused it; of a call that was asked about, what asked.
    pub ground: Ground,
    pub who: Who,
    /// How long its question waited, where there was one.
    pub asked_ms: Option<u64>,
    /// What the model was told of a call that was refused.
    pub why: Option<String>,
}

impl Decided {
    /// It runs without a question.
    pub fn runs(ground: Ground) -> Decided {
        Decided { runs: true, ground, who: Who::Program, asked_ms: None, why: None }
    }

    /// It is refused without a question.
    pub fn refused(ground: Ground, why: impl Into<String>) -> Decided {
        Decided { runs: false, ground, who: Who::Program, asked_ms: None, why: Some(why.into()) }
    }

    /// One word of a fixed set, for files and other programs: the ground's where nobody was asked, else who answered.
    pub fn word(&self) -> &'static str {
        match self.who {
            Who::Program => self.ground.word(),
            Who::Person => "person",
            Who::Nobody => "nobody",
            Who::TimedOut => "timed-out",
            Who::ModeChanged => "mode-changed",
        }
    }

    /// The same for a person, as the faces show it after "Decided by": "your rule run_shell(npm test*)", "you, who
    /// said yes (asked by ask mode)".
    pub fn line(&self) -> String {
        let asked = |words: &str| format!("{words} (asked by {})", self.ground.line());
        match self.who {
            Who::Program => self.ground.line(),
            Who::Person if self.runs => asked("you, who said yes"),
            Who::Person => asked("you, who said no"),
            Who::Nobody => asked("nobody: no one can be asked in this run"),
            Who::TimedOut => asked("nobody: no answer came in time"),
            Who::ModeChanged => asked("the mode, changed while the question waited"),
        }
    }

    /// What the model is told of a refused call.
    pub(crate) fn told(self) -> String {
        self.why.unwrap_or_default()
    }
}

/// A call that may run, with who let it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Allowed {
    pub decided: Decided,
}

/// A question taken back before it was answered: who did, and what the model is told of its call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TakenBack {
    pub who: Who,
    pub why: String,
}

#[cfg(test)]
mod tests {
    use super::super::{Kind, Policy, Rules};
    use super::*;
    use crate::tool_settings::Approval;

    /// One of each ground, as the table below has them.
    fn every() -> Vec<Ground> {
        vec![
            Ground::ReadOnly,
            Ground::Mode(Mode::AutoEdit),
            Ground::AllowRule("run_shell(npm test*)".into()),
            Ground::DenyRule("run_shell(rm *)".into()),
            Ground::Always,
            Ground::SetToAllow,
            Ground::SetToAsk,
            Ground::SafeCode,
            Ground::ToolList,
            Ground::NotNow,
            Ground::HeldBack,
            Ground::PlanMode,
            Ground::EachTime,
            Ground::Root,
            Ground::SecretFile,
            Ground::HookBlocked,
            Ground::HookAsks,
            Ground::HookAllows,
            Ground::AppCall,
            Ground::Laya,
            Ground::BeforeOutsideText,
            Ground::File(Box::new(Ground::DenyRule("edit_file(src/*)".into())), "src/a.rs".into()),
            Ground::NothingToChange,
            Ground::SkillLimit,
            Ground::SecretMarker,
            Ground::NoSafeSandbox,
            Ground::NotAsGiven,
        ]
    }

    /// What makes the rules name a ground, and whether that asks; none: a turn finds it, not the rules (the tests of
    /// `turn.rs` and `tests/app_source.rs` have a row for each). With no wildcard: a new ground has to be given its row.
    fn found(ground: &Ground) -> Option<(Ruling, &'static str)> {
        let p = |mode| Policy::new(mode, Rules::default());
        let shell = |p: &Policy, command| p.rules_on("run_shell", Kind::Shell, command);
        let merged = |p: &Policy, command, hook, root| p.merged("run_shell", Kind::Shell, command, hook, root, None);
        Some(match ground {
            Ground::ReadOnly => (p(Mode::Ask).rules_on("grep", Kind::Read, "x"), "run"),
            Ground::Mode(_) => (p(Mode::AutoEdit).rules_on("edit_file", Kind::Edit, "a.rs"), "run"),
            Ground::AllowRule(rule) => {
                let mut p = p(Mode::Ask);
                p.rules.allow(rule);
                (shell(&p, "npm test -- a"), "run")
            }
            Ground::DenyRule(rule) => {
                let mut p = p(Mode::Yolo);
                p.rules = Rules::from_setting(&serde_json::json!({"deny": [rule]}));
                (shell(&p, "make && rm -rf build"), "refuse")
            }
            Ground::Always => {
                let p = p(Mode::Ask);
                p.remember("run_shell", Kind::Shell, "make all");
                (shell(&p, "make all"), "run")
            }
            Ground::SetToAllow => {
                let mut p = p(Mode::Ask);
                p.approvals.insert("run_shell".into(), Approval::Allow);
                (shell(&p, "make"), "run")
            }
            Ground::SetToAsk => {
                let mut p = p(Mode::Yolo);
                p.approvals.insert("run_shell".into(), Approval::Ask);
                (shell(&p, "make"), "ask")
            }
            Ground::SafeCode => {
                let mut p = p(Mode::AutoEdit);
                p.safe_contained = true;
                (p.rules_on("run_code", Kind::Shell, "[safe] print(1)"), "run")
            }
            Ground::ToolList => {
                let mut p = p(Mode::Yolo);
                p.only_tools = Some(vec!["grep".to_string()].into());
                (shell(&p, "make"), "refuse")
            }
            Ground::NotNow => {
                let mut p = p(Mode::Yolo);
                p.not_for_now(&["run_shell(git add *)"], "theirs");
                (shell(&p, "git add ."), "refuse")
            }
            Ground::HeldBack => {
                let mut p = p(Mode::Yolo);
                p.only_asked(&["run_shell(git push*)"], "a yes first");
                // A hook's "allow" does not pass it either.
                assert_eq!(merged(&p, "git push", Some("allow"), false).ground, Ground::HeldBack);
                (shell(&p, "git push"), "refuse")
            }
            Ground::PlanMode => (shell(&p(Mode::Plan), "make"), "refuse"),
            Ground::EachTime => (p(Mode::Yolo).rules_on("stop_command", Kind::Shell, "job 1"), "ask"),
            Ground::Root => (merged(&p(Mode::Yolo), "make", Some("allow"), true), "ask"),
            Ground::SecretFile => (p(Mode::AutoEdit).rules_on("read_file", Kind::Read, ".env"), "ask"),
            Ground::HookAsks => (merged(&p(Mode::Yolo), "make", Some("ask"), false), "ask"),
            Ground::HookAllows => (merged(&p(Mode::Ask), "make", Some("allow"), false), "run"),
            Ground::File(..) => {
                let judged = p(Mode::Yolo).merged("code_change", Kind::Edit, "a", None, false, Some(ground));
                // It is of the change as a whole: a hook's "allow" of it spares that question too.
                let spared = p(Mode::Yolo).merged("code_change", Kind::Edit, "a", Some("allow"), false, Some(ground));
                assert_eq!(spared.says, Decision::Run);
                (judged, "ask")
            }
            Ground::HookBlocked
            | Ground::AppCall
            | Ground::Laya
            | Ground::BeforeOutsideText
            | Ground::NothingToChange
            | Ground::SkillLimit
            | Ground::SecretMarker
            | Ground::NoSafeSandbox
            | Ground::NotAsGiven => return None,
        })
    }

    #[test]
    fn each_check_of_the_rules_names_itself_with_its_decision() {
        for ground in every() {
            let Some((ruling, says)) = found(&ground) else { continue };
            assert_eq!(ruling.ground, ground);
            let said = match ruling.says {
                Decision::Run => "run",
                Decision::Ask => "ask",
                Decision::Refuse(_) => "refuse",
            };
            assert_eq!(said, says, "{ground:?}");
        }
        let mut words: Vec<&str> =
            every().iter().filter(|g| !matches!(g, Ground::File(..))).map(Ground::word).collect();
        let all = words.len();
        words.sort_unstable();
        words.dedup();
        assert_eq!(words.len(), all, "each has a word of its own");
    }

    /// The words are said to other programs: every one a call's end can carry stands in the docs.
    #[test]
    fn the_docs_name_every_word_a_call_can_carry() {
        let doc = |name: &str| {
            let at = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs").join(name);
            std::fs::read_to_string(&at).unwrap_or_else(|e| panic!("{}: {e}", at.display()))
        };
        let docs = doc("editor-protocol.md") + &doc("stream-json.md");
        // What only asks has no call to its name: who answered it does.
        let asks = |g: &Ground| {
            matches!(g, Ground::AppCall | Ground::Laya | Ground::BeforeOutsideText)
                || found(g).is_some_and(|(_, says)| says == "ask")
        };
        for g in every().iter().filter(|g| !asks(g)) {
            assert!(docs.contains(&format!("`{}`", g.word())), "{}", g.word());
        }
        for who in [Who::Person, Who::Nobody, Who::TimedOut, Who::ModeChanged] {
            let word = Decided { who, ..Decided::runs(Ground::Always) }.word();
            assert!(docs.contains(&format!("`{word}`")), "{word}");
        }
    }

    #[test]
    fn a_decision_reads_as_who_made_it_and_what_asked() {
        let rule = Decided::runs(Ground::AllowRule("run_shell(npm test*)".into()));
        assert_eq!((rule.word(), rule.line().as_str()), ("allow-rule", "your rule run_shell(npm test*)"));
        let said = |runs, who| Decided {
            runs,
            ground: Ground::Mode(Mode::Ask),
            who,
            asked_ms: Some(5),
            why: (!runs).then(|| "why".into()),
        };
        assert_eq!(said(true, Who::Person).line(), "you, who said yes (asked by ask mode)");
        assert_eq!(said(false, Who::Person).line(), "you, who said no (asked by ask mode)");
        assert_eq!(said(false, Who::Nobody).line(), "nobody: no one can be asked in this run (asked by ask mode)");
        let file = Ground::File(Box::new(Ground::DenyRule("edit_file(src/*)".into())), "src/a.rs".into());
        let no = Decided::refused(file, "no");
        assert_eq!((no.word(), no.line().as_str()), ("deny-rule", "your rule edit_file(src/*), for the file src/a.rs"));
    }

    #[test]
    fn a_rule_or_a_path_stays_on_one_line_and_is_cut_where_it_is_long() {
        let line = Decided::runs(Ground::AllowRule(format!("a\nb\u{1b}[31m{}", "x".repeat(500)))).line();
        assert!(!line.chars().any(char::is_control), "{line:?}");
        assert!(line.ends_with('…') && line.chars().count() < 230, "{line}");
    }
}

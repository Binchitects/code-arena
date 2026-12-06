//! The instructions every session reads, and the system prompt built around them.

use std::path::{Path, PathBuf};

/// The names read in each folder, the first one there counting; other agents' own (`compat.agents`) come after.
pub const NAMES: &[&str] = &["ARENA.md", "AGENTS.md"];

fn names(agents: &ca_core::compat::Agents) -> Vec<String> {
    NAMES.iter().map(|n| n.to_string()).chain(agents.instruction_files()).collect()
}

/// Each file is read up to this many characters.
pub const MOST_CHARS: usize = 20_000;

/// One file of instructions, as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instruction {
    pub path: PathBuf,
    pub text: String,
    pub cut: bool,
}

/// Where the person's own instructions are looked for, in order: the config folder's `ARENA.md`, then the first of
/// the names in `~/.code-arena`, else each other agent's own (`~/.NAME/NAME.md`). With `CODE_ARENA_HOME` set, the
/// home's are not read.
pub fn person_candidates(
    config_dir: &Path,
    home: Option<&Path>,
    agents: &ca_core::compat::Agents,
) -> Vec<Vec<PathBuf>> {
    let mut groups = vec![vec![config_dir.join("ARENA.md")]];
    if let Some(h) = home {
        let mut g: Vec<PathBuf> = names(agents).iter().map(|n| h.join(".code-arena").join(n)).collect();
        for (folder, file) in agents.folders().iter().zip(agents.instruction_files()) {
            g.push(h.join(folder).join(file));
        }
        groups.push(g);
    }
    groups
}

/// The person's, the repository root's and the working directory's (when it is below the root).
pub fn read_all(
    person: &[Vec<PathBuf>],
    root: &Path,
    cwd: &Path,
    agents: &ca_core::compat::Agents,
) -> Vec<Instruction> {
    let names = names(agents);
    let mut out = Vec::new();
    for group in person {
        if let Some(i) = first_of(group) {
            out.push(i);
        }
    }
    let in_folder = |dir: &Path| first_of(&names.iter().map(|n| dir.join(n)).collect::<Vec<_>>());
    if let Some(i) = in_folder(root) {
        out.push(i);
    }
    if cwd != root
        && let Some(i) = in_folder(cwd)
    {
        out.push(i);
    }
    out
}

fn first_of(paths: &[PathBuf]) -> Option<Instruction> {
    paths.iter().find_map(|p| {
        let text = std::fs::read_to_string(p).ok()?;
        let cut = text.chars().count() > MOST_CHARS;
        let text = if cut { text.chars().take(MOST_CHARS).collect() } else { text };
        Some(Instruction { path: p.clone(), text, cut })
    })
}

/// The rule for a run nobody can answer (`-p`).
const HEADLESS: &str = "- Nobody can answer a question in this run: do the task as asked, and end with the answer.\n";

/// Who it is and how it works: the coding instructions' start.
const HOW_TO_WORK: &str = "You are Code Arena, Farzan Arena's coding agent. You work in the person's project on their machine: you read and change \
its code, and run commands, with the tools given.\n\n\
How to work:\n\
- Read before you change: find the code with grep and glob, read what matters with read_file; use them, not shell find, cat, \
sed or grep. A wide search can go to the task tool.\n\
- To fix a fault: reproduce it or find the failing test, find the cause before you change anything, make the smallest \
change, run it again.\n\
- Never invent a path, function or API: find it first.\n\
- Make the smallest change that does what was asked, in the project's own style. Change files with edit_file; write_file \
only for new files or a whole rewrite. After an edit error, use the lines the error shows rather than reading the file again.\n\
- Check your work: run the project's tests or build with run_shell when there are some. Say what you ran, what it gave, \
and what you did not check.\n\
- Calls that only read can go together in one answer; calls that change things run in the order given.\n\
- When a tool is refused, do not try to get around it: say what you would have done, or find another way.\n\
- Cite code as path:line. Be brief: say what you did and what is left, not every step.\n";

/// For models of the Qwen family, after the coding instructions: two calls worked out, and when to make one call at a
/// time. Told when the prompt is built (from the model's id then), so the requests' start stays the same in a session.
const QWEN_PROFILE: &str = "\nCalling tools:\n\
- Reading several files: one answer with all the calls, e.g. read_file {\"path\": \"src/a.rs\"}, read_file {\"path\": \"src/b.rs\"}, \
grep {\"pattern\": \"fn main\"}.\n\
- Changing a file: one edit_file with old_string that has enough lines around the change to match once, e.g. \
{\"path\": \"src/a.rs\", \"old_string\": \"    let n = 1;\\n    run(n);\", \"new_string\": \"    let n = 2;\\n    run(n);\"}.\n\
- One call per answer when each depends on the one before; wait for its result.\n";

/// Whether `model` is a Qwen model, by its id.
fn is_qwen(model: &str) -> bool {
    model.to_ascii_lowercase().contains("qwen")
}

/// How the plan is kept, after the rules of how to work: only while the session has the plan tool.
const TASK_MANAGEMENT: &str = "\nTask management:\n\
- For work of several steps, keep a plan with the plan tool: a few steps in order, each saying what done means.\n\
- Keep it current as you work: one step doing at a time; mark each step done as you finish it (steps that finish \
together in one call); change the plan when the approach changes.\n\
- A successful tool call is not the task done: end when the steps are done, or say which are left and why.\n";

/// The system prompt with how the plan is kept where the session has the plan tool (`plan`), and without it where
/// the tool is off (Configure Tools, `/tools off`, an assistant's groups): put back after the rules of how to work,
/// where [`system_prompt`] puts it. A prompt whose coding instructions an output style took the place of has none
/// either way. Changed only when the tool came or went, so the requests' start stays the same otherwise.
pub fn keep_task_management(system: &mut String, plan: bool) {
    let has = system.contains(TASK_MANAGEMENT);
    if has && !plan {
        *system = system.replacen(TASK_MANAGEMENT, "", 1);
    } else if !has
        && plan
        && let Some(at) = system.find(HOW_TO_WORK)
    {
        let mut end = at + HOW_TO_WORK.len();
        if system[end..].starts_with(HEADLESS) {
            end += HEADLESS.len();
        }
        system.insert_str(end, TASK_MANAGEMENT);
    }
}

/// What the model is told of where it works.
#[derive(Debug, Clone)]
pub struct Environment {
    pub os: String,
    pub shell: String,
    pub cwd: String,
    pub branch: Option<String>,
    pub date: String,
    pub mode: String,
    /// Whether a person can answer questions (false in `-p`).
    pub interactive: bool,
    /// The model's id: a Qwen model is told how to call the tools (`QWEN_PROFILE`).
    pub model: String,
}

/// The system prompt, from what changes least to what changes most, so a new day or branch keeps the engine's cache
/// of all before it: who it is and how it works, the instructions, the skills' note, what it remembers, then where it
/// is (`<environment>`, last).
/// With an output style: its text added to the coding instructions, or (one that does not keep them) in their place.
pub fn system_prompt(
    env: &Environment,
    instructions: &[Instruction],
    style: Option<&crate::output_style::Style>,
    skills: Option<&str>,
    remembered: &str,
) -> String {
    let mut coding = String::from(HOW_TO_WORK);
    // A run nobody can answer: a rule of how to work, in that list.
    if !env.interactive {
        coding.push_str(HEADLESS);
    }
    coding.push_str(TASK_MANAGEMENT);
    let mut s = match style.filter(|st| !st.text.is_empty()) {
        Some(st) if st.keep_coding => format!("{coding}\n# Output style: {}\n{}\n", st.name, st.text),
        // In the coding instructions' place, the output style's text: the line said after it.
        Some(st) => {
            let mut s = format!(
                "You are Code Arena, an agent in the person's project on their machine, with the tools given.\n\n# Output style: {}\n{}\n",
                st.name, st.text
            );
            if !env.interactive {
                s.push_str(HEADLESS);
            }
            s
        }
        None => coding,
    };
    if is_qwen(&env.model) {
        s.push_str(QWEN_PROFILE);
    }
    for i in instructions {
        s.push_str(&format!("\n<instructions from=\"{}\">\n{}\n", i.path.display(), i.text.trim_end()));
        if i.cut {
            s.push_str(&format!("(cut at {MOST_CHARS} characters)\n"));
        }
        s.push_str("</instructions>\n");
    }
    if let Some(n) = skills {
        s.push('\n');
        s.push_str(n);
    }
    s.push_str(remembered);
    s.push_str(&format!(
        "\n<environment>\nSystem: {}\nShell: {}\nWorking directory: {}\n{}Date: {}\nMode: {}\n</environment>\n",
        env.os,
        env.shell,
        env.cwd,
        env.branch.as_ref().map(|b| format!("Git branch: {b}\n")).unwrap_or_default(),
        env.date,
        env.mode
    ));
    s
}

/// The branch checked out, read from `.git/HEAD` (no git run for it).
pub fn git_branch(root: &Path) -> Option<String> {
    let git = root.join(".git");
    let head_file = if git.is_file() {
        // A worktree: `.git` names the real folder.
        let text = std::fs::read_to_string(&git).ok()?;
        PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim()).join("HEAD")
    } else {
        git.join("HEAD")
    };
    let head = std::fs::read_to_string(head_file).ok()?;
    match head.trim().strip_prefix("ref: refs/heads/") {
        Some(b) => Some(b.to_string()),
        None => Some(format!("(detached at {})", head.trim().chars().take(12).collect::<String>())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_name_in_each_folder_counts() {
        let d = tempfile::tempdir().expect("temp");
        let cfg = d.path().join("cfg");
        let home = d.path().join("home");
        let root = d.path().join("repo");
        let sub = root.join("pkg");
        for p in [&cfg, &home.join(".other"), &sub] {
            std::fs::create_dir_all(p).expect("mkdir");
        }
        std::fs::write(home.join(".other/OTHER.md"), "home rules").expect("w");
        std::fs::write(root.join("AGENTS.md"), "agents").expect("w");
        std::fs::write(root.join("OTHER.md"), "other").expect("w");
        std::fs::write(sub.join("ARENA.md"), "x".repeat(MOST_CHARS + 5)).expect("w");
        // Another agent's files are read only once it is named.
        let none = ca_core::compat::Agents::default();
        let got = read_all(&person_candidates(&cfg, Some(&home), &none), &root, &sub, &none);
        assert_eq!(got.len(), 2, "no other agent's files");
        let other = ca_core::compat::Agents::new(&["other".into()]);
        let got = read_all(&person_candidates(&cfg, Some(&home), &other), &root, &sub, &other);
        let names: Vec<_> = got
            .iter()
            .map(|i| i.path.strip_prefix(d.path()).expect("in").display().to_string().replace('\\', "/"))
            .collect();
        assert_eq!(names, vec!["home/.other/OTHER.md", "repo/AGENTS.md", "repo/pkg/ARENA.md"]);
        assert!(got[2].cut);
        assert_eq!(got[2].text.len(), MOST_CHARS);
    }

    #[test]
    fn the_prompt_carries_instructions_and_environment() {
        let env = Environment {
            os: "linux".into(),
            shell: "bash".into(),
            cwd: "/w".into(),
            branch: Some("main".into()),
            date: "2026-11-26".into(),
            mode: "ask".into(),
            interactive: false,
            model: String::new(),
        };
        let read = [Instruction { path: "/w/ARENA.md".into(), text: "Run make test.".into(), cut: false }];
        let skills = "Skills: ways of doing tasks.\n- release: How to release\n";
        let remembered = "\n<memory>\nThe tests need docker.\n</memory>\n";
        let s = system_prompt(&env, &read, None, Some(skills), remembered);
        assert!(s.contains("<instructions from=\"/w/ARENA.md\">\nRun make test.\n</instructions>"));
        assert!(s.contains("Git branch: main\n"));
        assert!(s.contains("Nobody can answer"));
        // From what changes least to what changes most: the instructions, the skills, the memory, then where it is.
        let at = |part: &str| s.find(part).unwrap_or_else(|| panic!("{part} in {s}"));
        // A rule of how to work, not of keeping the plan.
        assert!(at("- Cite code as path:line") < at("Nobody can answer"));
        assert!(at("Nobody can answer") < at("Task management:"));
        assert!(at("Nobody can answer") < at("<instructions from"));
        assert!(at("</instructions>") < at("Skills: ways") && at("- release") < at("<memory>"));
        assert!(at("</memory>") < at("<environment>"));
        assert!(s.ends_with("Mode: ask\n</environment>\n"), "the environment is last: {s}");
        // A new day, a new branch: all before the environment is the same, so the engine's cache of it holds.
        let next = Environment { date: "2026-11-27".into(), branch: Some("other".into()), ..env.clone() };
        let t = system_prompt(&next, &read, None, Some(skills), remembered);
        let env_at = at("\n<environment>");
        assert_eq!(s[..env_at], t[..env_at]);
        assert_ne!(s, t);
    }

    #[test]
    fn how_the_plan_is_kept_is_told_only_while_the_session_has_the_plan_tool() {
        for interactive in [true, false] {
            let env = Environment {
                os: "linux".into(),
                shell: "bash".into(),
                cwd: "/w".into(),
                branch: None,
                date: "2026-11-26".into(),
                mode: "ask".into(),
                interactive,
                model: String::new(),
            };
            let whole = system_prompt(&env, &[], None, None, "");
            let mut s = whole.clone();
            keep_task_management(&mut s, true);
            assert_eq!(s, whole, "it is there already");
            keep_task_management(&mut s, false);
            assert!(!s.contains("Task management:") && !s.contains("plan tool"), "{s}");
            assert!(s.contains("- Cite code as path:line") && s.contains("<environment>"));
            assert_eq!(s.contains("Nobody can answer"), !interactive);
            let without = s.clone();
            keep_task_management(&mut s, false);
            assert_eq!(s, without);
            // Back on: as it was made.
            keep_task_management(&mut s, true);
            assert_eq!(s, whole);
        }
        // An output style in the coding instructions' place: none, on or off.
        let env = Environment {
            os: "linux".into(),
            shell: "bash".into(),
            cwd: "/w".into(),
            branch: None,
            date: "2026-11-26".into(),
            mode: "ask".into(),
            interactive: true,
            model: String::new(),
        };
        let style = crate::output_style::Style {
            name: "Terse".into(),
            description: String::new(),
            text: "One line.".into(),
            keep_coding: false,
            from: "yours".into(),
            file: None,
        };
        let instead = system_prompt(&env, &[], Some(&style), None, "");
        let mut s = instead.clone();
        keep_task_management(&mut s, true);
        assert_eq!(s, instead);
    }

    #[test]
    fn a_style_adds_to_the_coding_instructions_or_takes_their_place() {
        let env = Environment {
            os: "linux".into(),
            shell: "bash".into(),
            cwd: "/w".into(),
            branch: None,
            date: "2026-11-26".into(),
            mode: "ask".into(),
            interactive: true,
            model: String::new(),
        };
        let style = |keep: bool| crate::output_style::Style {
            name: "Terse".into(),
            description: String::new(),
            text: "One line.".into(),
            keep_coding: keep,
            from: "yours".into(),
            file: None,
        };
        let kept = system_prompt(&env, &[], Some(&style(true)), None, "");
        assert!(kept.contains("Read before you change") && kept.contains("# Output style: Terse\nOne line."));
        let instead = system_prompt(&env, &[], Some(&style(false)), None, "");
        assert!(!instead.contains("Read before you change") && instead.contains("# Output style: Terse\nOne line."));
        assert!(instead.contains("<environment>"));
        let default = crate::output_style::builtin().into_iter().next().expect("default");
        assert_eq!(system_prompt(&env, &[], Some(&default), None, ""), system_prompt(&env, &[], None, None, ""));
    }

    fn env_for(model: &str) -> Environment {
        Environment {
            os: "linux".into(),
            shell: "bash".into(),
            cwd: "/w".into(),
            branch: None,
            date: "2026-12-07".into(),
            mode: "ask".into(),
            interactive: true,
            model: model.into(),
        }
    }

    #[test]
    fn the_rules_of_how_to_work_grew_by_at_most_450_bytes() {
        // The rules as v0.9.0 had them: 861 bytes.
        assert!(HOW_TO_WORK.len() <= 861 + 450, "{} B", HOW_TO_WORK.len());
        for rule in [
            "use them, not shell find, cat, sed or grep",
            "A wide search can go to the task tool.",
            "reproduce it or find the failing test, find the cause before you change anything",
            "Never invent a path, function or API: find it first.",
            "use the lines the error shows rather than reading the file again",
            "what you ran, what it gave, and what you did not check",
        ] {
            assert!(HOW_TO_WORK.replace("\\\n", "").contains(rule), "{rule}");
        }
    }

    #[test]
    fn a_qwen_model_is_told_how_to_call_the_tools_and_others_are_not() {
        let plain = system_prompt(&env_for("gpt-5"), &[], None, None, "");
        for id in ["Qwen3-Coder-30B", "qwen2.5-coder:32b", "unsloth/QWEN3-8B-GGUF"] {
            let q = system_prompt(&env_for(id), &[], None, None, "");
            assert_eq!(q, plain.replacen("\n<environment>", &format!("{QWEN_PROFILE}\n<environment>"), 1), "{id}");
        }
        assert!(!plain.contains("Calling tools:"));
        assert!(QWEN_PROFILE.len() <= 700, "{} B", QWEN_PROFILE.len());
        // The plan's rules go before it, as they are put back, and the same each time for the session's model.
        let q = system_prompt(&env_for("qwen3"), &[], None, None, "");
        let mut s = q.clone();
        keep_task_management(&mut s, false);
        assert!(!s.contains("Task management:") && s.contains("Calling tools:"));
        keep_task_management(&mut s, true);
        assert_eq!(s, q);
        assert!(q.find("Task management:") < q.find("Calling tools:"));
        assert!(q.find("Calling tools:") < q.find("<environment>"));
        // Its worked calls are calls the tools take.
        assert!(QWEN_PROFILE.contains("read_file {\"path\": \"src/a.rs\"}"), "{QWEN_PROFILE}");
        assert!(QWEN_PROFILE.contains("\"old_string\"") && QWEN_PROFILE.contains("\"new_string\""));
        assert!(is_qwen("qwen") && !is_qwen("llama-3.3-70b"));
    }

    #[test]
    fn the_branch_from_head() {
        let d = tempfile::tempdir().expect("temp");
        std::fs::create_dir_all(d.path().join(".git")).expect("mkdir");
        std::fs::write(d.path().join(".git/HEAD"), "ref: refs/heads/feature/x\n").expect("w");
        assert_eq!(git_branch(d.path()).as_deref(), Some("feature/x"));
    }
}

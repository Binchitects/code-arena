//! What a host may say to the window on it. Most of what a host's driver says is about the host: its files, its git,
//! its session. Some kinds of message are this computer's own process' to say: they start a program or open a page or
//! a file here, close or hide this computer's windows, or speak of this computer's updates and phones. A host's line of
//! such a kind is passed over ([`window_s_own`]).
//!
//! **A kind added to the window is placed here**: refused from a host ([`OWN`], [`OWN_ALL`]), or among the tests' `SAFE`,
//! with why it can do nothing to this computer by itself. A test goes through every kind the window knows and fails for
//! one that is in neither.

/// The kinds a host must not say.
const OWN: &[&str] = &[
    // Its paths are files of this computer that may be read and sent.
    "attach_picked",
    // What this computer opened, or could not.
    "media_open",
    "diagram_open",
    // This computer's updates: `update_done` names a program that Restart starts.
    "update_done",
    "update_checked",
    "update_progress",
    // The desktop's words to a window (a second launch, the PET's process): they show and hide it.
    "window_show",
    "pet_toggle",
    "pet_resident",
    // The end of this computer's own process or session: the window closes on it.
    "stop_asked",
    "driver_stopped",
    // The phones of this computer: a code scanned from the window would pair a phone with the host.
    "phones",
    // What the line carries beside the session: taken out before the window ([`crate::remote_way`]), whole or not at all.
    "way",
];

/// The beginnings of names no host may use: the links' own messages, the PET's process' to its card, the phones'.
const OWN_ALL: &[&str] = &["remote_", "card_", "phone_"];

fn refused(kind: &str) -> bool {
    OWN.contains(&kind) || OWN_ALL.iter().any(|all| kind.starts_with(all))
}

/// Whether a line of the host's is one the window must not take from it: a kind only this computer's process says,
/// or a line whose kind cannot be told (its `type` said twice, or no message at all). Its kind is read as the
/// window reads it, from the whole line: a host may put `type` anywhere in it, spaced or escaped.
pub(super) fn window_s_own(line: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct Head {
        #[serde(rename = "type")]
        kind: Option<String>,
    }
    match serde_json::from_str::<Head>(line) {
        Ok(Head { kind: Some(k) }) => refused(&k),
        Ok(Head { kind: None }) => false,
        Err(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;

    use serde_json::json;

    use super::*;

    /// The kinds a host may say, each group with why nothing on this computer is done by one of them alone. What was
    /// looked for in the window's part that takes each: a program started, a page or a file opened, a file written,
    /// the clipboard set, a key or a file of this computer's sent, the window closed. An address a host gives is
    /// opened on a click only, and only when it is a web address (`citations::browse`).
    const SAFE: &[(&str, &str)] = &[
        (
            "drawn in the chat, its bars and its box",
            "answered ask attached changes compact_refused compact_set compacted compacting compaction context_detail \
             deferred goal_cancel goal_drop goal_next goal_pause goal_resume goal_set history job_output jobs library \
             light loop_add loop_stop loops notice older plan_clear plan_left_dismiss plan_resume plan_review plan_undo \
             pr pr_watch question question_answer question_closed queue queue_error queued rated reasoning refused \
             review review_bases review_step rewind_preview rewound root_password_done status status_line step_end \
             steps_compacted tasks text thought took took_in tool_end tool_mode tool_progress tool_settings tool_start \
             tool_waiting tools turn_continue turn_end turn_start user vm_login_done",
        ),
        (
            "a box for a password of the host's: what is typed goes to the host, which asked",
            "root_password vm_login sign_in",
        ),
        ("how the host's session stands", "hello state behind live settings_changed ui_action workbench_mode"),
        // Another than the person's own exit is passed over.
        ("closes the window only when the person had asked it to", "bye"),
        // Put into tabs of the host's own files, once, when the window asked for them.
        ("hot exit's texts, kept on the host", "backups"),
        (
            "the host's files, shown in the editor and the Explorer",
            "copied copy created deleted file files folder_opened folders formatted formatters imported inline_edited \
             ls recent_folders renamed replaced restored saved search stats symbols completion workspace_file",
        ),
        (
            "how far a file the person attached has come, and the most one may hold (held to this computer's ceiling)",
            "attach_limits attach_pick attach_progress attached_file",
        ),
        (
            "the host's git",
            "git_branches git_commit_files git_committed git_done git_failed git_log git_merge_info git_repositories \
             git_shown git_status",
        ),
        (
            "the host's terminals: what is copied from one, the person copies",
            "term_exit term_open term_out term_started terms",
        ),
        (
            "the host's programs: its tasks, tests, debuggers, kernels and language servers run there. (A notebook's \
             output in HTML is written to a page of its own here and opened in the browser on a click only.)",
            "build_configuration dap_msg debug_failed debug_needs debug_sessions debug_source debug_started debug_state \
             debug_stop debug_untrusted event lsp_log lsp_msg lsp_servers lsp_state nb_done nb_kernel nb_output nb_start \
             problems problems_running response run_configs run_failed run_needs run_started run_stop run_untrusted \
             task_failed task_list task_needs task_pick task_started task_stop task_untrusted tests tests_done \
             tests_listing tests_result tests_running",
        ),
        ("a picture, drawn", "browser_error browser_frame browser_pages diagram media media_save"),
        (
            "the host's lists: extensions, tools, skills, memories, checks, rules",
            "assistants broadcasts catalogue catalogue_entry checklist_delete checklist_off checklist_on checklist_save \
             checklist_tick checklists doctor ext_contributions ext_enable ext_file ext_import ext_install ext_local \
             ext_recommended ext_trust ext_uninstall extensions hooks import_done import_plan legacy_done legacy_found \
             memory metrics output_styles permissions plugins project_needed project_view projects provider_added \
             provider_removed providers sandbox servers skill_exported skill_import_preview skill_imported skill_made \
             skills snippet_new snippets trust",
        ),
        (
            "the host's sessions, background work and account",
            "account agent agent_task agent_task_new agent_task_stop agent_tasks arena_agent_run arena_agent_run_get \
             arena_agents arena_chat_opened arena_chats arena_tasks automation feedback job_answer job_open job_stop \
             kept_runs schedule_history schedule_log schedule_words session_found session_notice session_sync \
             session_window sessions sessions_all sessions_sent signed_out",
        ),
        (
            "the settings in force on the host, and what the window looks like by them: none is written here",
            "saved_user scene_quiet setting_refused settings settings_schema theme themes user_file vscode_imported \
             vscode_settings workspace_settings",
        ),
        (
            "the PET of the window, drawn: its character, and what its quick chat says",
            "pet_ask pet_history pet_new pet_note pet_now pet_remind pet_reminder pet_rows pet_said pet_seen pet_shown \
             pet_stop pet_strip pet_taken pet_words pets place_keep",
        ),
    ];

    /// Kinds that are placed already, and that the window does not know yet.
    const COMING: &[(&str, &str)] = &[("the ports that listen on the host: opened here on a click only", "ports")];

    /// A source without its comments and its tests, each string but a word (`"a_word"`) and each character empty: what
    /// is left can be read by its brackets.
    fn plain(text: &str) -> String {
        let b: Vec<char> = text.chars().collect();
        let mut out = String::with_capacity(text.len());
        let mut i = 0;
        while i < b.len() {
            let word_before = i > 0 && (b[i - 1].is_alphanumeric() || b[i - 1] == '_');
            if b[i] == '/' && b.get(i + 1) == Some(&'/') {
                while i < b.len() && b[i] != '\n' {
                    i += 1;
                }
            } else if b[i] == 'r' && !word_before && matches!(b.get(i + 1), Some('#' | '"')) {
                let hashes = b[i + 1..].iter().take_while(|c| **c == '#').count();
                if b.get(i + 1 + hashes) != Some(&'"') {
                    out.push('r');
                    i += 1;
                    continue;
                }
                let end: String = std::iter::once('"').chain(std::iter::repeat_n('#', hashes)).collect();
                let rest: String = b[i + 2 + hashes..].iter().collect();
                let len = rest.find(&end).map_or(rest.chars().count(), |at| rest[..at].chars().count());
                i += 2 + hashes + len + end.len();
                out.push_str("\"\"");
            } else if b[i] == '\'' && (b.get(i + 1) == Some(&'\\') || b.get(i + 2) == Some(&'\'')) {
                i += if b[i + 1] == '\\' { 3 } else { 2 };
                while i < b.len() && b[i] != '\'' {
                    i += 1;
                }
                i += 1;
                out.push_str("' '");
            } else if b[i] == '"' {
                let from = i + 1;
                i += 1;
                while i < b.len() && b[i] != '"' {
                    i += if b[i] == '\\' { 2 } else { 1 };
                }
                let said: String = b[from..i.min(b.len())].iter().collect();
                i += 1;
                let word = said.starts_with(|c: char| c.is_ascii_lowercase())
                    && said.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
                out.push('"');
                out.push_str(if word { &said } else { "" });
                out.push('"');
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        out
    }

    /// The text after `open` (a `{`, at `at`) up to its end.
    fn body(t: &str, at: usize) -> &str {
        let mut depth = 0;
        for (i, c) in t[at..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return &t[at + 1..at + i];
            }
        }
        &t[at + 1..]
    }

    fn untested(mut t: String) -> String {
        let tests = regex::Regex::new(r"#\[cfg\((all\()?test[^\]]*\]\s*(pub(\([a-z]+\))? )?mod \w+ \{").expect("re");
        while let Some((from, open)) = tests.find(&t).map(|m| (m.start(), m.end() - 1)) {
            let end = open + body(&t, open).len() + 2;
            t.replace_range(from..end.min(t.len()), "");
        }
        t
    }

    /// The patterns of a `match`'s arms, without their conditions.
    fn arms(body: &str) -> Vec<String> {
        let (mut out, mut depth, mut now) = (Vec::new(), 0, String::new());
        let mut chars = body.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '{' | '(' | '[' => depth += 1,
                '}' | ')' | ']' => {
                    depth -= 1;
                    if depth == 0 && c == '}' {
                        now.clear();
                        continue;
                    }
                }
                '=' if depth == 0 && chars.peek() == Some(&'>') => {
                    chars.next();
                    out.push(now.split(" if ").next().unwrap_or("").to_string());
                    now.clear();
                    continue;
                }
                ',' if depth == 0 => {
                    now.clear();
                    continue;
                }
                _ => {}
            }
            now.push(c);
        }
        out
    }

    /// Every kind of message the window's sources look for, and where.
    fn known() -> BTreeMap<String, BTreeSet<String>> {
        fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).expect("the window's sources").flatten() {
                let p = e.path();
                let name = e.file_name().to_string_lossy().into_owned();
                if p.is_dir() {
                    sources(&p, out);
                } else if name.ends_with(".rs") && name != "tests.rs" && !name.ends_with("_tests.rs") {
                    out.push(p);
                }
            }
        }
        let re = |r: &str| regex::Regex::new(r).expect("re");
        let word = re(r#""([a-z][a-z0-9_]*)""#);
        let named = re(r#"let (\w+) = \w+\["type"\]"#);
        let matched = re(r"\bmatch ([^{};]*?)\{");
        let same = re(r#"\["type"\](?:\.as_str\(\))?\s*(?:==|!=)\s*(?:Some\()?"([a-z][a-z0-9_]*)""#);
        let one_of = re(r#"matches!\(\s*(\w+(?:\["type"\][^,]*)?),([^)]*)"#);
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ca-native/src");
        let mut files = Vec::new();
        sources(&root, &mut files);
        let mut all: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for f in files {
            let t = untested(plain(&std::fs::read_to_string(&f).expect("read")));
            let file = f.strip_prefix(&root).expect("under it").display().to_string();
            let mut add = |text: &str| {
                for w in word.captures_iter(text) {
                    all.entry(w[1].to_string()).or_default().insert(file.clone());
                }
            };
            let mut names: BTreeSet<&str> =
                named.captures_iter(&t).filter_map(|c| c.get(1)).map(|n| n.as_str()).collect();
            names.insert("kind");
            for m in matched.captures_iter(&t) {
                let (of, open) = (m[1].trim(), m.get(0).expect("whole").end() - 1);
                let is = of.contains("[\"type\"]")
                    || (of.starts_with("kind(") && of.ends_with(')'))
                    // A `kind` that is no message's (a file's, a task's) is read by its own `let`.
                    || (names.contains(of) && (of != "kind" || t.contains("let kind = m[\"type\"]") || file == "notify.rs"));
                if is {
                    arms(body(&t, open)).iter().for_each(|a| add(a));
                }
            }
            for m in same.captures_iter(&t) {
                add(&format!("\"{}\"", &m[1]));
            }
            for m in one_of.captures_iter(&t) {
                if m[1].contains("[\"type\"]") || names.contains(&m[1]) {
                    add(&m[2]);
                }
            }
        }
        all
    }

    fn words(list: &[(&str, &'static str)]) -> Vec<&'static str> {
        list.iter().flat_map(|(_, all)| all.split_whitespace()).collect()
    }

    #[test]
    fn every_kind_the_window_knows_is_refused_from_a_host_or_marked_safe() {
        let known = known();
        // The sources are read: kinds of each form they are looked for in.
        for k in ["term_out", "job_output", "remote_link", "notice", "thought", "behind", "driver_stopped", "vm_login"]
        {
            assert!(known.contains_key(k), "{k} is not found: is the window read as it is written?");
        }
        let (safe, coming) = (words(SAFE), words(COMING));
        let neither: Vec<_> = known
            .iter()
            .filter(|(k, _)| !refused(k) && !safe.contains(&k.as_str()) && !coming.contains(&k.as_str()))
            .collect();
        assert!(
            neither.is_empty(),
            "a host may say these, and nobody looked at what they do on this computer: put each in OWN, or in SAFE with \
             why ({neither:?})"
        );
        let mut once = BTreeSet::new();
        for k in safe.iter().chain(&coming) {
            assert!(!refused(k), "{k} is refused and marked safe");
            assert!(once.insert(*k), "{k} is marked twice");
        }
        let gone: Vec<_> = safe.iter().filter(|k| !known.contains_key(**k)).collect();
        assert!(gone.is_empty(), "the window knows these no more: take them out ({gone:?})");
    }

    #[test]
    fn a_line_of_this_computer_s_own_is_passed_over_however_it_is_written() {
        for kind in OWN.iter().copied().chain(["remote_link", "remote_answer", "phone_code", "card_over"]) {
            assert!(window_s_own(&json!({"type": kind}).to_string()), "{kind}");
            assert!(
                window_s_own(&format!("{{\"pad\":\"{}\", \"\\u0074ype\" : \"{kind}\"}}", "x".repeat(200))),
                "{kind}"
            );
        }
        assert!(window_s_own("{\"type\":\"text\",\"type\":\"window_show\"}"), "said twice");
        assert!(window_s_own("not a message"));
        assert!(!window_s_own(&json!({"type": "text", "delta": "\"type\":\"way\""}).to_string()));
    }
}

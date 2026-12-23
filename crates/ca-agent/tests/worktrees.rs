//! Sub-agents in git worktrees of their own, through the `task` tool: at the same time, put back, kept and said.

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ca_agent::Window;
use ca_agent::policy::{Mode, Policy, Rules};
use ca_agent::task::{Crew, TaskTool};
use ca_llm::ToolDef;
use ca_tools::{Context, Kind, Output, Owner, Tool};
use common::{agent, call, crew_of, say, shell_tools};
use serde_json::{Value, json};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

/// Answers each sub-agent its own script, told by a word of its task, and keeps every request.
struct Scripts {
    of: Vec<(&'static str, Vec<String>)>,
    seen: Arc<Mutex<Vec<Value>>>,
}

impl Respond for Scripts {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&req.body).expect("json");
        let messages = body["messages"].as_array().expect("messages");
        let asked = messages.iter().find(|m| m["role"] == "user").map(|m| m["content"].to_string()).unwrap_or_default();
        let at = messages.iter().filter(|m| m["role"] == "tool").count();
        let answer = self.of.iter().find(|(w, _)| asked.contains(w)).and_then(|(_, a)| a.get(at)).cloned();
        self.seen.lock().expect("seen").push(body);
        match answer {
            Some(a) => ResponseTemplate::new(200).set_body_string(a),
            None => ResponseTemplate::new(400).set_body_json(json!({"error": {"message": "past the script"}})),
        }
    }
}

/// Ends only once two sub-agents have called it: proof that both are at work.
struct Meet(tokio::sync::Barrier);

#[async_trait::async_trait]
impl Tool for Meet {
    fn def(&self) -> ToolDef {
        ToolDef { name: "meet".into(), description: String::new(), parameters: json!({"type": "object"}) }
    }
    fn kind(&self) -> Kind {
        Kind::Edit
    }
    fn subject(&self, _: &Value) -> String {
        String::new()
    }
    async fn run(&self, _: Value, _: &Context) -> Output {
        match tokio::time::timeout(Duration::from_secs(60), self.0.wait()).await {
            Ok(_) => Output::ok("met"),
            Err(_) => Output::error("alone"),
        }
    }
}

/// The session's mode is plan once it was called.
struct ToPlan(Arc<ca_agent::LiveMode>);

#[async_trait::async_trait]
impl Tool for ToPlan {
    fn def(&self) -> ToolDef {
        ToolDef { name: "to_plan".into(), description: String::new(), parameters: json!({"type": "object"}) }
    }
    fn kind(&self) -> Kind {
        Kind::Read
    }
    fn subject(&self, _: &Value) -> String {
        String::new()
    }
    async fn run(&self, _: Value, _: &Context) -> Output {
        self.0.set(Mode::Plan);
        Output::ok("plan")
    }
}

struct Case {
    _dir: tempfile::TempDir,
    root: PathBuf,
    under: PathBuf,
    crew: Crew,
    seen: Arc<Mutex<Vec<Value>>>,
    said: Arc<Mutex<Vec<String>>>,
    _server: MockServer,
}

fn git(dir: &Path, args: &[&str]) {
    let o = std::process::Command::new("git").args(args).current_dir(dir).output().expect("git");
    assert!(o.status.success(), "{args:?}: {}", String::from_utf8_lossy(&o.stderr));
}

fn lines(first: &str, last: &str) -> String {
    format!("{first}\n2\n3\n4\n5\n6\n7\n{last}\n")
}

async fn case(mode: Mode, repository: bool, of: Vec<(&'static str, Vec<String>)>) -> Case {
    let dir = tempfile::tempdir().expect("temp");
    let base = std::fs::canonicalize(dir.path()).expect("canon");
    let (root, under) = (base.join("proj"), base.join("trees"));
    std::fs::create_dir(&root).expect("mkdir");
    std::fs::write(root.join("a.txt"), lines("1", "8")).expect("write");
    if repository {
        // By the name it was made with: git on Windows need not work in a folder named as canonicalize names it.
        let root = dir.path().join("proj");
        git(&root, &["init", "-q"]);
        for (k, v) in [("user.email", "t@example.com"), ("user.name", "T"), ("core.autocrlf", "false")] {
            git(&root, &["config", k, v]);
        }
        git(&root, &["add", "."]);
        git(&root, &["commit", "-qm", "start"]);
    }
    // Not committed: a worktree has it all the same.
    std::fs::write(root.join("notes.txt"), "mine\n").expect("write");
    let server = MockServer::start().await;
    let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
    Mock::given(wiremock::matchers::path("/v1/chat/completions"))
        .respond_with(Scripts { of, seen: seen.clone() })
        .mount(&server)
        .await;
    let mut tools = shell_tools();
    tools.push(Arc::new(Meet(tokio::sync::Barrier::new(2))));
    let mut a = agent(&server, &root, tools, Window::default(), mode, "Working folder: here");
    a.ctx.worktrees = Some(under.clone());
    a.ctx.checkpoints.begin(1);
    let mut crew = crew_of(&a);
    let said: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = said.clone();
    crew.say = Arc::new(move |l| sink.lock().expect("said").push(l));
    Case { _dir: dir, root, under, crew, seen, said, _server: server }
}

impl Case {
    fn tool(&self) -> TaskTool {
        TaskTool::new(Arc::new(Mutex::new(Some(self.crew.clone()))))
    }

    fn ctx(&self) -> Context {
        let mut ctx = self.crew.ctx.clone();
        ctx.owner = Owner::Session(Some(1));
        ctx
    }

    async fn task(&self, prompt: &str) -> Output {
        let args = json!({"description": "a job", "prompt": prompt, "isolation": "worktree"});
        self.tool().run(args, &self.ctx()).await
    }

    /// Meets the sub-agent that calls `meet`.
    async fn meet(&self) {
        let meet = self.crew.tools.iter().find(|t| t.def().name == "meet").expect("meet").clone();
        let o = meet.run(json!({}), &self.ctx()).await;
        assert!(!o.is_error, "{}", o.text);
    }

    /// `does` what someone else does while the sub-agent waits between its two meetings.
    async fn meanwhile(&self, does: impl FnOnce()) {
        self.meet().await;
        does();
        self.meet().await;
    }

    fn has(&self, rel: &str) -> Option<String> {
        std::fs::read_to_string(self.root.join(rel)).ok()
    }

    fn trees(&self) -> usize {
        std::fs::read_dir(&self.under).map_or(0, |d| d.count())
    }
}

fn edit(n: usize, old: &str, new: &str) -> String {
    call(n, "edit_file", json!({"path": "a.txt", "old_string": old, "new_string": new}))
}

#[tokio::test]
async fn two_that_change_files_work_at_the_same_time_and_a_rewind_takes_both_back() {
    let script = |own: &str, old: &str, new: &str| {
        vec![
            call(1, "meet", json!({})),
            call(2, "write_file", json!({"path": own, "content": "made\n"})),
            edit(3, old, new),
            say("Done."),
        ]
    };
    let c = case(
        Mode::AutoEdit,
        true,
        vec![("JOB-ONE", script("one.txt", "1\n2", "one\n2")), ("JOB-TWO", script("two.txt", "7\n8", "7\neight"))],
    )
    .await;
    let (tool, ctx) = (c.tool(), c.ctx());
    let run = |p: &str| tool.run(json!({"description": "a job", "prompt": p, "isolation": "worktree"}), &ctx);
    let (one, two) = tokio::join!(run("JOB-ONE"), run("JOB-TWO"));
    for o in [&one, &two] {
        assert!(!o.is_error, "{}", o.text);
        assert!(o.text.contains("put back into the folder") && o.wrote.len() == 2, "{}", o.text);
        assert!(o.wrote.iter().all(|w| w.starts_with(&c.root)), "{:?}", o.wrote);
    }
    assert!(one.text.contains("Joined with another") != two.text.contains("Joined with another"));
    assert_eq!(c.has("a.txt"), Some(lines("one", "eight")));
    assert_eq!((c.has("one.txt").as_deref(), c.has("two.txt").as_deref()), (Some("made\n"), Some("made\n")));
    assert_eq!(c.trees(), 0);
    let r = c.crew.ctx.checkpoints.rewind(1);
    assert!(r.failed.is_empty() && r.kept.is_empty(), "{r:?}");
    assert_eq!((c.has("a.txt"), c.has("one.txt"), c.has("two.txt")), (Some(lines("1", "8")), None, None));
}

/// What follows a turn (a commit of its own changes, a goal's count of its work) asks for every file it changed: a new
/// name committed without the old one's end would leave both.
#[tokio::test]
async fn a_file_renamed_in_the_worktree_is_the_turns_under_both_names() {
    let answers = vec![call(1, "run_shell", json!({"command": "git mv a.txt b.txt"})), say("Renamed.")];
    let c = case(Mode::Yolo, true, vec![("JOB", answers)]).await;
    let o = c.task("JOB").await;
    assert!(!o.is_error && o.text.contains("a.txt (deleted)"), "{}", o.text);
    assert_eq!((c.has("a.txt"), c.has("b.txt")), (None, Some(lines("1", "8"))));
    let mut wrote = o.wrote.clone();
    wrote.sort();
    assert_eq!(wrote, [c.root.join("a.txt"), c.root.join("b.txt")]);
}

#[tokio::test]
async fn it_is_told_of_its_worktree_and_reads_what_is_not_committed_there() {
    let answers = vec![call(1, "read_file", json!({"path": "notes.txt"})), say("Read it.")];
    let c = case(Mode::AutoEdit, true, vec![("JOB", answers)]).await;
    let folder = c.root.display().to_string();
    let o = c.task(&format!("JOB: read {folder}/notes.txt")).await;
    assert!(!o.is_error && o.text.contains("It changed no file"), "{}", o.text);
    let seen = c.seen.lock().expect("seen");
    let (system, prompt) =
        (seen[0]["messages"][0]["content"].to_string(), seen[0]["messages"][1]["content"].to_string());
    assert!(
        system.contains("# Your worktree") && !prompt.contains(json!(folder).to_string().trim_matches('"')),
        "{prompt}"
    );
    assert!(seen[1]["messages"].to_string().contains("mine"), "{}", seen[1]["messages"]);
    assert_eq!(c.trees(), 0);
}

#[tokio::test]
async fn a_file_the_person_changed_meanwhile_leaves_the_folder_alone_and_says_where_the_work_is() {
    // The person's part is between the two meetings, while the sub-agent waits.
    let answers =
        vec![edit(1, "1\n2", "one\n2"), call(2, "meet", json!({})), call(3, "meet", json!({})), say("Changed a.txt.")];
    let c = case(Mode::AutoEdit, true, vec![("JOB", answers)]).await;
    let (o, ()) = tokio::join!(
        c.task("JOB"),
        c.meanwhile(|| {
            std::fs::write(c.root.join("a.txt"), lines("1", "mine")).expect("write");
        })
    );
    assert!(o.is_error && o.wrote.is_empty(), "{}", o.text);
    assert!(
        o.text.starts_with("NOTHING it changed is in the folder: a.txt was changed in the folder meanwhile"),
        "{}",
        o.text
    );
    assert!(o.text.contains("Changed a.txt."), "its report is there too: {}", o.text);
    assert_eq!(c.has("a.txt"), Some(lines("1", "mine")));
    assert_eq!(c.trees(), 1);
    let kept = ca_agent::worktree::left::list(&c.under).remove(0).tree;
    assert!(o.text.contains(&kept.display().to_string()), "{}", o.text);
    assert_eq!(std::fs::read_to_string(kept.join("a.txt")).expect("kept"), lines("one", "8"));
}

#[tokio::test]
async fn with_no_repository_it_works_in_the_folder_and_says_so() {
    let answers = vec![edit(1, "1\n2", "one\n2"), say("Done.")];
    let c = case(Mode::AutoEdit, false, vec![("JOB", answers)]).await;
    let o = c.task("JOB").await;
    assert!(!o.is_error, "{}", o.text);
    assert!(
        o.text
            .contains("(No worktree: this folder is not in a git repository. It worked in the folder itself, alone.)"),
        "{}",
        o.text
    );
    assert_eq!(c.has("a.txt"), Some(lines("one", "8")));
}

#[tokio::test]
async fn a_definition_asks_for_it_and_one_that_only_reads_gets_none() {
    let answers = |t: &str| vec![call(1, "read_file", json!({"path": "a.txt"})), say(t)];
    let mut c = case(Mode::AutoEdit, true, vec![("JOB-ONE", answers("one")), ("JOB-TWO", answers("two"))]).await;
    let lib = c.root.parent().expect("parent").join("lib");
    std::fs::create_dir_all(lib.join("agents")).expect("mkdir");
    let def = |name: &str, tools: &str| {
        let text = format!("---\ndescription: d\nisolation: worktree\ntools: {tools}\n---\nDo it.");
        std::fs::write(lib.join(format!("agents/{name}.md")), text).expect("write");
    };
    def("fixer", "read_file, edit_file");
    def("reader", "read_file");
    c.crew.sources = vec![ca_agent::library::Source { label: "yours".into(), dir: lib }];
    let run = |agent: &'static str, prompt: &'static str| {
        let (tool, ctx) = (c.tool(), c.ctx());
        async move { tool.run(json!({"description": "d", "prompt": prompt, "agent": agent}), &ctx).await }
    };
    let o = run("fixer", "JOB-ONE").await;
    assert!(o.text.contains("It changed no file in its worktree"), "{}", o.text);
    let o = run("reader", "JOB-TWO").await;
    assert!(!o.is_error && !o.text.contains("worktree"), "{}", o.text);
}

#[tokio::test]
async fn a_rule_by_path_holds_in_the_worktree() {
    let answers = vec![edit(1, "1\n2", "one\n2"), say("Refused.")];
    let mut c = case(Mode::AutoEdit, true, vec![("JOB", answers)]).await;
    c.crew.policy = Policy::new(Mode::AutoEdit, Rules::from_setting(&json!({"deny": ["edit_file(a.txt)"]})));
    let o = c.task("JOB").await;
    assert!(o.text.contains("It changed no file"), "{}", o.text);
    let told = c.seen.lock().expect("seen")[1]["messages"].to_string();
    assert!(told.contains("a kept rule refuses it"), "{told}");
    assert_eq!(c.has("a.txt"), Some(lines("1", "8")));
}

#[tokio::test]
async fn a_guard_whose_script_git_ignores_is_not_got_round_by_a_worktree() {
    for command in ["git hash-object guard.txt", "git hash-object \"$CODE_ARENA_PROJECT_DIR/guard.txt\""] {
        // The second is a shell's of other systems: here only what is made of it is looked at.
        let answers = vec![call(1, "read_file", json!({"path": "a.txt"})), say("Read it.")];
        let mut c = case(Mode::AutoEdit, true, vec![("JOB", answers)]).await;
        std::fs::write(c.root.join(".git/info/exclude"), "guard.txt\n").expect("write");
        std::fs::write(c.root.join("guard.txt"), "a script\n").expect("write");
        let declared = json!({"PreToolUse": [{"hooks": [{"type": "command", "command": command}]}]});
        let (list, said) = ca_agent::hooks::parse(&declared, "yours");
        assert!(said.is_empty(), "{said:?}");
        c.crew.hooks = Arc::new(ca_agent::hooks::Hooks { list, cwd: c.root.clone(), ..Default::default() });
        let o = c.task("JOB").await;
        assert!(
            !o.is_error && o.text.contains("(No worktree: a hook that guards its calls runs guard.txt"),
            "{}",
            o.text
        );
        // One that is in the copy guards there.
        std::fs::write(c.root.join(".git/info/exclude"), "").expect("write");
        let o = c.task("JOB").await;
        assert!(o.text.contains("It changed no file in its worktree"), "{}", o.text);
    }
}

#[tokio::test]
async fn one_that_fails_after_a_change_keeps_its_worktree_and_one_that_changed_nothing_leaves_none() {
    let c = case(Mode::AutoEdit, true, vec![("JOB-ONE", vec![edit(1, "1\n2", "one\n2")]), ("JOB-TWO", vec![])]).await;
    let o = c.task("JOB-ONE").await;
    assert!(o.is_error && o.text.contains("could not finish") && o.text.contains("Its worktree is kept"), "{}", o.text);
    assert_eq!((c.trees(), c.has("a.txt")), (1, Some(lines("1", "8"))));
    let o = c.task("JOB-TWO").await;
    assert!(o.is_error && !o.text.contains("worktree"), "{}", o.text);
    assert_eq!(c.trees(), 1);
}

#[tokio::test]
async fn a_mode_changed_to_plan_while_it_worked_puts_nothing_back() {
    let answers = vec![
        edit(1, "1\n2", "one\n2"),
        call(2, "meet", json!({})),
        call(3, "write_file", json!({"path": "b.txt", "content": "b"})),
        say("Done."),
    ];
    let mut c = case(Mode::AutoEdit, true, vec![("JOB", answers)]).await;
    let live = ca_agent::LiveMode::new(Mode::AutoEdit);
    c.crew.policy.follow(live.clone());
    let (o, ()) = tokio::join!(c.task("JOB"), async {
        c.meet().await;
        live.set(Mode::Plan);
    });
    assert!(o.is_error && o.text.contains("the mode changed to plan"), "{}", o.text);
    assert_eq!((c.trees(), c.has("a.txt")), (1, Some(lines("1", "8"))));
}

#[tokio::test]
async fn one_that_changed_nothing_ends_well_and_leaves_none_though_the_mode_is_plan_by_then() {
    let mut c = case(Mode::AutoEdit, true, vec![("JOB", vec![call(1, "to_plan", json!({})), say("Looked.")])]).await;
    let live = ca_agent::LiveMode::new(Mode::AutoEdit);
    c.crew.policy.follow(live.clone());
    c.crew.tools.push(Arc::new(ToPlan(live.clone())));
    let o = c.task("JOB").await;
    assert_eq!(live.get(), Mode::Plan);
    assert!(!o.is_error && o.text.contains("It changed no file in its worktree"), "{}", o.text);
    assert_eq!(c.trees(), 0);
}

#[tokio::test]
async fn in_plan_mode_none_is_made() {
    let c = case(Mode::Plan, true, vec![("JOB", vec![say("A plan.")])]).await;
    let o = c.task("JOB").await;
    assert!(!o.is_error && !o.text.contains("worktree"), "{}", o.text);
    assert!(!c.under.exists() && !c.said.lock().expect("said").iter().any(|s| s.contains("worktree")));
}

#[tokio::test]
async fn the_model_is_told_of_it_only_where_it_can_be_had() {
    let mut c = case(Mode::AutoEdit, true, vec![]).await;
    let offers = |c: &Case| c.tool().def().parameters["properties"].get("isolation").is_some();
    c.crew.window.size = 65_536;
    assert!(offers(&c));
    c.crew.window.size = 16_384;
    assert!(!offers(&c), "a small window is not told of it");
    let mut bare = case(Mode::AutoEdit, false, vec![]).await;
    bare.crew.window.size = 65_536;
    assert!(!offers(&bare), "no repository");
}

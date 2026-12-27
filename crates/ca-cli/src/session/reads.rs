//! What reads something of a stranger's (a pull request), without a session: the model, the folder and four tools that
//! read files in it.
//!
//! The words it is given to read may ask for anything, and its answer may be put where everybody sees it. So it has
//! nothing that reaches out (no web, no browser, no server), nothing of the person's (no memory, no other session, no
//! instructions of theirs for every project), and what keeps a sign-in inside the folder is not read, whatever the
//! person allows their own agent. It makes no session and no `.code-arena/`, and starts no server.

use ca_agent::NoAsking;
use ca_agent::task::Crew;
use ca_tools::{Kind, Output, Tool};

use super::*;

/// The tools: they read this folder and nothing else.
const TOOLS: &[&str] = &["read_file", "list_dir", "glob", "grep"];

/// A tool that does not open what may keep a secret: git's own folder, whose settings hold the sign-in of a checkout
/// in a pipeline, and the files `holds_secrets` knows, which no rule of the person's opens here.
struct Shy(Arc<dyn Tool>);

/// Whether a path is, by its words, in git's own folder or one that may hold a secret.
fn shy_of(path: &str) -> bool {
    path.split(['/', '\\']).any(|part| part.trim_end_matches(['.', ' ']).eq_ignore_ascii_case(".git"))
        || ca_tools::text::holds_secrets(path)
}

/// Whether a path, as it is written or as it leads, is one it does not open.
fn kept_back(ctx: &Context, path: &str) -> bool {
    let root = ctx.workspace.root();
    shy_of(path)
        || ctx.workspace.resolve(path).is_ok_and(|real| {
            // Below the project only: the project itself may lie in a folder of such a name.
            shy_of(&real.strip_prefix(root).unwrap_or(&real).to_string_lossy())
        })
}

/// Whether a file of instructions really is one of the project's, and none that is kept back.
fn within_it(ws: &Workspace, path: &std::path::Path) -> bool {
    std::fs::canonicalize(path)
        .is_ok_and(|real| real.strip_prefix(ws.root()).is_ok_and(|below| !shy_of(&below.to_string_lossy())))
}

#[async_trait::async_trait]
impl Tool for Shy {
    fn def(&self) -> ca_llm::ToolDef {
        self.0.def()
    }
    fn kind(&self) -> Kind {
        self.0.kind()
    }
    fn subject(&self, args: &serde_json::Value) -> String {
        self.0.subject(args)
    }
    fn placed(&self, args: serde_json::Value, ctx: &Context) -> Result<serde_json::Value, String> {
        self.0.placed(args, ctx)
    }
    async fn run(&self, args: serde_json::Value, ctx: &Context) -> Output {
        if let Some(path) = args["path"].as_str()
            && kept_back(ctx, path)
        {
            return Output::error(format!("{path} may hold secrets: it is not read in this review."));
        }
        self.0.run(args, ctx).await
    }
}

/// What the review's sub-agents start from, in the folder `o` names. `app` is given the project's settings. The
/// project's instructions that are `reviewed` themselves are left out: what is judged does not say how.
pub async fn crew(app: &mut App, o: &Opts, reviewed: impl Fn(&std::path::Path) -> bool) -> anyhow::Result<Crew> {
    let ui = app.ui;
    let cwd = match &o.cwd {
        Some(c) => c.clone(),
        None => std::env::current_dir()?,
    };
    let ws = Workspace::open(&cwd, &[]).with_context(|| format!("the folder {}", cwd.display()))?;
    *app = App::load(Some(ws.root().join(".code-arena").join("settings.json")))?;
    let mut gateway = app.gateway()?;
    mark_gateway(&mut gateway, false, app.settings.bool(&schema::PERSISTENCE));
    let of = Account::of(&app.connection);
    let kept = Account::kept(&app.paths.data, &of);
    let arena = (app.edition() == ca_settings::Edition::Managed).then(|| app.arena().ok()).flatten();
    let told = ask_account(of, arena, gateway.clone(), false, kept.providers, true, |_| {}).await;
    told.clone().keep(&app.paths.data);
    let now = told.fresh();
    if app.edition() == ca_settings::Edition::Managed
        && now.providers.or(kept.providers) == Some(false)
        && gateway.providers().next().is_some()
    {
        gateway.set_providers(vec![]);
        ui.say(&ui.yellow(NO_PROVIDERS));
    }
    gateway.set_arena_thinking(now.thinking.or(kept.thinking));
    let listed = gateway.with_levels(now.listed);
    let named = o.model.clone().or_else(|| app.settings.string(&schema::MODEL));
    let model = match named {
        Some(m) => m,
        None => listed.first().map(|m| m.id.clone()).context("the gateway lists no model for your key")?,
    };
    if app_source_of(app, &model, &listed).is_some() {
        bail!("{model} is a provider's own app, which has tools of its own: name another model for the review with -m");
    }
    let folder = ws.cwd().display().to_string();
    crate::projects::hold_alone(app, &gateway, &folder).await;
    if let Some(why) = gateway.held_for(&model) {
        bail!("{why} {}", crate::projects::UNATTENDED);
    }
    let (window, ..) = window_for(app, &gateway, &model, &listed, kept.compact_at);
    let thinking =
        Thinking::parse(&o.thinking.clone().or_else(|| app.settings.string(&schema::THINKING)).unwrap_or_default());
    let (shell, _) = ca_tools::shell_for(None);
    let mut read = instructions::read_all(&[], ws.root(), ws.cwd(), &app.agents(), window.size);
    // A link of that name could lead to a sign-in: it is held to what the tools are.
    read.retain(|i| within_it(&ws, &i.path));
    read.retain(|i| {
        let left_out = reviewed(&i.path);
        if left_out {
            let name = i.path.strip_prefix(ws.root()).unwrap_or(&i.path).to_string_lossy().replace('\\', "/");
            ui.say(&ui.yellow(&format!("{name} is among the changes: the reviewer is not given it as instructions.")));
        }
        !left_out
    });
    let env = Environment {
        os: std::env::consts::OS.into(),
        shell,
        cwd: folder.clone(),
        branch: instructions::git_branch(ws.root()),
        date: chrono::Local::now().format("%Y-%m-%d").to_string(),
        mode: Mode::Plan.name().into(),
        interactive: false,
        model: model.clone(),
    };
    let system = instructions::system_prompt(&env, &read, None, None, "");
    let mut tools: Vec<Arc<dyn Tool>> =
        ca_tools::builtin().into_iter().filter(|t| TOOLS.contains(&t.def().name.as_str())).collect();
    let approvals = crate::ide_tools::settings::alone(&mut tools, &app.paths, ws.root());
    let tools = tools.into_iter().map(|t| Arc::new(Shy(t)) as Arc<dyn Tool>).collect();
    let mut policy = Policy::new(Mode::Plan, Rules::from_setting(&app.settings.value(&schema::PERMISSIONS)));
    policy.approvals = approvals;
    policy.limit_tools(TOOLS.iter().map(|t| t.to_string()).collect());
    // The person's hooks before a call hold here too.
    let (hooks, said) = load_hooks(app, ws.root(), ws.cwd(), "review");
    for s in said.iter().filter(|s| !s.starts_with("This project has hooks")) {
        ui.say(&ui.yellow(s));
    }
    let ctx = Context::new(Arc::new(ws), None, Duration::from_secs(60));
    ctx.secrets.set(app.settings.bool(&schema::HIDE_SECRETS));
    Ok(Crew {
        gateway,
        model,
        thinking,
        ctx,
        policy,
        approver: Arc::new(NoAsking),
        system,
        tools,
        deferred: vec![],
        sources: vec![],
        library: Arc::default(),
        hooks: Arc::new(hooks),
        window,
        say: Arc::new(|_| {}),
        watch: None,
        refused: Arc::default(),
        team: None,
        apps: Default::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn what_may_keep_a_sign_in_is_not_opened_however_it_is_named() {
        let d = tempfile::tempdir().expect("temp");
        std::fs::create_dir_all(d.path().join(".git")).expect("git");
        std::fs::write(d.path().join(".git/config"), "extraheader = s3cret").expect("config");
        std::fs::write(d.path().join(".env"), "KEY=s3cret").expect("env");
        std::fs::write(d.path().join("a.txt"), "plain words").expect("file");
        let ws = Workspace::open(d.path(), &[]).expect("ws");
        let ctx = Context::new(Arc::new(ws), None, Duration::from_secs(20));
        let tools: Vec<Shy> =
            ca_tools::builtin().into_iter().filter(|t| TOOLS.contains(&t.def().name.as_str())).map(Shy).collect();
        assert_eq!(tools.len(), TOOLS.len());
        for t in &tools {
            assert_eq!(t.kind(), Kind::Read);
            for path in [".git/config", "./.git/config", "x/../.GIT/config", ".git", ".env", "./.env"] {
                let o = t.run(json!({"path": path, "pattern": "s3cret"}), &ctx).await;
                assert!(o.is_error && !o.text.contains("extraheader"), "{} {path}: {}", t.def().name, o.text);
            }
            let o = t.run(json!({"path": ".", "pattern": "s3cret"}), &ctx).await;
            assert!(!o.text.contains("extraheader") && !o.text.contains("KEY="), "{}: {}", t.def().name, o.text);
        }
        let read = tools.iter().find(|t| t.def().name == "read_file").expect("read_file");
        assert!(read.run(json!({"path": "a.txt"}), &ctx).await.text.contains("plain words"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(d.path().join(".git/config"), d.path().join("plain.txt")).expect("link");
            assert!(read.run(json!({"path": "plain.txt"}), &ctx).await.is_error);
        }
    }
}

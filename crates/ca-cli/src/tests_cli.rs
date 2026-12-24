//! The project's tests from the command line: `code-arena tests --list` (from the code index; nothing runs), `tests
//! --run ID` and `tests --changed` (what to run for what the branch changed). With `--json` they are for programs: the
//! window's Tests view reads `--list` and `--run`, so what those print is a contract.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ca_settings::schema;
use ca_tools::Context;
use ca_tools::code_index::affected::{self, Changed, Checks};
use ca_tools::flaky::{ONE_RUN, Verdict, from_of, run, sayable};
use ca_tools::outline::failures::Failure;
use serde_json::{Value, json};

use crate::app::App;

/// `code-arena tests`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// The tests of the folder, from its code index; nothing runs.
    #[arg(long, group = "what")]
    pub list: bool,
    /// Runs one test: FILE::NAME, as --list gives it.
    #[arg(long, value_name = "ID", group = "what")]
    pub run: Option<String>,
    /// The tests that what the branch changed reaches (with what is not committed), and the commands that run them.
    #[arg(long, group = "what")]
    pub changed: bool,
    /// With --changed: compare with this commit or branch, not with where the branch left the default one.
    #[arg(long, value_name = "COMMIT", requires = "changed")]
    pub since: Option<String>,
    #[arg(long)]
    pub json: bool,
}

/// `verify.command` of a session, whose settings have the project's in them: what a trusted folder's own settings say of it, else what the person's do.
pub fn verify_command(app: &App, root: &Path) -> Option<String> {
    said(&app.settings, crate::ide_trust::trusted(&app.paths.data, root))
}

fn said(settings: &ca_settings::Settings, trusted: bool) -> Option<String> {
    let said = if trusted {
        settings.string(&schema::VERIFY_COMMAND)
    } else {
        settings.persons(&schema::VERIFY_COMMAND).as_str().map(str::to_string)
    };
    said.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// The folder Code Arena runs in (`-C`, or this one) as the tools see it: its commands run as the person's own do.
pub fn here(app: &App, cwd: Option<&Path>) -> anyhow::Result<Context> {
    let cwd: PathBuf = match cwd {
        Some(c) => c.to_path_buf(),
        None => std::env::current_dir()?,
    };
    let ws = ca_workspace::Workspace::open(&cwd, &[]).map_err(|e| anyhow::anyhow!("{}: {e}", cwd.display()))?;
    let shell = app.settings.string(&schema::SHELL).filter(|s| !s.is_empty());
    let mut ctx = Context::new(Arc::new(ws), shell, Duration::from_secs(600));
    ctx.index = Some(ca_tools::code_index::shared(ctx.workspace.root(), Some(&app.paths.data)));
    // A command of the program's own begins with the person's settings alone: the project's are read here.
    let root = ctx.workspace.root();
    let project = root.join(".code-arena").join("settings.json");
    let settings = ca_settings::Settings::load(&app.paths.settings_file(), Some(&project), app.settings.env().clone());
    ctx.verify = said(&settings, crate::ide_trust::trusted(&app.paths.data, root));
    Ok(ctx)
}

pub async fn command(app: &App, cwd: Option<&Path>, args: Args) -> anyhow::Result<i32> {
    let ctx = here(app, cwd)?;
    if args.list {
        let tests = tokio::task::spawn_blocking(move || list(&ctx)).await?;
        if args.json {
            println!("{}", list_json(&tests));
        } else {
            for t in &tests {
                println!("{}:{}  {}", t.file, t.line, t.name);
            }
            println!("{} tests in the code index (it goes by names, and runs nothing).", tests.len());
        }
        return Ok(0);
    }
    if let Some(id) = &args.run {
        let done = run_one(id, &ctx).await;
        if args.json {
            println!("{}", done.json(id));
        } else {
            println!("{}", done.output.trim_end());
            println!("{}", done.text(id));
        }
        return Ok(done.exit());
    }
    if args.changed {
        let changed = ca_tools::changes::of_branch(ctx.workspace.root(), args.since.as_deref())
            .await
            .map_err(|e| anyhow::anyhow!(e))?;
        let checks = tokio::task::spawn_blocking(move || for_changes(&ctx, &changed)).await?;
        println!("{}", if args.json { checks.json().to_string() } else { checks.text() });
        return Ok(0);
    }
    anyhow::bail!("Say what: tests --list, tests --run ID or tests --changed.")
}

fn list(ctx: &Context) -> Vec<affected::TestCase> {
    let Some(ix) = &ctx.index else { return vec![] };
    ix.sync(None);
    affected::list(ctx.workspace.root(), &ix.files())
}

fn list_json(tests: &[affected::TestCase]) -> Value {
    let all: Vec<Value> =
        tests.iter().map(|t| json!({"id": t.id, "file": t.file, "line": t.line, "name": t.name})).collect();
    json!({ "tests": all })
}

fn for_changes(ctx: &Context, changed: &[Changed]) -> Checks {
    let files = ctx.index.as_ref().map(|ix| {
        ix.sync(None);
        ix.files()
    });
    affected::checks(ctx.workspace.root(), &from_of(ctx), &files.unwrap_or_default(), changed, ctx.verify.as_deref())
}

/// How one test went.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Done {
    status: &'static str,
    message: String,
    file: String,
    line: usize,
    ms: u128,
    output: String,
}

impl Done {
    fn json(&self, id: &str) -> Value {
        json!({
            "id": id, "status": self.status, "message": self.message, "file": self.file, "line": self.line,
            "ms": self.ms as u64,
        })
    }

    fn text(&self, id: &str) -> String {
        let at = if self.status == "failed" && self.line > 0 {
            format!(" ({}:{})", self.file, self.line)
        } else {
            String::new()
        };
        let why = if self.message.is_empty() { String::new() } else { format!(": {}", self.message) };
        format!("{id} {}{why}{at} [{} ms]", self.status, self.ms)
    }

    /// 0 passed, 1 failed, 2 it could not be told, or its own mark left it out.
    fn exit(&self) -> i32 {
        match self.status {
            "passed" => 0,
            "failed" => 1,
            _ => 2,
        }
    }
}

async fn run_one(id: &str, ctx: &Context) -> Done {
    let (at, asked) = (ctx.clone(), id.to_string());
    // The test, where it is, and its command.
    let found = tokio::task::spawn_blocking(move || {
        let root = at.workspace.root();
        let files = at.index.as_ref().map(|ix| {
            ix.sync_if_older(Duration::from_secs(2));
            ix.files()
        });
        let files = files.unwrap_or_default();
        let (file, name) = affected::find(root, &files, &asked)?;
        sayable(&file)?;
        sayable(&name)?;
        let line = affected::list(root, &files).into_iter().find(|t| t.file == file && t.name == name).map(|t| t.line);
        let command = affected::command_of(root, &from_of(&at), &file, &name).ok_or_else(|| {
            format!("How one test of {file} is run is not known here: its project's test script takes no single test.")
        })?;
        let others = affected::tests_of(root, &files, &file);
        Ok::<_, String>((file, name, line.unwrap_or(0), command, files, others))
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()));
    let error =
        |message: String| Done { status: "error", message, file: String::new(), line: 0, ms: 0, output: String::new() };
    let (file, name, line, command, files, others) = match found {
        Ok(f) => f,
        Err(e) => return error(e),
    };
    let r = run(&command, ctx, ONE_RUN).await;
    let mut done =
        Done { file: file.clone(), line, ms: r.took.as_millis(), output: r.output.clone(), ..error(String::new()) };
    match r.verdict_of(&name, &others, true) {
        Verdict::Passed => done.status = "passed",
        Verdict::Skipped(how) => {
            done.status = "skipped";
            done.message = format!("it is {how}");
        }
        Verdict::Error(why) => done.message = format!("`{command}`: {why}"),
        Verdict::Failed(f) => {
            done.status = "failed";
            done.message.clone_from(&f.message);
            if f.line > 0 {
                let dir =
                    ca_tools::project_check::nearest(ctx.workspace.root(), &file).map(|p| p.dir).unwrap_or_default();
                (done.file, done.line) = (place(ctx, &files, &dir, &f), f.line);
            }
        }
    }
    done
}

/// A failure's file from the root: its runner names it whole, or from the project's folder.
fn place(ctx: &Context, files: &ca_tools::code_index::tools::Files, dir: &str, f: &Failure) -> String {
    let path = Path::new(&f.file);
    if path.is_absolute() {
        let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        return ca_workspace::name_below(ctx.workspace.root(), &real)
            .map_or_else(|| f.file.clone(), |n| n.replace('\\', "/"));
    }
    let named = affected::from_root(files, dir, &f.file);
    if files.contains_key(&named) {
        return named;
    }
    // Go and the JVM say the file's own name only.
    let ends = format!("/{}", f.file);
    let mut like = files.keys().filter(|k| k.ends_with(&ends));
    match (like.next(), like.next()) {
        (Some(one), None) => one.clone(),
        _ => named,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program of a test's own. A process of its own writes it: one this program had open could be held by a process
    /// another test is starting, and running it then fails with "Text file busy".
    fn program(path: &std::path::Path, text: &str) {
        if cfg!(windows) {
            return std::fs::write(path, text).expect("write");
        }
        let ok = std::process::Command::new("sh")
            .args(["-c", "printf %s \"$1\" > \"$2\" && chmod 755 \"$2\"", "sh", text])
            .arg(path)
            .status()
            .expect("sh");
        assert!(ok.success());
    }

    /// A Gradle project whose `gradlew` is a script of ours: `adds` passes, `takes` fails, and anything else is no test.
    fn folder() -> (tempfile::TempDir, Context) {
        let d = tempfile::tempdir().expect("temp");
        let write = |n: &str, t: &str| {
            let p = d.path().join(n);
            std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            std::fs::write(p, t).expect("write");
        };
        write("app/build.gradle", "");
        write("app/gradlew.bat", "");
        program(
            &d.path().join("app/gradlew"),
            "#!/bin/sh\ncase \"$*\" in\n*CartTest.adds*) echo ok;;\n*CartTest.takes*) echo 'CartTest > takes() FAILED'; echo '    java.lang.AssertionError: one too many at CartTest.java:7'; exit 1;;\n*) echo 'could not compile'; exit 1;;\nesac\n",
        );
        write("app/src/Cart.java", "class Cart {\n  void put() {\n  }\n}\n");
        write(
            "app/src/CartTest.java",
            "class CartTest {\n  @Test\n  void adds() {\n  }\n  @Test\n  void takes() {\n    new Cart().put();\n  }\n  @Test\n  void breaks() {\n  }\n}\n",
        );
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("workspace");
        let mut ctx = Context::new(Arc::new(ws), None, Duration::from_secs(60));
        ctx.index = Some(Arc::new(ca_tools::code_index::CodeIndex::new(ctx.workspace.root(), None)));
        (d, ctx)
    }

    #[test]
    fn the_list_is_the_contracts_shape_and_runs_nothing() {
        let (_d, ctx) = folder();
        let v = list_json(&list(&ctx));
        assert_eq!(
            v["tests"][0],
            json!({"id": "app/src/CartTest.java::CartTest::adds", "file": "app/src/CartTest.java", "line": 3, "name": "CartTest::adds"})
        );
        assert_eq!(v["tests"].as_array().map(Vec::len), Some(3));
    }

    #[tokio::test]
    async fn one_test_passes_fails_with_its_place_or_is_an_error() {
        let (_d, ctx) = folder();
        let id = |n: &str| format!("app/src/CartTest.java::CartTest::{n}");
        let r = run_one(&id("adds"), &ctx).await;
        assert_eq!((r.status, r.exit(), r.line), ("passed", 0, 3), "{r:?}");
        let r = run_one(&id("takes"), &ctx).await;
        assert_eq!((r.status, r.exit(), r.file.as_str(), r.line), ("failed", 1, "app/src/CartTest.java", 7), "{r:?}");
        assert!(r.message.contains("one too many"), "{}", r.message);
        let v = r.json(&id("takes"));
        let keys: Vec<&String> = v.as_object().expect("object").keys().collect();
        assert_eq!(keys.len(), 6, "{keys:?}");
        assert!(v["ms"].is_u64() && v["status"] == "failed");
        let r = run_one(&id("breaks"), &ctx).await;
        assert_eq!((r.status, r.exit()), ("error", 2), "{r:?}");
        assert!(r.message.contains("could not compile"), "{}", r.message);
        let r = run_one("nope", &ctx).await;
        assert_eq!(r.status, "error");
    }

    #[test]
    fn what_changed_is_told_its_tests_and_its_commands() {
        let (_d, ctx) = folder();
        let c = for_changes(&ctx, &[Changed::whole("app/src/Cart.java")]);
        assert_eq!(c.first.as_deref(), Some("cd app && ./gradlew test --tests CartTest"));
        assert_eq!(c.then.as_deref(), Some("cd app && ./gradlew test"));
        assert_eq!(c.json()["tests"][0]["file"], "app/src/CartTest.java");
    }

    #[test]
    fn a_projects_own_command_counts_only_in_a_trusted_folder() {
        let d = tempfile::tempdir().expect("temp");
        let (user, project) = (d.path().join("user.json"), d.path().join("project.json"));
        std::fs::write(&project, r#"{"verify.command": "make ci"}"#).expect("write");
        let load = |own: &str| {
            std::fs::write(&user, own).expect("write");
            ca_settings::Settings::load(&user, Some(&project), ca_settings::Env::default())
        };
        assert_eq!(said(&load("{}"), true).as_deref(), Some("make ci"));
        assert_eq!(said(&load("{}"), false), None);
        assert_eq!(said(&load(r#"{"verify.command": " make mine "}"#), false).as_deref(), Some("make mine"));
    }
}

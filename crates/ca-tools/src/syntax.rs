//! What is wrong in a file just written, by the language's own parser: `.json` by serde_json, `.py` by Python's
//! `ast.parse`, `.js`, `.mjs` and `.cjs` by `node --check`, `.go` by `gofmt -e`, `.rs` by `rustfmt` (what it cannot
//! parse, never style), and TypeScript by the project's own `typescript` package, which is the project's code: only in
//! a folder the person trusts, in the sandbox its commands have. A parser that is not installed, a file over 200 KB
//! or a check past two seconds says nothing. A file that did not parse before the edit is not reported, nor is JSON
//! that is allowed comments (a tsconfig, VS Code's settings).
//!
//! Measured: `rustfmt` and the `typescript` package (5.x, some 0.5 s to load) fit the two seconds; `gofmt` was not
//! there to be measured. A `typescript` of 7 has no parser a program can call, and says nothing.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncWriteExt;

use crate::Context;

/// What a check may take.
pub const LIMIT: Duration = Duration::from_secs(2);
/// A file bigger than this is not checked.
const BIGGEST: usize = 200 * 1024;
/// What is told of the problems, at most.
const LINES: usize = 10;
const CHARS: usize = 1200;

/// The programs that check, by what they check.
#[derive(Debug, Clone, Copy)]
pub struct Programs {
    pub python: &'static str,
    pub node: &'static str,
    pub gofmt: &'static str,
    pub rustfmt: &'static str,
}

pub const PROGRAMS: Programs = Programs { python: "python3", node: "node", gofmt: "gofmt", rustfmt: "rustfmt" };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Json,
    Python,
    /// `.js`: as a script, and as a module when that fails.
    Script,
    Module,
    CommonJs,
    Go,
    Rust,
    TypeScript,
}

fn kind_of(path: &Path) -> Option<Kind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        // JSON that tools read with comments in it.
        "json" if name.starts_with("tsconfig") || name.starts_with("jsconfig") || name.starts_with(".eslintrc") => {
            return None;
        }
        "json" if path.components().any(|c| c.as_os_str() == ".vscode") => return None,
        "json" => Kind::Json,
        "py" => Kind::Python,
        "js" => Kind::Script,
        "mjs" => Kind::Module,
        "cjs" => Kind::CommonJs,
        "go" => Kind::Go,
        "rs" => Kind::Rust,
        "ts" | "tsx" | "mts" | "cts" => Kind::TypeScript,
        _ => return None,
    })
}

const PYTHON: &str = "import ast, sys\ns = sys.stdin.buffer.read()\ntry:\n    ast.parse(s)\nexcept SyntaxError as e:\n    t = (e.text or '').strip()[:100]\n    print('line %s: %s%s' % (e.lineno, e.msg, ' (' + t + ')' if t else ''))\nexcept ValueError as e:\n    print(e)\n";

/// Given the project's package and the file's name: the package's own parser, on what comes in. One that has none (a
/// later version, a stand-in) says nothing.
const TYPESCRIPT: &str = "const ts=require(process.argv[1]);if(typeof ts.createSourceFile==='function'){const s=ts.createSourceFile(process.argv[2],require('fs').readFileSync(0,'utf8'),99,false);for(const d of (s.parseDiagnostics||[]).slice(0,20)){const p=s.getLineAndCharacterOfPosition(d.start),m=d.messageText;console.log('line '+(p.line+1)+', column '+(p.character+1)+': '+(typeof m==='string'?m:m.messageText))}}";

/// The `typescript` package a file's own project has: in the nearest `node_modules` over it, within `root`.
fn typescript_of(file: &Path, root: &Path) -> Option<PathBuf> {
    let within = file.ancestors().skip(1).take_while(|d| d.starts_with(root));
    within.map(|d| d.join("node_modules/typescript")).find(|p| p.join("package.json").is_file())
}

/// The edition of the crate a file is in, as its `Cargo.toml` says (the workspace's, where that names it): the
/// parser of another could refuse a word that is one here.
fn edition_of(file: &Path) -> &'static str {
    let said = file.ancestors().skip(1).filter_map(|d| std::fs::read_to_string(d.join("Cargo.toml")).ok()).take(4);
    for toml in said {
        for line in toml.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            if k.trim() == "edition" {
                let v = v.trim();
                if let Some(e) = ["2015", "2018", "2021", "2024"].into_iter().find(|e| v.contains(e)) {
                    return e;
                }
            }
        }
    }
    "2021"
}

/// `<standard input>:3:7: expected operand` as `line 3, column 7: expected operand`.
fn gofmt_words(said: &str) -> Vec<String> {
    let one = |l: &str| {
        let (_, rest) = l.split_once("<standard input>:")?;
        let mut parts = rest.splitn(3, ':');
        let (line, col, what) = (parts.next()?, parts.next()?, parts.next()?);
        Some(format!("line {line}, column {col}: {}", what.trim()))
    };
    said.lines().filter_map(one).collect()
}

/// `rustfmt`'s errors, each with the place its arrow names: `error: expected …` then ` --> <stdin>:2:11`. A file it
/// would only lay out another way has none.
fn rustfmt_words(said: &str) -> Vec<String> {
    let (mut out, mut what) = (Vec::new(), None);
    for l in said.lines() {
        if let Some(m) = l
            .strip_prefix("error: ")
            .or_else(|| l.strip_prefix("error[").and_then(|r| r.split_once(": ").map(|(_, m)| m)))
        {
            what = Some(m.trim());
        } else if let Some((_, at)) = l.split_once("--> <stdin>:")
            && let Some(m) = what.take()
            && let Some((line, col)) = at.trim().split_once(':')
        {
            out.push(format!("line {line}, column {col}: {m}"));
        }
    }
    out
}

/// Where a check of a file is made: what its programs are, and what of the project it may use.
#[derive(Debug, Clone, Default)]
struct Place {
    edition: &'static str,
    /// The program and its arguments that run the project's parser of TypeScript, and the folder it runs in.
    typescript: Option<(String, Vec<String>, PathBuf)>,
}

impl Place {
    /// `ctx`: the call's, where the person's word about the folder and the sandbox are known.
    fn of(kind: Kind, path: &Path, ctx: Option<&Context>, node: &str) -> Place {
        let mut place = Place { edition: "2021", typescript: None };
        match (kind, ctx) {
            (Kind::Rust, _) => place.edition = edition_of(path),
            (Kind::TypeScript, Some(ctx)) if ctx.diagnostics.as_ref().is_some_and(|d| d.trusted()) => {
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                if let Some(package) = typescript_of(path, ctx.workspace.root()) {
                    // Named as node takes a path on Windows.
                    let package = ca_workspace::plain(package);
                    let args = ["-e", TYPESCRIPT, &package.to_string_lossy(), &name].map(str::to_string);
                    let (program, args) = ctx.command(node, &args);
                    place.typescript = Some((program, args, ca_workspace::plain(ctx.workspace.cwd().to_path_buf())));
                }
            }
            _ => {}
        }
        place
    }
}

/// Runs `program` on `text` through its standard input, from a folder that is not the project's, within `limit`.
/// `None` when it is not there, does not answer in time, or fails with nothing to say.
async fn run(program: &str, args: &[&str], text: &str, limit: Duration) -> Option<(bool, String)> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args).current_dir(std::env::temp_dir());
    fed(cmd, text, limit).await
}

/// A program given `text`, and what it says.
async fn fed(mut cmd: tokio::process::Command, text: &str, limit: Duration) -> Option<(bool, String)> {
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let job = async {
        let mut child = cmd.spawn().ok()?;
        let mut stdin = child.stdin.take()?;
        let bytes = text.as_bytes().to_vec();
        // A parser may stop reading at the first mistake: the write that fails then is no failure.
        let feed = tokio::spawn(async move {
            let _ = stdin.write_all(&bytes).await;
        });
        let out = child.wait_with_output().await.ok()?;
        feed.abort();
        let mut said = String::from_utf8_lossy(&out.stdout).into_owned();
        said.push_str(&String::from_utf8_lossy(&out.stderr));
        Some((out.status.success(), said))
    };
    tokio::time::timeout(limit, job).await.ok().flatten()
}

fn node_words(said: &str) -> Vec<String> {
    let line = said.lines().next().and_then(|l| l.rsplit(':').next()).and_then(|n| n.trim().parse::<usize>().ok());
    let what = said.lines().find(|l| l.starts_with("SyntaxError")).unwrap_or("SyntaxError");
    vec![match line {
        Some(n) => format!("line {n}: {what}"),
        None => what.to_string(),
    }]
}

/// The problems `text` has as a file of this kind: none when it parses, or the check could not be made.
async fn check(kind: Kind, text: &str, programs: Programs, place: &Place, limit: Duration) -> Vec<String> {
    match kind {
        Kind::Json => match serde_json::from_str::<serde_json::Value>(text) {
            Err(e) if !text.trim().is_empty() => {
                let msg = e.to_string();
                let msg = msg.split(" at line ").next().unwrap_or(&msg);
                vec![format!("line {}, column {}: {msg}", e.line(), e.column())]
            }
            _ => vec![],
        },
        Kind::Python => match run(programs.python, &["-I", "-c", PYTHON], text, limit).await {
            Some((true, said)) => said.lines().map(str::to_string).collect(),
            _ => vec![],
        },
        Kind::Go => match run(programs.gofmt, &["-e"], text, limit).await {
            Some((false, said)) => gofmt_words(&said),
            _ => vec![],
        },
        Kind::Rust => match run(programs.rustfmt, &["--check", "--edition", place.edition], text, limit).await {
            Some((false, said)) => rustfmt_words(&said),
            _ => vec![],
        },
        Kind::TypeScript => {
            let Some((program, args, cwd)) = &place.typescript else { return vec![] };
            let mut cmd = tokio::process::Command::new(program);
            // The project's code: none of the keys Code Arena may hold.
            cmd.args(args).current_dir(cwd).env_clear().envs(crate::formatters::passed_env(std::env::vars_os()));
            match fed(cmd, text, limit).await {
                Some((true, said)) => said.lines().filter(|l| l.starts_with("line ")).map(str::to_string).collect(),
                _ => vec![],
            }
        }
        Kind::Script | Kind::CommonJs | Kind::Module => {
            // JSX in a .js file is not for node: it is not told.
            if kind == Kind::Script && (text.contains("</") || text.contains("/>")) {
                return vec![];
            }
            let first: &[&str] =
                if kind == Kind::Module { &["--input-type=module", "--check", "-"] } else { &["--check", "-"] };
            let Some((ok, said)) = run(programs.node, first, text, limit).await else { return vec![] };
            if ok || !said.contains("SyntaxError") {
                return vec![];
            }
            if kind == Kind::Script && (said.contains("import") || said.contains("export")) {
                match run(programs.node, &["--input-type=module", "--check", "-"], text, limit).await {
                    Some((true, _)) | None => return vec![],
                    Some((false, said)) => return node_words(&said),
                }
            }
            node_words(&said)
        }
    }
}

/// What is wrong in the file `path` now holding `after` (`before` is what it held, when it held something): its
/// problems as the result of the call that wrote it tells them, or `None`.
pub(crate) async fn problems_in(
    ctx: &Context,
    path: &Path,
    shown: &str,
    after: &str,
    before: Option<&str>,
    limit: Duration,
) -> Option<String> {
    found_in(Some(ctx), path, shown, after, before, PROGRAMS, limit).await
}

#[cfg(test)]
async fn problems_with(
    path: &Path,
    shown: &str,
    after: &str,
    before: Option<&str>,
    programs: Programs,
    limit: Duration,
) -> Option<String> {
    found_in(None, path, shown, after, before, programs, limit).await
}

async fn found_in(
    ctx: Option<&Context>,
    path: &Path,
    shown: &str,
    after: &str,
    before: Option<&str>,
    programs: Programs,
    limit: Duration,
) -> Option<String> {
    let kind = kind_of(path)?;
    if after.len() > BIGGEST {
        return None;
    }
    let until = tokio::time::Instant::now() + limit;
    let place = Place::of(kind, path, ctx, programs.node);
    let found = check(kind, after, programs, &place, limit).await;
    if found.is_empty() {
        return None;
    }
    if let Some(b) = before
        && b.len() <= BIGGEST
    {
        // Both looks share the limit. Where the second did not fit, whether the file was broken before is not known:
        // nothing is said, as the edit may be blamed for what it did not do.
        let left = until.saturating_duration_since(tokio::time::Instant::now());
        let was = check(kind, b, programs, &place, left).await;
        if !was.is_empty() || tokio::time::Instant::now() >= until {
            return None;
        }
    }
    Some(told(shown, &found))
}

/// The problems as a result tells them: at most ten lines and 1,200 characters.
pub fn told(shown: &str, problems: &[String]) -> String {
    let mut out = format!("Problems in {shown}:");
    for p in problems.iter().take(LINES) {
        let line: String = p.chars().take(300).collect();
        if out.len() + line.len() + 1 > CHARS {
            break;
        }
        out.push('\n');
        out.push_str(&line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn have(program: &str) -> bool {
        std::process::Command::new(program).arg("--version").output().is_ok()
    }

    async fn of(name: &str, after: &str, before: Option<&str>) -> Option<String> {
        // Longer than the limit a person waits: a slow runner (Windows on arm64) takes over two seconds to start node.
        problems_with(Path::new(name), name, after, before, PROGRAMS, Duration::from_secs(30)).await
    }

    #[tokio::test]
    async fn broken_json_is_told_with_its_line_and_valid_json_adds_nothing() {
        assert_eq!(of("a.json", "{\"a\": 1}\n", None).await, None);
        let said = of("a.json", "{\n  \"a\": 1,\n  \"b\": \n}\n", None).await.expect("problem");
        assert!(said.starts_with("Problems in a.json:\nline 4, column 1: "), "{said}");
        // Already broken before: not told. Comments are allowed where tools read them.
        assert_eq!(of("a.json", "{", Some("{{")).await, None);
        assert_eq!(of("tsconfig.json", "{ // c\n}", None).await, None);
        assert_eq!(of(".vscode/settings.json", "{ // c\n}", None).await, None);
        assert_eq!(of("a.txt", "{", None).await, None);
        assert_eq!(of("a.json", &"x".repeat(BIGGEST + 1), None).await, None, "too big");
    }

    #[tokio::test]
    async fn python_is_checked_without_leaving_a_cache_and_without_importing_the_project() {
        if !have("python3") {
            eprintln!("python3 is not here: skipped");
            return;
        }
        assert_eq!(of("a.py", "def f():\n    return 1\n", None).await, None);
        let said = of("a.py", "def f():\n    return (1\n\nx = 2\n", None).await.expect("problem");
        assert!(said.starts_with("Problems in a.py:\nline "), "{said}");
        assert_eq!(of("a.py", "def f(:\n", Some("def g(:\n")).await, None, "it was broken before");
        assert!(of("a.py", "def f(:\n", Some("def g():\n    pass\n")).await.is_some());
        // The folder the check runs in is not the project's: an ast.py there is not imported.
        let d = tempfile::tempdir().expect("temp");
        std::fs::write(d.path().join("ast.py"), "raise SystemExit('imported')\n").expect("write");
        let here = std::env::current_dir().expect("cwd");
        let said = problems_with(&d.path().join("a.py"), "a.py", "x = 1\n", None, PROGRAMS, LIMIT).await;
        assert_eq!(said, None);
        assert!(!here.join("__pycache__").exists() && !d.path().join("__pycache__").exists());
        // What a clean edit costs.
        let t = Instant::now();
        of("a.py", "def f():\n    return 1\n", None).await;
        println!("python check of a clean file: {:?}", t.elapsed());
        assert!(t.elapsed() < Duration::from_secs(1));
        let t = Instant::now();
        of("a.json", "{\"a\": [1, 2, 3]}\n", None).await;
        println!("json check of a clean file: {:?}", t.elapsed());
    }

    #[tokio::test]
    async fn javascript_is_checked_as_a_script_and_a_module() {
        if !have("node") {
            eprintln!("node is not here: skipped");
            return;
        }
        assert_eq!(of("a.js", "const a = 1;\nconsole.log(a);\n", None).await, None);
        assert_eq!(of("a.js", "import fs from 'fs';\nexport const a = 1;\n", None).await, None, "a module");
        assert_eq!(of("a.mjs", "await Promise.resolve(1);\n", None).await, None);
        assert_eq!(of("a.js", "const App = () => <div>hi</div>;\n", None).await, None, "JSX is not for node");
        let said = of("a.js", "const a = ;\n", None).await.expect("problem");
        assert!(said.starts_with("Problems in a.js:\nline 1: SyntaxError: "), "{said}");
        let said = of("a.js", "import x from 'y';\nconst a = ;\n", None).await.expect("problem");
        assert!(said.contains("line 2: SyntaxError"), "{said}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_checker_that_does_not_answer_is_cut_and_one_that_is_missing_says_nothing() {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(LIMIT, Duration::from_secs(2));
        let d = tempfile::tempdir().expect("temp");
        let slow = d.path().join("slow");
        std::fs::write(&slow, "#!/bin/sh\nsleep 30\n").expect("write");
        std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        let programs = Programs { python: leak(slow.display().to_string()), node: "no-such-node-here", ..PROGRAMS };
        let t = Instant::now();
        let said =
            problems_with(Path::new("a.py"), "a.py", "def f(:\n", None, programs, Duration::from_millis(300)).await;
        assert_eq!(said, None);
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        assert_eq!(problems_with(Path::new("a.js"), "a.js", "const a = ;", None, programs, LIMIT).await, None);
        // The look at the text before did not fit: the edit is not blamed.
        let late = d.path().join("late");
        std::fs::write(&late, "#!/bin/sh\nif grep -q was; then sleep 30; fi\necho 'line 1: bad'\n").expect("write");
        std::fs::set_permissions(&late, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let programs = Programs { python: leak(late.display().to_string()), ..programs };
        let of = |before| problems_with(Path::new("a.py"), "a.py", "now", before, programs, LIMIT);
        assert!(of(None).await.is_some());
        assert_eq!(of(Some("was")).await, None);
    }

    #[test]
    fn what_gofmt_and_rustfmt_say_is_read_and_a_matter_of_style_is_no_problem() {
        let go = "<standard input>:3:7: expected operand, found '}'\n<standard input>:5:1: expected 'EOF'\n";
        assert_eq!(
            gofmt_words(go),
            ["line 3, column 7: expected operand, found '}'", "line 5, column 1: expected 'EOF'"]
        );
        let rust = "error: expected expression, found `;`\n --> <stdin>:2:11\n  |\n2 |   let x = ;\n  |           ^ expected expression\n\n";
        assert_eq!(rustfmt_words(rust), ["line 2, column 11: expected expression, found `;`"]);
        assert!(rustfmt_words("Diff in <stdin>:1:\n-fn a(){}\n+fn a() {}\n").is_empty());
        assert!(gofmt_words("gofmt: something else\n").is_empty());
    }

    #[tokio::test]
    async fn rust_is_checked_by_rustfmt_with_the_crates_edition_and_never_for_style() {
        if !have("rustfmt") {
            eprintln!("rustfmt is not here: skipped");
            return;
        }
        assert_eq!(of("a.rs", "fn a(){let x=1;}\nmod gone;\n", None).await, None, "style, and a file not there");
        let t = Instant::now();
        let said = of("a.rs", "fn a() {\n    let x = ;\n}\n", None).await.expect("problem");
        println!("rustfmt check: {:?}", t.elapsed());
        assert!(said.starts_with("Problems in a.rs:\nline 2, column "), "{said}");
        assert_eq!(of("a.rs", "fn a( {", Some("fn b( {")).await, None, "it was broken before");
        // `async` is a name in the oldest edition.
        let d = tempfile::tempdir().expect("temp");
        std::fs::write(d.path().join("Cargo.toml"), "[package]\nedition = \"2015\"\n").expect("write");
        assert_eq!(edition_of(&d.path().join("src/a.rs")), "2015");
        std::fs::write(d.path().join("Cargo.toml"), "[package]\nedition.workspace = true\n").expect("write");
        assert_eq!(edition_of(&d.path().join("a.rs")), "2021");
    }

    #[tokio::test]
    async fn go_is_checked_by_gofmt() {
        if std::process::Command::new("gofmt").arg("-h").output().is_err() {
            eprintln!("gofmt is not here: skipped");
            return;
        }
        assert_eq!(of("a.go", "package a\nfunc  A(){}\n", None).await, None);
        let said = of("a.go", "package a\n\nfunc A() {\n\tx := \n}\n", None).await.expect("problem");
        assert!(said.starts_with("Problems in a.go:\nline "), "{said}");
    }

    /// Who says only whether the folder is trusted.
    #[derive(Debug)]
    struct Trusts(bool);

    #[async_trait::async_trait]
    impl crate::diagnostics::Diagnostics for Trusts {
        async fn after_write(&self, _path: &Path) -> Option<String> {
            None
        }
        fn trusted(&self) -> bool {
            self.0
        }
    }

    #[tokio::test]
    async fn typescript_is_checked_by_the_projects_own_package_in_a_trusted_folder_alone() {
        if !have("node") {
            eprintln!("node is not here: skipped");
            return;
        }
        let (d, mut ctx) = crate::testing::context();
        let package = d.path().join("node_modules/typescript");
        std::fs::create_dir_all(&package).expect("dir");
        std::fs::write(package.join("package.json"), r#"{"name": "typescript", "main": "index.js"}"#).expect("write");
        // A stand-in with the one function used: a text that holds `= ;` has a problem on its second line.
        let stub = "exports.createSourceFile=(n,t)=>({parseDiagnostics:t.includes('= ;')?[{start:0,messageText:{messageText:'Expression expected. '+n}}]:[],getLineAndCharacterOfPosition:()=>({line:1,character:9})});";
        std::fs::write(package.join("index.js"), stub).expect("write");
        let file = ctx.workspace.root().join("src/a.ts");
        let long = Duration::from_secs(30);
        let bad = "let a = 1;\nlet b = ;\n";
        for (who, told) in [(None, false), (Some(false), false), (Some(true), true)] {
            ctx.diagnostics = who.map(|t| std::sync::Arc::new(Trusts(t)) as _);
            let said = problems_in(&ctx, &file, "src/a.ts", bad, Some("let a = 1;\n"), long).await;
            let want = told.then_some("Problems in src/a.ts:\nline 2, column 10: Expression expected. a.ts");
            assert_eq!(said.as_deref(), want, "{who:?}");
        }
        assert_eq!(problems_in(&ctx, &file, "a.ts", "let a = 1;\n", None, long).await, None);
        assert_eq!(problems_in(&ctx, &file, "a.ts", bad, Some(bad), long).await, None, "it was broken before");
        // A package with no such function (7.0) says nothing, nor does a project without one.
        std::fs::write(package.join("index.js"), "exports.version='7.0.2';").expect("write");
        assert_eq!(problems_in(&ctx, &file, "a.ts", bad, None, long).await, None);
        std::fs::remove_dir_all(&package).expect("gone");
        assert_eq!(problems_in(&ctx, &file, "a.ts", bad, None, long).await, None);
    }

    #[test]
    fn the_told_problems_are_capped() {
        let many: Vec<String> = (1..=30).map(|i| format!("line {i}: bad")).collect();
        let said = told("f.py", &many);
        assert_eq!(said.lines().count(), 11);
        let long: Vec<String> = (1..=10).map(|i| format!("{i}{}", "x".repeat(299))).collect();
        assert!(told("f.py", &long).len() <= CHARS + 310);
        assert!(told("f.py", &long).lines().count() < 11);
    }
}

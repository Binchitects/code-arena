//! What is wrong in a file just written, by the language's own parser: `.json` by serde_json, `.py` by Python's
//! `ast.parse`, `.js`, `.mjs` and `.cjs` by `node --check`. A parser that is not installed, a file over 200 KB or a
//! check past two seconds says nothing. A file that did not parse before the edit is not reported, nor is JSON that
//! is allowed comments (a tsconfig, VS Code's settings).

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncWriteExt;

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
}

pub const PROGRAMS: Programs = Programs { python: "python3", node: "node" };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Json,
    Python,
    /// `.js`: as a script, and as a module when that fails.
    Script,
    Module,
    CommonJs,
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
        _ => return None,
    })
}

const PYTHON: &str = "import ast, sys\ns = sys.stdin.buffer.read()\ntry:\n    ast.parse(s)\nexcept SyntaxError as e:\n    t = (e.text or '').strip()[:100]\n    print('line %s: %s%s' % (e.lineno, e.msg, ' (' + t + ')' if t else ''))\nexcept ValueError as e:\n    print(e)\n";

/// Runs `program` on `text` through its standard input, from a folder that is not the project's, within `limit`.
/// `None` when it is not there, does not answer in time, or fails with nothing to say.
async fn run(program: &str, args: &[&str], text: &str, limit: Duration) -> Option<(bool, String)> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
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
async fn check(kind: Kind, text: &str, programs: Programs, limit: Duration) -> Vec<String> {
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
pub async fn problems(path: &Path, shown: &str, after: &str, before: Option<&str>) -> Option<String> {
    problems_with(path, shown, after, before, PROGRAMS, LIMIT).await
}

pub(crate) async fn problems_with(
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
    let found = check(kind, after, programs, limit).await;
    if found.is_empty() {
        return None;
    }
    if let Some(b) = before
        && b.len() <= BIGGEST
        && !check(kind, b, programs, limit).await.is_empty()
    {
        return None;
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
        let programs = Programs { python: leak(slow.display().to_string()), node: "no-such-node-here" };
        let t = Instant::now();
        let said =
            problems_with(Path::new("a.py"), "a.py", "def f(:\n", None, programs, Duration::from_millis(300)).await;
        assert_eq!(said, None);
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        assert_eq!(problems_with(Path::new("a.js"), "a.js", "const a = ;", None, programs, LIMIT).await, None);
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

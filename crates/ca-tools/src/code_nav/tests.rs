use std::sync::{Arc, Mutex};

use super::*;
use crate::code_index::CodeIndex;
use crate::testing::context;

/// A navigator that answers as told, and keeps what it was asked.
#[derive(Debug)]
struct Told {
    symbol: Result<Said<Found>, String>,
    problems: Result<Said<Vec<Problem>>, String>,
    asked: Mutex<Vec<(PathBuf, Option<usize>)>>,
}

#[async_trait::async_trait]
impl Navigator for Told {
    fn serves(&self, _file: &Path) -> bool {
        true
    }
    async fn symbol(
        &self,
        _about: About,
        file: &Path,
        _symbol: &str,
        near: Option<usize>,
    ) -> Result<Said<Found>, String> {
        self.asked.lock().expect("asked").push((file.to_path_buf(), near));
        self.symbol.clone()
    }
    async fn problems(&self, _file: Option<&Path>) -> Result<Said<Vec<Problem>>, String> {
        self.problems.clone()
    }
}

fn said<T>(got: T) -> Said<T> {
    Said { server: "fake".into(), busy: None, line: Some(2), note: None, got }
}

fn told(symbol: Result<Said<Found>, String>) -> Arc<Told> {
    Arc::new(Told { symbol, problems: Err("no language server runs".into()), asked: Mutex::default() })
}

/// A project of two files, its index in memory.
fn project() -> (tempfile::TempDir, Context, PathBuf) {
    let (dir, mut ctx) = context();
    std::fs::write(dir.path().join("car.py"), "import os\nclass Car:\n    def go(self):\n        pass\n").expect("w");
    std::fs::write(dir.path().join("use.py"), "from car import Car\nc = Car()\nCars = 1\nc.go()\n").expect("w");
    ctx.index = Some(Arc::new(CodeIndex::new(ctx.workspace.root(), None)));
    let root = ctx.workspace.root().to_path_buf();
    (dir, ctx, root)
}

async fn run(ctx: &Context, args: Value) -> Output {
    CodeNav.run(args, ctx).await
}

#[test]
fn a_symbol_is_found_as_a_whole_word_nearest_to_the_line_in_utf_16_units() {
    let text = "let foobar = 1;\nlet é😀 = foo; // foo\n\n\nfoo()\n";
    assert_eq!(locate(text, "foo", None), Some(Spot { line: 2, units: 10 }));
    assert_eq!(locate(text, "a::b.foo", Some(4)), Some(Spot { line: 5, units: 0 }));
    assert_eq!(locate(text, "foo()", Some(900)), Some(Spot { line: 5, units: 0 }));
    assert_eq!(locate(text, "fooba", Some(1)), None);
    assert_eq!((locate(text, "", None), locate(text, "::", None)), (None, None));
}

#[tokio::test]
async fn a_terminal_has_the_index_alone_and_the_answer_says_so() {
    let (_d, ctx, _) = project();
    let o = run(&ctx, json!({"action": "definition", "symbol": "Car.go"})).await;
    assert!(
        o.text.starts_with("From the code index, by name only (language servers answer only in Code Arena's window)"),
        "{}",
        o.text
    );
    assert!(o.text.contains("car.py:3-4  method Car.go"), "{}", o.text);
    let o = run(&ctx, json!({"action": "references", "symbol": "Car"})).await;
    assert!(o.text.contains("3 lines with the name Car") && o.text.contains("in 2 files"), "{}", o.text);
    assert!(o.text.contains("\nuse.py\n  1:17 from car import Car\n  2:5 c = Car()"), "{}", o.text);
    assert!(!o.text.contains("Cars"), "{}", o.text);
    let o = run(&ctx, json!({"action": "hover", "symbol": "Nothing"})).await;
    assert!(o.text.contains("No symbol named Nothing"), "{}", o.text);
    // Problems are never made up.
    let o = run(&ctx, json!({"action": "problems", "path": "car.py"})).await;
    assert!(o.is_error && o.text.contains("problems of car.py are not known"), "{}", o.text);
}

#[tokio::test]
async fn a_servers_answer_names_it_and_a_call_with_no_line_asks_where_the_symbol_is_declared() {
    let (_d, mut ctx, root) = project();
    let places = vec![
        Place { file: root.join("use.py"), line: 2, col: 5 },
        Place { file: root.join("car.py"), line: 2, col: 7 },
        Place { file: PathBuf::from("/usr/lib/other.py"), line: 9, col: 1 },
    ];
    let nav = told(Ok(Said { busy: Some("Indexing 45%".into()), ..said(Found::Places(places)) }));
    ctx.navigator = Some(nav.clone());
    let o = run(&ctx, json!({"action": "references", "symbol": "Car"})).await;
    assert_eq!(nav.asked.lock().expect("asked").pop(), Some((root.join("car.py"), Some(2))));
    // The file asked about first, each place with its line; one outside the workspace is only named.
    assert!(o.text.starts_with("fake on Car (car.py:2): 3 references.\ncar.py\n  2:7 class Car:\n"), "{}", o.text);
    assert!(o.text.contains("\nuse.py\n  2:5 c = Car()") && o.text.contains("other.py\n  9:1"), "{}", o.text);
    assert!(o.text.contains("still at work: Indexing 45%"), "{}", o.text);
    // A line given is where it is asked, in the file given.
    run(&ctx, json!({"action": "hover", "symbol": "Car", "path": "use.py", "line": 2})).await;
    assert_eq!(nav.asked.lock().expect("asked").pop(), Some((root.join("use.py"), Some(2))));
    // The index says that a server knows more.
    let o = crate::code_index::tools::CodeSymbol.run(json!({"name": "Car"}), &ctx).await;
    assert!(o.text.contains("code_nav"), "{}", o.text);
}

#[tokio::test]
async fn a_server_that_does_not_answer_or_finds_nothing_leaves_it_to_the_index_with_the_reason() {
    let (_d, mut ctx, _) = project();
    ctx.navigator = Some(told(Err("fake did not answer in 5 seconds".into())));
    let o = run(&ctx, json!({"action": "definition", "symbol": "Car", "path": "use.py", "line": 2})).await;
    assert!(o.text.contains("(fake did not answer in 5 seconds)") && o.text.contains("car.py:2-4"), "{}", o.text);
    ctx.navigator = Some(told(Ok(Said { busy: Some("Indexing".into()), ..said(Found::Places(vec![])) })));
    let o = run(&ctx, json!({"action": "definition", "symbol": "Car"})).await;
    assert!(o.text.contains("fake found nothing at car.py:2, and is still at work: Indexing"), "{}", o.text);
    assert!(o.text.contains("car.py:2-4"), "{}", o.text);
}

#[tokio::test]
async fn a_result_is_cut_to_a_share_of_the_window_and_counts_what_was_left_out() {
    let (_d, mut ctx, root) = project();
    let rows: String = (0..400).map(|i| format!("value_{i} = Car()  # {}\n", "x".repeat(300))).collect();
    std::fs::write(root.join("many.py"), rows).expect("w");
    let places: Vec<Place> = (1..=400).map(|line| Place { file: root.join("many.py"), line, col: 9 }).collect();
    ctx.navigator = Some(told(Ok(said(Found::Places(places)))));
    ctx.result_chars = 5_733;
    let o = run(&ctx, json!({"action": "references", "symbol": "Car"})).await;
    assert!(o.text.chars().count() < 5_733 / 2, "{}", o.text.chars().count());
    let given = o.text.lines().filter(|l| l.contains("value_")).count();
    assert!(given > 3 && o.text.contains("400 references"), "{}", o.text);
    assert!(o.text.contains(&format!("… {} more references in 1 file left out", 400 - given)), "{}", o.text);
    // A hover too.
    ctx.navigator = Some(told(Ok(said(Found::Words("a line of words\n".repeat(500))))));
    let o = run(&ctx, json!({"action": "hover", "symbol": "Car"})).await;
    assert!(o.text.chars().count() < 5_733 / 2 && o.text.contains("more lines left out"), "{}", o.text);
    // The index's own answer as well.
    ctx.navigator = None;
    let o = run(&ctx, json!({"action": "references", "symbol": "Car"})).await;
    assert!(o.text.chars().count() < 5_733 / 2 && o.text.contains("left out"), "{}", o.text);
}

#[tokio::test]
async fn problems_are_listed_errors_first_by_file() {
    let (_d, mut ctx, root) = project();
    let one = |file: &str, line, severity, message: &str| Problem {
        file: root.join(file),
        line,
        col: 1,
        severity,
        message: message.into(),
    };
    let got = vec![
        one("car.py", 1, Severity::Warning, "unused import"),
        one("use.py", 4, Severity::Error, "no such\n  method"),
    ];
    ctx.navigator =
        Some(Arc::new(Told { symbol: Err(String::new()), problems: Ok(said(got)), asked: Mutex::default() }));
    let o = run(&ctx, json!({"action": "problems"})).await;
    assert_eq!(
        o.text,
        "fake on the project: 1 error, 1 warning.\nuse.py\n  4:1 error: no such method\ncar.py\n  1:1 warning: unused import"
    );
    ctx.navigator =
        Some(Arc::new(Told { symbol: Err(String::new()), problems: Ok(said(vec![])), asked: Mutex::default() }));
    let o = run(&ctx, json!({"action": "problems", "path": "car.py"})).await;
    assert_eq!(o.text, "fake finds no errors or warnings in car.py.");
}

#[tokio::test]
async fn a_path_outside_the_workspace_a_secret_and_a_call_that_names_nothing_are_refused() {
    let (d, mut ctx, root) = project();
    let nav = told(Ok(said(Found::Places(vec![Place { file: root.join(".env"), line: 1, col: 1 }]))));
    ctx.navigator = Some(nav.clone());
    std::fs::write(root.join(".env"), "KEY=hidden\n").expect("w");
    let outside = tempfile::tempdir().expect("temp");
    std::fs::write(outside.path().join("x.py"), "Car\n").expect("w");
    for (path, why) in [
        (outside.path().join("x.py").display().to_string(), "outside the folders"),
        ("../x.py".to_string(), "outside the folders"),
        (".env".to_string(), "may hold secrets"),
        ("gone.py".to_string(), "is not a file"),
    ] {
        for action in ["references", "problems"] {
            let o = run(&ctx, json!({"action": action, "symbol": "Car", "path": path, "line": 1})).await;
            assert!(o.is_error && o.text.contains(why), "{path}: {}", o.text);
        }
    }
    assert!(nav.asked.lock().expect("asked").is_empty(), "no server was asked");
    // A place in such a file is named without its line.
    let o = run(&ctx, json!({"action": "definition", "symbol": "Car"})).await;
    assert!(o.text.contains(".env\n  1:1") && !o.text.contains("hidden"), "{}", o.text);
    for args in [
        json!({}),
        json!({"action": "rename", "symbol": "x"}),
        json!({"action": "hover"}),
        json!({"action": "hover", "symbol": "two words"}),
    ] {
        assert!(run(&ctx, args.clone()).await.is_error, "{args}");
    }
    drop(d);
}

#[tokio::test]
async fn what_a_checker_says_of_a_file_that_may_hold_secrets_is_not_passed_on() {
    let (_d, mut ctx, root) = project();
    std::fs::write(root.join(".env"), "KEY=hidden\n").expect("w");
    let bad = Problem {
        file: root.join(".env"),
        line: 1,
        col: 5,
        severity: Severity::Error,
        message: "unknown word 'hidden'".into(),
    };
    let nav = Told { symbol: Err(String::new()), problems: Ok(said(vec![bad])), asked: Mutex::default() };
    ctx.navigator = Some(Arc::new(nav));
    let o = run(&ctx, json!({"action": "problems"})).await;
    assert!(o.text.contains(".env\n  1:5 error: ") && !o.text.contains("hidden"), "{}", o.text);
}

#[tokio::test]
async fn what_a_server_says_twice_is_counted_once_and_a_long_line_is_not_cut_in_silence() {
    let (_d, mut ctx, root) = project();
    let place = |col| Place { file: root.join("use.py"), line: 2, col };
    ctx.navigator = Some(told(Ok(said(Found::Places(vec![place(5), place(9), place(5)])))));
    let o = run(&ctx, json!({"action": "references", "symbol": "Car"})).await;
    assert!(o.text.contains("2 references") && o.text.matches("c = Car()").count() == 2, "{}", o.text);
    // A type may be one line of any length. A place past every line is only named.
    ctx.result_chars = 6_000;
    ctx.navigator = Some(told(Ok(said(Found::Words("x".repeat(2_500))))));
    let o = run(&ctx, json!({"action": "hover", "symbol": "Car"})).await;
    assert!(o.text.contains("(500 more characters left out)"), "{}", o.text);
    let far = Place { file: root.join("use.py"), line: usize::MAX, col: usize::MAX };
    ctx.navigator = Some(told(Ok(said(Found::Places(vec![far])))));
    assert!(run(&ctx, json!({"action": "definition", "symbol": "Car"})).await.text.contains("1 definition"));
}

/// What the tool costs once it is loaded: it is not in the first request.
#[test]
fn its_definition_stays_small() {
    let bytes = serde_json::to_vec(&CodeNav.def().to_wire()).expect("json").len();
    assert!(bytes <= 850, "{bytes} B");
}

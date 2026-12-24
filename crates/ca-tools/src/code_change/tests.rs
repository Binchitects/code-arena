use std::sync::Arc;

use super::*;
use crate::code_index::CodeIndex;
use crate::code_nav::{About, Found, Navigator, Problem};
use crate::testing::context;

/// A server that offers the changes it was given, and keeps what it was told was written.
#[derive(Debug)]
struct Fake {
    edits: Result<Said<Edits>, No>,
    fixes: Vec<Fix>,
    wrote: Mutex<Vec<(PathBuf, Wrote)>>,
}

#[async_trait::async_trait]
impl Navigator for Fake {
    fn serves(&self, _file: &Path) -> bool {
        true
    }
    async fn symbol(&self, _: About, _: &Path, _: &str, _: Option<usize>) -> Result<Said<Found>, String> {
        Err("not asked".into())
    }
    async fn problems(&self, _: Option<&Path>) -> Result<Said<Vec<Problem>>, String> {
        Err("not asked".into())
    }
    fn changer(&self) -> Option<&dyn Changer> {
        Some(self)
    }
}

#[async_trait::async_trait]
impl Changer for Fake {
    async fn rename(&self, _: &Path, _: &str, _: Option<usize>, _: &str) -> Result<Said<Edits>, No> {
        self.edits.clone()
    }
    async fn rename_file(&self, _: &Path, _: &Path) -> Result<Said<Edits>, No> {
        self.edits.clone()
    }
    async fn fixes(&self, _: &Path, _: usize) -> Result<Said<Vec<Fix>>, No> {
        Ok(said(self.fixes.clone()))
    }
    fn wrote(&self, files: &[(PathBuf, Wrote)]) {
        self.wrote.lock().expect("wrote").extend_from_slice(files);
    }
}

fn said<T>(got: T) -> Said<T> {
    Said { server: "fake".into(), busy: None, line: None, note: None, got }
}

fn fake(edits: Result<Said<Edits>, No>) -> Arc<Fake> {
    Arc::new(Fake { edits, fixes: vec![], wrote: Mutex::default() })
}

fn piece(line: usize, from: usize, to: usize, new: &str) -> Piece {
    Piece { start: (line, from), end: (line, to), new: new.into() }
}

const CAR: &str = "class Car:\n    # go fast\n    def go(self):\n        return 'go'\n";
const USE: &str = "from car import Car\r\nCar().go()\r\n";

fn project() -> (tempfile::TempDir, Context, PathBuf) {
    let (dir, mut ctx) = context();
    std::fs::write(dir.path().join("car.py"), CAR).expect("w");
    std::fs::write(dir.path().join("use.py"), USE).expect("w");
    std::fs::write(dir.path().join("README.md"), "Call `go` to drive.\nLet it goat.\n").expect("w");
    ctx.index = Some(Arc::new(CodeIndex::new(ctx.workspace.root(), None)));
    let root = ctx.workspace.root().to_path_buf();
    (dir, ctx, root)
}

fn renamed(root: &Path) -> Edits {
    Edits {
        files: vec![
            (root.join("car.py"), vec![piece(2, 8, 10, "drive")]),
            (root.join("use.py"), vec![piece(1, 6, 8, "drive")]),
        ],
        moves: vec![],
    }
}

/// The call as the agent makes it: what it touches first, then the run.
async fn call(tool: &CodeChange, ctx: &Context, args: Value) -> (Vec<String>, Output) {
    let touched = tool.touches(&args, ctx).await.expect("worked out");
    let files = touched.iter().map(|t| format!("{}: {}", ctx.workspace.display(&t.path), t.what)).collect();
    (files, tool.run(args, ctx).await)
}

fn text(root: &Path, name: &str) -> String {
    std::fs::read_to_string(root.join(name)).expect("read")
}

fn rename() -> Value {
    json!({"action": "rename", "symbol": "Car.go", "to": "drive"})
}

#[test]
fn the_definition_is_small() {
    let bytes = serde_json::to_string(&CodeChange::default().def()).expect("json").len();
    assert!(bytes < 700, "{bytes} B");
}

#[tokio::test]
async fn a_rename_changes_every_file_keeps_its_line_endings_and_lists_what_is_left() {
    let (_d, mut ctx, root) = project();
    let server = fake(Ok(said(renamed(&root))));
    ctx.navigator = Some(server.clone());
    let (files, o) = call(&CodeChange::default(), &ctx, rename()).await;
    assert_eq!(files, ["car.py: 1 change", "use.py: 1 change"]);
    assert!(!o.is_error, "{}", o.text);
    assert!(
        o.text.starts_with("Renamed go to drive (fake): 2 changes in 2 files.\ncar.py: 1\nuse.py: 1"),
        "{}",
        o.text
    );
    assert_eq!(text(&root, "use.py"), "from car import Car\r\nCar().drive()\r\n");
    assert!(text(&root, "car.py").contains("def drive(self):"));
    // The comment, the string and the docs keep the old name: listed, those of no code first.
    let left = &o.text[o.text.find("still have").expect("left")..];
    assert!(o.text.contains("3 lines still have the name go"), "{}", o.text);
    assert!(left.contains("\nREADME.md:1 Call `go` to drive.\ncar.py:2 # go fast\ncar.py:4 return 'go'"), "{left}");
    assert!(!left.contains("goat"), "{left}");
    assert_eq!(o.wrote, [root.join("car.py"), root.join("use.py")]);
    assert_eq!(server.wrote.lock().expect("wrote").len(), 2);
    // A summary's list of changed files is made from this.
    assert_eq!(files_in(&rename(), &o.text), ["car.py", "use.py"]);
    assert!(files_in(&rename(), "Not done. car.py changed since. Nothing was changed.").is_empty());
}

#[tokio::test]
async fn the_lines_left_are_those_of_the_folders_the_tools_may_use() {
    let (dir, mut ctx) = context();
    std::fs::create_dir_all(dir.path().join(".git")).expect("dir");
    std::fs::create_dir_all(dir.path().join("part")).expect("dir");
    std::fs::write(dir.path().join("notes.md"), "go, said of another part\n").expect("w");
    std::fs::write(dir.path().join("part/car.py"), "def go(): pass\n").expect("w");
    std::fs::write(dir.path().join("part/README.md"), "go\n").expect("w");
    ctx.workspace = Arc::new(ca_workspace::Workspace::open(&dir.path().join("part"), &[]).expect("workspace"));
    let left = left_of(&ctx, &Left::Word("go".into()), &[]);
    assert!(left.starts_with("2 lines still have the name go") && left.contains("README.md:1 go"), "{left}");
    assert!(!left.contains("notes") && !left.contains("another part"), "{left}");
}

#[tokio::test]
async fn the_change_is_undone_with_the_turn() {
    let (_d, mut ctx, root) = project();
    ctx.navigator =
        Some(fake(Ok(said(Edits { moves: vec![(root.join("car.py"), root.join("lib/auto.py"))], ..renamed(&root) }))));
    ctx.checkpoints.begin(1);
    ctx.owner = crate::Owner::Session(Some(1));
    let (_, o) = call(&CodeChange::default(), &ctx, rename()).await;
    assert!(!o.is_error, "{}", o.text);
    assert!(!root.join("car.py").exists() && text(&root, "lib/auto.py").contains("drive"));
    ctx.checkpoints.rewind(1);
    assert_eq!((text(&root, "car.py").as_str(), text(&root, "use.py").as_str()), (CAR, USE));
    assert!(!root.join("lib/auto.py").exists());
}

#[tokio::test]
async fn one_file_that_may_not_be_changed_refuses_the_whole() {
    let (_d, mut ctx, root) = project();
    let other = tempfile::tempdir().expect("temp");
    std::fs::write(other.path().join("x.py"), "go()\n").expect("w");
    std::fs::create_dir_all(root.join(".git/hooks")).expect("dir");
    std::fs::write(root.join(".git/hooks/pre-commit"), "go()\n").expect("w");
    std::fs::write(root.join(".env"), "go()\n").expect("w");
    for (bad, why) in [
        (other.path().join("x.py"), "outside the folders"),
        (root.join(".git/hooks/pre-commit"), "git's own folder"),
        (root.join(".env"), "may hold secrets"),
        (root.join("gone.py"), "gone.py"),
    ] {
        let mut e = renamed(&root);
        e.files.push((bad, vec![piece(0, 0, 2, "drive")]));
        ctx.navigator = Some(fake(Ok(said(e))));
        let (files, o) = call(&CodeChange::default(), &ctx, rename()).await;
        assert!(files.is_empty() && o.is_error && o.text.contains(why), "{why}: {}", o.text);
        assert!(o.text.ends_with("Nothing was changed."), "{}", o.text);
    }
    assert_eq!((text(&root, "car.py").as_str(), text(&root, "use.py").as_str()), (CAR, USE));
}

#[tokio::test]
async fn a_text_the_server_does_not_have_and_one_still_indexing_are_refused() {
    let (_d, mut ctx, root) = project();
    // The places are those of an older text.
    let stale = Edits { files: vec![(root.join("car.py"), vec![piece(0, 0, 2, "drive")])], moves: vec![] };
    ctx.navigator = Some(fake(Ok(said(stale))));
    let (_, o) = call(&CodeChange::default(), &ctx, rename()).await;
    assert!(o.is_error && o.text.contains("another version"), "{}", o.text);
    ctx.navigator = Some(fake(Ok(Said { busy: Some("Indexing 45%".into()), ..said(renamed(&root)) })));
    let (_, o) = call(&CodeChange::default(), &ctx, rename()).await;
    assert!(o.is_error && o.text.contains("still at work (Indexing 45%)"), "{}", o.text);
    ctx.navigator = Some(fake(Err(No::Change("fake cannot rename what stands at line 3".into()))));
    let (_, o) = call(&CodeChange::default(), &ctx, rename()).await;
    assert!(o.is_error && o.text.starts_with("fake cannot rename"), "{}", o.text);
    assert_eq!(text(&root, "car.py"), CAR);
}

#[tokio::test]
async fn a_file_that_changes_while_the_question_waits_refuses_the_whole_and_a_run_nobody_looked_at_too() {
    let (_d, mut ctx, root) = project();
    ctx.navigator = Some(fake(Ok(said(renamed(&root)))));
    let tool = CodeChange::default();
    assert_eq!(tool.touches(&rename(), &ctx).await.map(|t| t.len()), Some(2));
    std::fs::write(root.join("use.py"), "other\n").expect("w");
    let o = tool.run(rename(), &ctx).await;
    assert!(o.is_error && o.text.contains("use.py changed since"), "{}", o.text);
    assert_eq!(text(&root, "car.py"), CAR);
    // The plan is spent.
    let o = tool.run(rename(), &ctx).await;
    assert!(o.is_error && o.text.contains("not looked at first"), "{}", o.text);
}

#[tokio::test]
async fn with_no_server_a_rename_by_name_is_listed_first_and_done_when_confirmed() {
    let (_d, ctx, root) = project();
    let tool = CodeChange::default();
    let mut sure = rename();
    sure["confirm"] = json!(true);
    // Confirmed before anything was listed: it is listed, not done.
    let (files, o) = call(&tool, &ctx, sure.clone()).await;
    assert!(files.is_empty() && !o.is_error, "{}", o.text);
    assert!(o.text.starts_with("Nothing was changed yet: no language server runs here. By name only"), "{}", o.text);
    assert!(o.text.contains("4 whole words go in 2 files would become drive"), "{}", o.text);
    assert!(o.text.contains("car.py:2 # go fast") && o.text.contains("use.py:2 Car().go()"), "{}", o.text);
    assert_eq!(text(&root, "car.py"), CAR);
    // A file that changed since is another change: listed again.
    std::fs::write(root.join("use.py"), "from car import Car\nCar().go()\n").expect("w");
    let (files, _) = call(&tool, &ctx, sure.clone()).await;
    assert!(files.is_empty());
    let (files, o) = call(&tool, &ctx, sure).await;
    assert_eq!(files, ["car.py: 3 changes", "use.py: 1 change"]);
    assert!(o.text.starts_with("Renamed go to drive, by name only (the code index)"), "{}", o.text);
    assert!(o.text.contains("1 line still has the name go") && o.text.contains("README.md:1"), "{}", o.text);
    assert_eq!(text(&root, "use.py"), "from car import Car\nCar().drive()\n");
}

#[tokio::test]
async fn a_file_moves_with_its_imports_and_without_a_server_only_when_confirmed() {
    let (_d, mut ctx, root) = project();
    let imports = Edits { files: vec![(root.join("use.py"), vec![piece(0, 5, 8, "auto")])], moves: vec![] };
    ctx.navigator = Some(fake(Ok(said(imports))));
    let args = json!({"action": "rename_file", "path": "car.py", "to": "auto.py"});
    let (files, o) = call(&CodeChange::default(), &ctx, args.clone()).await;
    assert_eq!(files_in(&args, &o.text), ["auto.py", "use.py"]);
    assert_eq!(files, ["use.py: 1 change", "car.py: moves to auto.py", "auto.py: new"]);
    assert!(o.text.starts_with("Moved car.py to auto.py (fake): 1 change in 1 file."), "{}", o.text);
    assert_eq!((text(&root, "auto.py").as_str(), root.join("car.py").exists()), (CAR, false));
    assert!(text(&root, "use.py").starts_with("from auto import Car"));

    ctx.navigator = None;
    let tool = CodeChange::default();
    let back = json!({"action": "rename_file", "path": "auto.py", "to": "sub/"});
    std::fs::create_dir(root.join("sub")).expect("dir");
    let (files, o) = call(&tool, &ctx, back.clone()).await;
    assert!(files.is_empty() && o.text.contains("no import would be put right"), "{}", o.text);
    assert!(o.text.contains("use.py:1 from auto import Car"), "{}", o.text);
    let mut sure = back;
    sure["confirm"] = json!(true);
    let (_, o) = call(&tool, &ctx, sure.clone()).await;
    assert!(!o.is_error && root.join("sub/auto.py").exists(), "{}", o.text);
    // A place that is taken is refused.
    std::fs::write(root.join("auto.py"), "x = 1\n").expect("w");
    let (_, o) = call(&tool, &ctx, sure).await;
    assert!(o.is_error && o.text.contains("is there already"), "{}", o.text);
}

#[tokio::test]
async fn what_a_change_would_do_holds_each_files_text_before_and_after_and_a_moved_one_says_where_it_goes_once() {
    let (_d, mut ctx, root) = project();
    std::fs::write(root.join("plain.py"), "x = 1\n").expect("w");
    // car.py moves with an edit of its own, plain.py as it is.
    let files =
        vec![(root.join("car.py"), vec![piece(0, 6, 9, "Auto")]), (root.join("use.py"), vec![piece(0, 5, 8, "auto")])];
    let moves = vec![(root.join("plain.py"), root.join("bare.py"))];
    ctx.navigator = Some(fake(Ok(said(Edits { files, moves }))));
    let args = json!({"action": "rename_file", "path": "car.py", "to": "auto.py"});
    let tool = CodeChange::default();
    let touched = tool.touches(&args, &ctx).await.expect("worked out");
    let of = |name: &str| touched.iter().filter(|t| t.path == root.join(name)).collect::<Vec<_>>();
    let texts = |t: &Touched| t.texts().map(|(b, a)| (b.to_string(), a.to_string()));
    assert_eq!(texts(of("use.py")[0]), Some((USE.into(), USE.replace("from car", "from auto"))));
    assert_eq!(texts(of("car.py")[0]), Some((CAR.into(), CAR.replace("class Car", "class Auto"))));
    // Named for its edit and for its move, it says its new place once; so does one that only moves.
    let to = |name: &str| of(name).iter().map(|t| t.to.clone()).collect::<Vec<_>>();
    assert_eq!(to("car.py"), [Some(root.join("auto.py")), None]);
    assert_eq!(to("plain.py"), [Some(root.join("bare.py"))]);
    assert!(texts(of("plain.py")[0]).is_none() && to("auto.py") == [None], "nothing is read for a move");

    let o = tool.run(args, &ctx).await;
    assert!(!o.is_error, "{}", o.text);
    assert_eq!(o.wrote.len(), 5, "{:?}", o.wrote);
    assert_eq!(only_moved(&o.wrote), [&root.join("bare.py")], "auto.py was edited too");
}

#[tokio::test]
async fn a_fix_is_done_when_there_is_one_to_take_and_listed_otherwise() {
    let (_d, mut ctx, root) = project();
    let fix = |title: &str, preferred: bool, new: &str| Fix {
        title: title.into(),
        preferred,
        edits: Ok(Edits { files: vec![(root.join("car.py"), vec![piece(0, 0, 0, new)])], moves: vec![] }),
    };
    let server = |fixes: Vec<Fix>| {
        Some(Arc::new(Fake { edits: Ok(said(Edits::default())), fixes, wrote: Mutex::default() }) as _)
    };
    let two = vec![fix("Import os", false, "import os\n"), fix("Import os from lib", false, "from lib import os\n")];
    ctx.navigator = server(two.clone());
    let mut args = json!({"action": "fix", "path": "car.py", "line": 1});
    let (files, o) = call(&CodeChange::default(), &ctx, args.clone()).await;
    assert!(files.is_empty() && !o.is_error, "{}", o.text);
    assert!(o.text.contains("offers 2 fixes for car.py:1") && o.text.contains("- Import os from lib"), "{}", o.text);
    // The whole title goes before a part of one.
    args["title"] = json!("import OS");
    let (files, o) = call(&CodeChange::default(), &ctx, args.clone()).await;
    assert!(o.text.starts_with("Fixed car.py:1: Import os (fake): 1 change in 1 file."), "{}", o.text);
    assert_eq!(files, ["car.py: 1 change: Import os"], "the question says which fix it is");
    assert!(text(&root, "car.py").starts_with("import os\nclass Car"));
    // The one the server prefers is taken unasked for; one that is a command is said to be.
    let command = Fix { title: "Run it".into(), preferred: true, edits: Err("it is a command".into()) };
    ctx.navigator = server(vec![two[0].clone(), command]);
    let (_, o) = call(&CodeChange::default(), &ctx, json!({"action": "fix", "path": "car.py", "line": 1})).await;
    assert!(o.is_error && o.text.contains("\"Run it\": it is a command"), "{}", o.text);
    ctx.navigator = server(vec![]);
    let (_, o) = call(&CodeChange::default(), &ctx, json!({"action": "fix", "path": "car.py", "line": 1})).await;
    assert!(!o.is_error && o.text.contains("offers no fix"), "{}", o.text);
    ctx.navigator = None;
    let (_, o) = call(&CodeChange::default(), &ctx, json!({"action": "fix", "path": "car.py", "line": 1})).await;
    assert!(o.is_error && o.text.contains("Use edit_file"), "{}", o.text);
}

#[test]
fn pieces_are_put_in_by_utf_16_units_and_overlapping_ones_are_refused() {
    let t = "a😀b go\r\nx";
    assert_eq!(text_of(t, &[piece(0, 5, 7, "run\nit")], Some("go")).as_deref(), Ok("a😀b run\r\nit\r\nx"));
    assert_eq!(text_of(t, &[piece(1, 1, 1, "!"), piece(0, 0, 0, "<")], None).as_deref(), Ok("<a😀b go\r\nx!"));
    assert!(replaced(t, &[piece(0, 2, 3, "")], None).is_err(), "between the halves of a character");
    assert!(replaced(t, &[piece(0, 0, 3, ""), piece(0, 1, 4, "")], None).expect_err("overlap").contains("overlap"));
    assert!(replaced(t, &[piece(9, 0, 0, "")], None).is_err());
    // Two alike put in at one place are two; one replacement said twice is one.
    assert_eq!(text_of("x", &[piece(0, 0, 0, "("), piece(0, 0, 0, "(")], None).as_deref(), Ok("((x"));
    assert_eq!(text_of("go", &[piece(0, 0, 2, "run"), piece(0, 0, 2, "run")], Some("go")).as_deref(), Ok("run"));
    // Off by one, as of a server that counts a mark at the file's start: the name is near, and is not cut.
    assert!(replaced("go fast", &[piece(0, 1, 3, "run")], Some("go")).expect_err("cut").contains("another version"));
    assert!(replaced("go fast", &[piece(0, 0, 1, "run")], Some("go")).is_err());
    // A field written short is given its name before it, and one written long loses it.
    assert_eq!(text_of("C { go }", &[piece(0, 4, 4, "run: ")], Some("go")).as_deref(), Ok("C { run: go }"));
    assert_eq!(text_of("C { run: go }", &[piece(0, 4, 9, "")], Some("go")).as_deref(), Ok("C { go }"));
    assert_eq!(words_on("go(go, goat, ago) go", "go"), [0, 3, 18]);
    assert_eq!(words_on("égo go", "go"), [5]);
    assert!(is_name("naïve_2") && !is_name("2a") && !is_name("a b") && !is_name(""));
}

fn text_of(text: &str, pieces: &[Piece], word: Option<&str>) -> Result<String, String> {
    replaced(text, pieces, word).map(|(text, _)| text)
}

#[tokio::test]
async fn an_edit_by_line_number_follows_the_lines_through_a_change() {
    let (_d, mut ctx, root) = project();
    ctx.line_edits = true;
    let read = crate::ReadFile.run(json!({"path": "car.py"}), &ctx).await;
    let tag: String = read.text.rsplit("tag ").next().expect("a tag").chars().take(4).collect();
    let mut change = renamed(&root);
    change.files[0].1.push(piece(0, 0, 0, "import os\n\n"));
    let fixes = vec![Fix { title: "Import os".into(), preferred: true, edits: Ok(change) }];
    ctx.navigator = Some(Arc::new(Fake { edits: Ok(said(Edits::default())), fixes, wrote: Mutex::default() }));
    let (_, o) = call(&CodeChange::default(), &ctx, json!({"action": "fix", "path": "car.py", "line": 1})).await;
    assert!(!o.is_error, "{}", o.text);
    // Line 4 of what was read is line 6 now, and nobody else changed the file.
    let edit = |at: &str, first: &str| json!({"path": "car.py", "tag": tag, "edits": [{"at": at, "first": first, "new_string": "        return 1"}]});
    let o = crate::LineEdit.run(edit("4", "return 'go'"), &ctx).await;
    assert!(!o.is_error && !o.text.contains("someone else"), "{}", o.text);
    assert!(text(&root, "car.py").ends_with("    def drive(self):\n        return 1\n"));
    let o = crate::LineEdit.run(edit("3", "def go(self):"), &ctx).await;
    assert!(o.is_error, "the renamed line is not the one that was read: {}", o.text);
}

/// A plan of one file as it is now, to become `after`.
fn planned(path: &Path, after: &str) -> Planned {
    let was = std::fs::read(path).expect("read");
    let before = String::from_utf8(was.clone()).expect("text").into();
    let shown = path.file_name().expect("name").to_string_lossy().into_owned();
    let (real, after) = (path.to_path_buf(), after.into());
    Planned { real, shown, was, before, after, moved: vec![], enc: Encoding::Utf8, pieces: 1 }
}

#[tokio::test]
async fn what_someone_writes_while_the_files_are_written_is_not_written_over() {
    let (_d, ctx, root) = project();
    let (car, user) = (root.join("car.py"), root.join("use.py"));
    // The third is of a text the first, which came before it, has changed by then: as if someone had.
    let files = vec![planned(&car, "one\n"), planned(&user, "two\n"), planned(&car, "three\n")];
    let plan = Plan { files, ..Plan::default() };
    let why = write(&ctx, &plan).await.expect_err("changed meanwhile");
    assert!(why.contains("car.py: it changed while the others were written"), "{why}");
    assert!(why.ends_with("were put back."), "{why}");
    assert_eq!((text(&root, "car.py").as_str(), text(&root, "use.py").as_str()), (CAR, USE));

    // Nor is it when what was written is put back.
    let f = planned(&car, "after\n");
    std::fs::write(&car, "someone's\n").expect("w");
    assert!(put_back(&f).is_err());
    assert_eq!(text(&root, "car.py"), "someone's\n");
    std::fs::write(&car, "after\n").expect("w");
    put_back(&f).expect("back");
    assert_eq!(text(&root, "car.py"), CAR);
}

#[tokio::test]
async fn a_file_is_never_moved_over_another() {
    let (_d, mut ctx, root) = project();
    let there = |n: &str| root.join(n);
    // The server would have two at one place: the second would be put over the first.
    let moves = vec![(there("car.py"), there("one.py")), (there("use.py"), there("one.py"))];
    ctx.navigator = Some(fake(Ok(said(Edits { files: vec![], moves: moves.clone() }))));
    let (files, o) = call(&CodeChange::default(), &ctx, rename()).await;
    assert!(files.is_empty() && o.is_error && o.text.contains("another file there too"), "{}", o.text);
    assert_eq!((text(&root, "car.py").as_str(), text(&root, "use.py").as_str()), (CAR, USE));

    // One that is there only once the change is under way: that one stays, and what was moved goes back.
    ctx.checkpoints.begin(1);
    ctx.owner = crate::Owner::Session(Some(1));
    let why = write(&ctx, &Plan { moves, ..Plan::default() }).await.expect_err("taken");
    assert!(why.contains("something is at its new place by now"), "{why}");
    assert_eq!((text(&root, "car.py").as_str(), text(&root, "use.py").as_str()), (CAR, USE));
    assert!(!there("one.py").exists());
}

#[tokio::test]
async fn a_change_worked_out_for_one_agent_is_not_made_by_anothers_call_of_the_same_words() {
    let (_d, mut ctx, root) = project();
    let tool = CodeChange::default();
    ctx.navigator = Some(fake(Ok(said(Edits { files: vec![renamed(&root).files.remove(0)], moves: vec![] }))));
    assert_eq!(tool.touches(&rename(), &ctx).await.map(|t| t.len()), Some(1));
    let mut other = ctx.clone();
    other.owner = crate::Owner::Apart("task 1".into());
    other.navigator = Some(fake(Ok(said(renamed(&root)))));
    assert_eq!(tool.touches(&rename(), &other).await.map(|t| t.len()), Some(2));
    // The first was asked about one file, and changes that one.
    let o = tool.run(rename(), &ctx).await;
    assert!(o.text.contains("1 change in 1 file."), "{}", o.text);
    assert_eq!(text(&root, "use.py"), USE);
}

#[test]
fn many_places_in_a_long_file_are_found_in_a_moment() {
    let lines = 60_000;
    let text = "let go = 1; // a line of some length\n".repeat(lines);
    let pieces: Vec<Piece> = (0..lines).map(|n| piece(n, 4, 6, "run")).collect();
    let t = Instant::now();
    let after = text_of(&text, &pieces, Some("go")).expect("replaced");
    assert_eq!(after, text.replace("go", "run"));
    assert!(t.elapsed() < Duration::from_secs(20), "{:?}", t.elapsed());
}

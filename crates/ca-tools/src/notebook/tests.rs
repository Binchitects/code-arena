use super::*;
use crate::testing::context;
use crate::{EditFile, ReadFile, WriteFile};

/// A notebook as Python's `json.dumps` writes it, with this indent: three cells, the second with outputs.
fn python(indent: &str, eol: &str, ids: bool, top_end: &str) -> String {
    let id = |s: &str| if ids { format!("@3\"id\": \"{s}\",\n") } else { String::new() };
    let minor = if ids { 5 } else { 4 };
    let text = format!(
        "{{\n@1\"cells\": [\n@2{{\n@3\"attachments\": {{\n@4\"a.png\": {{\n@5\"image/png\": \"iVBOR\"\n@4}}\n@3}},\n@3\"cell_type\": \"markdown\",\n{}@3\"metadata\": {{}},\n@3\"source\": [\n@4\"# Título\\n\",\n@4\"\\u00e9 \\\"cells\\\": [\"\n@3]\n@2}},\n@2{{\n@3\"cell_type\": \"code\",\n@3\"execution_count\": 7,\n{}@3\"metadata\": {{\n@4\"score\": NaN\n@3}},\n@3\"outputs\": [\n@4{{\n@5\"name\": \"stdout\",\n@5\"output_type\": \"stream\",\n@5\"text\": [\n@6\"hi\\n\"\n@5]\n@4}}\n@3],\n@3\"source\": [\n@4\"x = 1\\n\",\n@4\"print('hi', x)\"\n@3]\n@2}},\n@2{{\n@3\"cell_type\": \"raw\",\n{}@3\"metadata\": {{}},\n@3\"source\": []\n@2}}\n@1],\n@1\"metadata\": {{\n@2\"kernelspec\": {{\n@3\"language\": \"python\"\n@2}},\n@2\"widgets\": {{\n@3\"cells\": [\n@4-Infinity\n@3]\n@2}}\n@1}},\n@1\"nbformat\": 4,\n@1\"nbformat_minor\": {minor}\n}}{top_end}",
        id("aa"),
        id("bb"),
        id("cc")
    );
    let mut out = text;
    for n in (1..=6).rev() {
        out = out.replace(&format!("@{n}"), &indent.repeat(n));
    }
    out.replace('\n', eol)
}

/// One line, as `json.dumps` with no indent.
const LINE: &str = r#"{"cells": [{"cell_type": "code", "execution_count": 1, "metadata": {}, "outputs": [], "source": "a = NaN"}, {"cell_type": "markdown", "metadata": {}, "source": ["two"]}], "metadata": {}, "nbformat": 4, "nbformat_minor": 4}"#;
const TIGHT: &str = r#"{"nbformat":4,"nbformat_minor":5,"metadata":{},"cells":[{"id":"z","cell_type":"code","source":["one"],"metadata":{},"outputs":[],"execution_count":null}]}"#;

fn files() -> Vec<String> {
    let mut all = vec![LINE.to_string(), TIGHT.to_string()];
    for indent in [" ", "  ", "    ", "\t"] {
        for eol in ["\n", "\r\n"] {
            for ids in [true, false] {
                all.push(python(indent, eol, ids, eol));
            }
        }
    }
    all.push(python(" ", "\n", true, ""));
    all
}

fn done(text: &str, args: Value) -> String {
    let m = work(text, &args, |_| Read::Whole).unwrap_or_else(|e| panic!("{args}: {e}\n{text}"));
    format!("{}{}{}", &text[..m.at.start], m.new, &text[m.at.end..])
}

fn sources(text: &str) -> Vec<String> {
    let b = Book::read(text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    assert_eq!(b.lacks(), None, "{text}");
    b.cells.iter().map(|c| c.source.clone()).collect()
}

/// Each cell's text in the file, and what is before the first and after the last.
fn pieces(text: &str) -> (Vec<String>, String, String) {
    let b = Book::read(text).expect("a notebook");
    let cells = b.cells.iter().map(|c| text[c.at.clone()].to_string()).collect();
    (cells, text[..b.list.start].to_string(), text[b.list.end..].to_string())
}

#[test]
fn an_edit_leaves_every_byte_outside_its_cell_as_it_was() {
    for text in files() {
        let (cells, before, after) = pieces(&text);
        let n = cells.len();
        for i in 0..n {
            let first = Book::read(&text).expect("read").cells[i].source.clone();
            let new = "é = \"q\"\n\n\tif x:\n";
            let args = json!({"action": "replace", "cell": i + 1, "first": first, "source": new});
            let out = done(&text, args);
            assert_eq!(sources(&out)[i], new);
            let at = Book::read(&text).expect("read").cells[i].at.clone();
            assert!(out.starts_with(&text[..at.start]) && out.ends_with(&text[at.end..]), "{out}");
            // Written back as it was, it is the file it was, but for the outputs.
            if !cells[i].contains("stdout")
                && !cells[i].contains("\\u00e9")
                && !cells[i].contains("\"execution_count\": 1")
            {
                let back = done(&out, json!({"action": "replace", "cell": i + 1, "first": new, "source": first}));
                assert_eq!(back, text);
            }
            let gone = done(&text, json!({"action": "delete", "cell": i + 1, "first": first}));
            let (left, b, a) = pieces(&gone);
            let mut want = cells.clone();
            want.remove(i);
            assert_eq!((left, b, a), (want, before.clone(), after.clone()));
        }
        for place in 0..=n {
            let new = "new\r\ncell";
            let out = done(&text, json!({"action": "insert", "cell": place, "source": new}));
            let (mut now, b, a) = pieces(&out);
            let made = now.remove(place);
            assert_eq!((now, b, a), (cells.clone(), before.clone(), after.clone()));
            assert_eq!(sources(&out)[place], "new\ncell");
            // Taken out again, the file is the one it was.
            assert_eq!(
                done(&out, json!({"action": "delete", "cell": place + 1, "first": "new\ncell"})),
                text,
                "{made}"
            );
            if text.contains("\r\n") {
                assert_eq!(out.matches('\n').count(), out.matches("\r\n").count(), "its line endings");
            }
        }
    }
}

#[test]
fn a_new_cell_is_laid_out_as_its_neighbours() {
    let text = python("  ", "\n", false, "\n");
    let out = done(&text, json!({"action": "insert", "source": "a\nb", "kind": "markdown"}));
    let want = "    {\n      \"cell_type\": \"markdown\",\n      \"metadata\": {},\n      \"source\": [\n        \"a\\n\",\n        \"b\"\n      ]\n    }\n  ],";
    assert!(out.contains(want), "{out}");
    let one = done(TIGHT, json!({"action": "insert", "source": "a"}));
    assert!(one.contains(r#""execution_count":null},{"cell_type":"code","execution_count":null,"id":""#), "{one}");
    assert!(!one.contains('\n'));
}

#[test]
fn an_empty_list_of_cells_takes_one_and_gives_it_back() {
    for text in [
        "{\n \"cells\": [],\n \"metadata\": {},\n \"nbformat\": 4,\n \"nbformat_minor\": 5\n}\n",
        r#"{"cells": [], "metadata": {}, "nbformat": 4, "nbformat_minor": 5}"#,
    ] {
        let one = done(text, json!({"action": "insert", "source": "x"}));
        assert_eq!(sources(&one), ["x"]);
        let id = Book::read(&one).expect("read").cells[0].id.clone().expect("an id");
        assert!(id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(done(&one, json!({"action": "delete", "cell": id})), text);
    }
}

#[test]
fn new_ids_are_each_their_own() {
    let mut text = TIGHT.to_string();
    for _ in 0..40 {
        text = done(&text, json!({"action": "insert", "cell": 0, "source": "x"}));
    }
    let ids: std::collections::HashSet<String> =
        Book::read(&text).expect("read").cells.into_iter().filter_map(|c| c.id).collect();
    assert_eq!(ids.len(), 41);
}

#[test]
fn a_changed_code_cell_loses_its_outputs_and_a_kind_changes_what_a_cell_has() {
    let text = python(" ", "\n", true, "\n");
    let out = done(&text, json!({"action": "replace", "cell": "bb", "source": "y = 2"}));
    let b = Book::read(&out).expect("read");
    let raw = &out[b.cells[1].at.clone()];
    assert!(raw.contains("\"outputs\": []") && raw.contains("\"execution_count\": null"), "{raw}");
    assert!(raw.contains("\"score\": NaN"), "the metadata stays: {raw}");
    let md = done(&text, json!({"action": "replace", "cell": "bb", "kind": "markdown"}));
    let raw = &md[Book::read(&md).expect("read").cells[1].at.clone()];
    assert!(!raw.contains("outputs") && !raw.contains("execution_count") && raw.contains("print('hi', x)"), "{raw}");
    let code = done(&text, json!({"action": "replace", "cell": "aa", "kind": "code"}));
    let raw = &code[Book::read(&code).expect("read").cells[0].at.clone()];
    assert!(!raw.contains("attachments") && raw.contains("\"outputs\": []"), "{raw}");
    // Its text was not to be changed: it stands as it was written, escapes too.
    assert!(raw.contains("\\u00e9"), "{raw}");
}

#[test]
fn a_call_that_does_not_fit_the_notebook_is_refused_with_why() {
    let text = python(" ", "\n", true, "\n");
    let why = |args: Value| work(&text, &args, |_| Read::Whole).expect_err("refused");
    assert!(
        why(json!({"action": "replace", "cell": 2, "first": "y = 9 oh", "source": ""})).contains("begins \"x = 1\"")
    );
    assert!(why(json!({"action": "replace", "cell": 2, "source": ""})).contains("give first too"));
    assert!(
        why(json!({"action": "replace", "cell": 2, "first": "x", "source": ""})).contains("does not begin"),
        "too short"
    );
    assert!(why(json!({"action": "delete", "cell": "zz"})).contains("no cell has the id"));
    assert!(why(json!({"action": "delete", "cell": 4, "first": "a"})).contains("there is no cell 4"));
    assert!(why(json!({"action": "delete", "cell": 0})).contains("there is no cell 0"));
    assert!(why(json!({"action": "replace", "cell": "aa"})).contains("source is missing"));
    assert!(why(json!({"action": "move", "cell": "aa"})).contains("action is"));
    assert!(
        work(&text.replace("\"nbformat\": 4", "\"nbformat\": 3"), &json!({}), |_| Read::Whole)
            .expect_err("old")
            .contains("nbformat 3")
    );
    // An id of digits goes before a number of that text.
    let digits = text.replace("\"cc\"", "\"1\"");
    assert!(
        work(&digits, &json!({"action": "delete", "cell": "1"}), |_| Read::Whole)
            .expect("by id")
            .will
            .contains("cell 3")
    );
}

#[test]
fn what_is_not_json_is_told_with_its_line_and_what_python_writes_is_read() {
    let wrong = |s: &str| Scan { text: s }.value(0, 0).ok().filter(|e| *e == s.len()).is_none();
    for s in
        ["{\"a\": 1,}", "[1,]", "[1 2]", "\"a\nb\"", "\"\\x\"", "01", "1.", "-", "1e", "{\"a\" 1}", "[", "\"", "nul"]
    {
        assert!(wrong(s), "{s}");
    }
    for s in ["[NaN, -Infinity, Infinity]", "-0.5e+3", "{\"a\": {}}", "\"\\ud83d\"", "[]", "0"] {
        assert!(!wrong(s), "{s}");
    }
    assert!(wrong(&"[".repeat(100_000)), "deep nesting is an error, not a crash");
    let lone = "\"a\\ud83d\\nb\"";
    assert_eq!(Scan { text: lone }.unquoted(&(0..lone.len())), "a\u{fffd}\nb");
    let text = python(" ", "\n", true, "\n").replace("\"nbformat\": 4,", "\"nbformat\": 4");
    assert!(Book::read(&text).err().expect("broken").starts_with("line "));
}

#[tokio::test]
async fn read_file_shows_cells_and_a_big_picture_by_its_size() {
    let (d, mut ctx) = context();
    let picture = format!(
        "{{\"data\": {{\"image/png\": \"{}\", \"text/plain\": [\"<Figure>\"]}}, \"metadata\": {{}}, \"output_type\": \"display_data\"}}",
        "A".repeat(5 * 1024 * 1024 / 3 * 4)
    );
    let text = python(" ", "\n", true, "\n").replacen("\"outputs\": [", &format!("\"outputs\": [{picture},"), 1);
    std::fs::write(d.path().join("a.ipynb"), &text).expect("write");
    let o = ReadFile.run(json!({"path": "a.ipynb"}), &ctx).await;
    assert!(!o.is_error, "{}", o.text);
    assert!(o.text.len() < 2000, "{}", o.text.len());
    assert!(o.text.starts_with(VIEW), "{}", o.text);
    assert!(
        o.text.contains(
            "--- cell 2 (code, id bb, run 7)\nx = 1\nprint('hi', x)\n--- output\n<Figure>\n[image/png (5.0 MB)]\nhi\n"
        ),
        "{}",
        o.text
    );
    // In parts, counted in cells.
    let o = ReadFile.run(json!({"path": "a.ipynb", "offset": 2, "limit": 1}), &ctx).await;
    assert!(
        o.text.contains("cell 2") && !o.text.contains("cell 1 ") && o.text.ends_with("read on with offset 3."),
        "{}",
        o.text
    );
    let o = ReadFile.run(json!({"path": "a.ipynb", "tail": 1}), &ctx).await;
    assert!(o.text.contains("--- cell 3 (raw") && !o.text.contains("--- cell 2"), "{}", o.text);
    let o = ReadFile.run(json!({"path": "a.ipynb", "offset": 9}), &ctx).await;
    assert!(o.is_error && o.text.contains("3 cells"), "{}", o.text);
    // No line tag where edits go by line.
    ctx.line_edits = true;
    let o = ReadFile.run(json!({"path": "a.ipynb"}), &ctx).await;
    assert!(!o.text.contains("\ntag "), "{}", o.text);
    // A program of the model's reads the file.
    std::fs::write(d.path().join("b.ipynb"), LINE).expect("write");
    ctx.result_chars = usize::MAX;
    let o = ReadFile.run(json!({"path": "b.ipynb"}), &ctx).await;
    assert!(o.text.contains("\"nbformat\""), "{}", o.text);
}

#[tokio::test]
async fn a_long_notebook_is_read_in_parts_within_the_budget() {
    let (d, ctx) = context();
    let mut text = TIGHT.to_string();
    for n in 0..60 {
        text = done(&text, json!({"action": "insert", "source": format!("# {n}\n{}", "word ".repeat(200))}));
    }
    text = done(&text, json!({"action": "insert", "source": "long ".repeat(20_000)}));
    std::fs::write(d.path().join("a.ipynb"), &text).expect("write");
    let (mut at, mut seen, mut reads) = (1, 0, 0);
    loop {
        let o = ReadFile.run(json!({"path": "a.ipynb", "offset": at}), &ctx).await;
        assert!(o.text.chars().count() <= ctx.result_chars, "{}", o.text.chars().count());
        seen += o.text.matches("\n--- cell ").count();
        reads += 1;
        match o.text.rsplit_once("offset ").filter(|_| o.text.ends_with('.')) {
            Some((_, n)) if o.text.contains("read on with") => at = n.trim_end_matches('.').parse().expect("a number"),
            _ => {
                assert!(o.text.contains("the cell is cut here: it has 100000 characters"), "{}", o.text);
                break;
            }
        }
    }
    assert!(seen == 62 && reads > 3, "{seen} cells in {reads} reads");
}

#[tokio::test]
async fn an_edit_that_would_break_a_notebook_writes_nothing_and_names_the_tool() {
    let (d, ctx) = context();
    let text = python(" ", "\n", true, "\n");
    let file = d.path().join("a.ipynb");
    std::fs::write(&file, &text).expect("write");
    for (old, new) in [("\"x = 1\\n\",", "x = 1"), ("   \"outputs\": [", "   \"results\": ["), ("\"nbformat\": 4,", "")]
    {
        let o = EditFile.run(json!({"path": "a.ipynb", "old_string": old, "new_string": new}), &ctx).await;
        assert!(o.is_error && o.text.contains(NAME) && o.wrote.is_empty(), "{}", o.text);
        assert_eq!(std::fs::read_to_string(&file).expect("read"), text);
    }
    // One that keeps it a notebook is made, NaN and all.
    let o = EditFile.run(json!({"path": "a.ipynb", "old_string": "x = 1", "new_string": "x = 2"}), &ctx).await;
    assert!(!o.is_error, "{}", o.text);
    // Over one, write_file names the tool instead of asking for a read that shows no lines.
    let o = WriteFile.run(json!({"path": "a.ipynb", "content": "{}"}), &ctx).await;
    assert!(o.is_error && o.text.contains(NAME), "{}", o.text);
    // A file that is no notebook yet is written, and said to be none; one broken already may be mended.
    let o = WriteFile.run(json!({"path": "b.ipynb", "content": "{\"cells\": ["}), &ctx).await;
    assert!(!o.is_error && o.text.contains("not a whole notebook"), "{}", o.text);
    let o = WriteFile
        .run(json!({"path": "b.ipynb", "append": true, "content": "], \"metadata\": {}, \"nbformat\": 4}"}), &ctx)
        .await;
    assert!(!o.is_error && !o.text.contains("not a whole"), "{}", o.text);
}

#[tokio::test]
async fn the_tool_writes_the_cell_that_was_asked_about_or_nothing() {
    let (d, ctx) = context();
    let file = d.path().join("a.ipynb");
    std::fs::write(&file, python("  ", "\r\n", false, "\r\n")).expect("write");
    let args = json!({"path": "a.ipynb", "action": "replace", "cell": 2, "first": "x = 1\nprint", "source": "y = 2"});
    ReadFile.run(json!({"path": "a.ipynb"}), &ctx).await;
    let touched = NotebookEdit.touches(&args, &ctx).await.expect("its file");
    assert_eq!(touched.len(), 1);
    assert_eq!(touched[0].what, "replaces cell 2, code");
    let (before, after) = touched[0].texts().expect("its texts");
    assert_eq!(**before, std::fs::read_to_string(&file).expect("read"));
    assert_eq!(sources(after)[1], "y = 2");
    let placed = NotebookEdit.placed(args.clone(), &ctx).expect("there");
    assert_eq!((&placed["old_string"], &placed["new_string"]), (&json!("x = 1\nprint('hi', x)"), &json!("y = 2")));
    // Someone changes the cell while the question is open.
    let was = std::fs::read_to_string(&file).expect("read");
    std::fs::write(&file, was.replace("('hi', x)", "('ho', x)")).expect("write");
    let o = NotebookEdit.run(placed, &ctx).await;
    assert!(o.is_error && o.text.contains("not one you were shown as it is now"), "{}", o.text);
    ReadFile.run(json!({"path": "a.ipynb"}), &ctx).await;
    let o = NotebookEdit.run(args.clone(), &ctx).await;
    assert!(!o.is_error && o.text.contains("replaced cell 2; its outputs are cleared"), "{}", o.text);
    assert_eq!(o.wrote.len(), 1);
    assert_eq!(sources(&std::fs::read_to_string(&file).expect("read"))[1], "y = 2");
    let o = NotebookEdit
        .run(json!({"path": "a.ipynb", "action": "replace", "cell": 2, "first": "y = 2", "source": "y = 2"}), &ctx)
        .await;
    assert!(!o.is_error && o.wrote.is_empty(), "{}", o.text);
    // A marker of a hidden secret is not written.
    let hidden = crate::secrets::hide(&format!("k = 'ghp_{}'", "16C7e42F292c6912E7710c838347Ae178B4a")).into_owned();
    for source in [json!(&hidden), json!(["a = 1\n", &hidden])] {
        let o = NotebookEdit.run(json!({"path": "a.ipynb", "action": "insert", "source": source}), &ctx).await;
        assert!(o.is_error && o.text.contains("hid a secret"), "{}", o.text);
    }
    // Nor is the model told to leave the line out: a cell is replaced whole, and the secret would be gone from it.
    let o = NotebookEdit
        .run(json!({"path": "a.ipynb", "action": "replace", "cell": 2, "first": "y = 2", "source": hidden}), &ctx)
        .await;
    assert!(o.is_error && o.text.contains("edit_file") && !o.text.contains("Leave that line out"), "{}", o.text);
    let o = NotebookEdit.run(json!({"path": "none.ipynb", "action": "insert", "source": "x"}), &ctx).await;
    assert!(o.is_error && o.text.contains("write_file makes it"), "{}", o.text);
}

/// The notebook is open in Jupyter too: a cell the person changed there since the agent read it is not written over,
/// though its id is the same.
#[tokio::test]
async fn a_cell_changed_since_it_was_read_is_not_written_over() {
    let (d, ctx) = context();
    let file = d.path().join("a.ipynb");
    let text = python(" ", "\n", true, "\n");
    std::fs::write(&file, &text).expect("write");
    let call = |action: &str, cell: &str| json!({"path": "a.ipynb", "action": action, "cell": cell, "source": "y = 2"});
    let o = NotebookEdit.run(call("replace", "bb"), &ctx).await;
    assert!(o.is_error && o.text.contains("offset 2, limit 1"), "never read: {}", o.text);
    // Only the cells a read showed are known.
    ReadFile.run(json!({"path": "a.ipynb", "offset": 2, "limit": 1}), &ctx).await;
    assert!(NotebookEdit.run(call("delete", "aa"), &ctx).await.is_error);
    let theirs = text.replace("print('hi', x)", "print('mine', x)");
    std::fs::write(&file, &theirs).expect("write");
    for action in ["replace", "delete"] {
        assert!(NotebookEdit.placed(call(action, "bb"), &ctx).is_err(), "nobody is asked");
        let o = NotebookEdit.run(call(action, "bb"), &ctx).await;
        assert!(o.is_error && o.text.contains("changed since you read it"), "{}", o.text);
    }
    assert_eq!(std::fs::read_to_string(&file).expect("read"), theirs);
    ReadFile.run(json!({"path": "a.ipynb"}), &ctx).await;
    let o = NotebookEdit.run(call("replace", "bb"), &ctx).await;
    assert!(!o.is_error, "{}", o.text);
    // What it wrote itself it knows, and a run of the notebook, which changes its outputs only, takes nothing away.
    let was = std::fs::read_to_string(&file).expect("read");
    std::fs::write(&file, was.replace("\"execution_count\": null", "\"execution_count\": 12")).expect("write");
    let o = NotebookEdit.run(call("delete", "bb"), &ctx).await;
    assert!(!o.is_error, "{}", o.text);
}

#[tokio::test]
async fn a_cells_change_is_undone_with_the_turn() {
    let (d, mut ctx) = context();
    let file = d.path().join("a.ipynb");
    let text = python(" ", "\n", true, "\n");
    std::fs::write(&file, &text).expect("write");
    ctx.checkpoints.begin(1);
    ctx.owner = crate::Owner::Session(Some(1));
    ReadFile.run(json!({"path": "a.ipynb"}), &ctx).await;
    let o = NotebookEdit.run(json!({"path": "a.ipynb", "action": "delete", "cell": "bb"}), &ctx).await;
    assert!(!o.is_error, "{}", o.text);
    ctx.checkpoints.rewind(1);
    assert_eq!(std::fs::read_to_string(&file).expect("read"), text);
}

#[tokio::test]
async fn a_cell_shown_in_part_is_not_written_over() {
    let (d, ctx) = context();
    let file = d.path().join("a.ipynb");
    let long = format!("a = 1\n{}", "b = 2\n".repeat(20_000));
    let text = done(TIGHT, json!({"action": "insert", "source": long}));
    std::fs::write(&file, &text).expect("write");
    let call = |action: &str| json!({"path": "a.ipynb", "action": action, "cell": 2, "first": "a = 1\nb = 2"});
    let o = ReadFile.run(json!({"path": "a.ipynb"}), &ctx).await;
    assert!(o.text.contains("the cell is cut here"), "{}", o.text);
    let mut over = call("replace");
    over["source"] = json!("a = 1\n");
    let o = NotebookEdit.run(over, &ctx).await;
    assert!(o.is_error && o.text.contains("edit_file changes a part"), "{}", o.text);
    assert_eq!(std::fs::read_to_string(&file).expect("read"), text);
    // Its kind alone, or all of it taken away, loses nothing unasked.
    let mut kind = call("replace");
    kind["kind"] = json!("raw");
    let o = NotebookEdit.run(kind, &ctx).await;
    assert!(!o.is_error, "{}", o.text);
    let mut over = call("replace");
    over["source"] = json!("a = 1\n");
    assert!(NotebookEdit.run(over, &ctx).await.is_error, "it is not known whole by that");
    let o = NotebookEdit.run(call("delete"), &ctx).await;
    assert!(!o.is_error, "{}", o.text);
}

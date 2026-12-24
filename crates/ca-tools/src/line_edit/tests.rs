use super::*;
use crate::testing::context;
use crate::{Owner, ReadFile, WriteFile};

fn lines_context() -> (tempfile::TempDir, Context) {
    let (d, mut ctx) = context();
    ctx.line_edits = true;
    (d, ctx)
}

/// The tag a read or an edit ended with.
fn tag_of(text: &str) -> String {
    text.rsplit("tag ").next().expect("a tag").chars().take(4).collect()
}

async fn read(ctx: &Context, args: Value) -> String {
    let o = ReadFile.run(args, ctx).await;
    assert!(!o.is_error, "{}", o.text);
    o.text
}

/// The file written, and read whole: its tag.
async fn file(d: &tempfile::TempDir, ctx: &Context, text: &str) -> String {
    std::fs::write(d.path().join("a.rs"), text).expect("write");
    tag_of(&read(ctx, json!({"path": "a.rs"})).await)
}

fn now(d: &tempfile::TempDir) -> String {
    std::fs::read_to_string(d.path().join("a.rs")).expect("read")
}

/// A call as the turn makes it: placed, then run.
async fn call(ctx: &Context, args: Value) -> Output {
    match LineEdit.placed(args, ctx) {
        Ok(args) => LineEdit.run(args, ctx).await,
        Err(why) => Output::error(why),
    }
}

async fn edit(ctx: &Context, tag: &str, edits: Value) -> Output {
    call(ctx, json!({"path": "a.rs", "tag": tag, "edits": edits})).await
}

const FIVE: &str = "line one\nline two\nline three\nline four\nline five\n";

#[test]
fn a_place_is_a_line_lines_or_after_a_line() {
    let at = |v: Value| At::parse(&v).map(|a| (a.from, a.to, a.insert));
    assert_eq!(at(json!("12")), Some((12, 12, false)));
    assert_eq!(at(json!(12)), Some((12, 12, false)));
    assert_eq!(at(json!(" 12 - 14 ")), Some((12, 14, false)));
    assert_eq!(at(json!("12+")), Some((12, 12, true)));
    assert_eq!(at(json!("0+")), Some((0, 0, true)));
    for v in [
        json!("0"),
        json!("14-12"),
        json!("a"),
        json!(""),
        json!("+"),
        json!("1-"),
        json!(-1),
        json!(1.5),
        json!(["1"]),
    ] {
        assert_eq!(at(v.clone()), None, "{v}");
    }
}

#[tokio::test]
async fn a_read_ends_with_a_tag_only_where_edits_go_by_line() {
    let (d, mut ctx) = lines_context();
    std::fs::write(d.path().join("a.rs"), FIVE).expect("write");
    let whole = read(&ctx, json!({"path": "a.rs"})).await;
    let tag = tag_of(&whole);
    assert!(whole.ends_with(&format!("     5\tline five\ntag {tag}")), "{whole}");
    let part = read(&ctx, json!({"path": "a.rs", "limit": 2})).await;
    assert!(part.ends_with(&format!("… 3 more lines: read on with offset 3.\ntag {tag}")), "{part}");
    ctx.line_edits = false;
    assert!(!read(&ctx, json!({"path": "a.rs"})).await.contains("tag "));
    ctx.line_edits = true;
    // A read cut by the budget: within it with the tag, and only the lines it shows count.
    let text: String = (1..=300).map(|i| format!("row number {i}\n")).collect();
    std::fs::write(d.path().join("a.rs"), text).expect("write");
    for budget in 600..640 {
        ctx.result_chars = budget;
        assert!(read(&ctx, json!({"path": "a.rs", "limit": 28})).await.chars().count() <= budget);
    }
    ctx.reads.clear();
    let cut = read(&ctx, json!({"path": "a.rs"})).await;
    let last: usize = cut.lines().rev().find_map(|l| l.trim().split_once('\t')).expect("a line").0.parse().expect("n");
    assert!(cut.contains(&format!("… lines 1-{last} of 300 shown")), "{cut}");
    let t = ctx.reads.tagged(&ctx.workspace.resolve("a.rs").expect("path"), &tag_of(&cut)).expect("kept");
    assert!(t.shown((1, last)) && !t.shown((last + 1, last + 1)));
}

#[tokio::test]
async fn lines_are_replaced_deleted_and_put_in() {
    let (d, ctx) = lines_context();
    let tag = file(&d, &ctx, FIVE).await;
    let o = edit(&ctx, &tag, json!([{"at": "2-3", "first": "line two", "new_string": "2\n3\n3b"}])).await;
    assert!(!o.is_error, "{}", o.text);
    assert_eq!(now(&d), "line one\n2\n3\n3b\nline four\nline five\n");
    let next = tag_of(o.text.split(';').next().expect("tag"));
    assert_eq!(o.text, format!("Edited a.rs (1 edits, lines 2-4). tag {next}; lines after 3 moved by +1."));
    assert_eq!(o.wrote.len(), 1);
    // The new tag is good for the next edit at once, its own lines too.
    let o = edit(&ctx, &next, json!([{"at": 4, "first": "3b", "new_string": ""}])).await;
    assert!(o.text.starts_with("Edited a.rs (1 edits, lines 4 deleted). tag "), "{}", o.text);
    assert_eq!(now(&d), "line one\n2\n3\nline four\nline five\n");
    // One edit without the list.
    let tag = file(&d, &ctx, FIVE).await;
    let o = call(&ctx, json!({"path": "a.rs", "tag": tag, "at": "1", "first": "line one", "new_string": "1\n"})).await;
    assert!(o.text.starts_with("Edited a.rs (lines 1-1). tag "), "{}", o.text);
    assert!(!o.text.contains("moved"), "{}", o.text);
    assert_eq!(now(&d), FIVE.replace("line one", "1"));
}

#[tokio::test]
async fn both_ends_and_a_last_line_with_no_line_break() {
    let (d, ctx) = lines_context();
    let tag = file(&d, &ctx, "line one\nline two").await;
    let o = edit(&ctx, &tag, json!([{"at": "0+", "new_string": "top"}, {"at": "2+", "new_string": "end\n"}])).await;
    assert!(o.text.starts_with("Edited a.rs (2 edits, lines 1-1, 4-4). tag "), "{}", o.text);
    assert!(o.text.ends_with("; lines after 0 moved by +1."), "{}", o.text);
    assert_eq!(now(&d), "top\nline one\nline two\nend");
    let tag = tag_of(o.text.split(';').next().expect("tag"));
    assert!(!edit(&ctx, &tag, json!([{"at": "4", "first": "end", "new_string": "end 1\nend 2\n"}])).await.is_error);
    assert_eq!(now(&d), "top\nline one\nline two\nend 1\nend 2");
    let tag = file(&d, &ctx, "line one\nline two\n").await;
    assert!(!edit(&ctx, &tag, json!([{"at": "2+", "new_string": "end"}])).await.is_error);
    assert_eq!(now(&d), "line one\nline two\nend\n");
    let tag = file(&d, &ctx, "line one\nline two").await;
    let two = json!([{"at": "2", "first": "line two", "new_string": ""}, {"at": "2+", "new_string": "x"}]);
    assert!(edit(&ctx, &tag, two).await.is_error, "they meet at the end");
    assert!(!edit(&ctx, &tag, json!([{"at": "2", "first": "line two", "new_string": ""}])).await.is_error);
    assert_eq!(now(&d), "line one\n");
    // A blank line: one line break is that line's own.
    let tag = file(&d, &ctx, "line one\nline two\n").await;
    assert!(!edit(&ctx, &tag, json!([{"at": "1+", "new_string": "\n"}])).await.is_error);
    assert_eq!(now(&d), "line one\n\nline two\n");
}

#[tokio::test]
async fn windows_line_endings_and_tabs_are_kept() {
    let (d, ctx) = lines_context();
    let tag = file(&d, &ctx, "fn a() {\r\n\tone();\r\n\ttwo();\r\n}\r\n").await;
    let o = edit(&ctx, &tag, json!([{"at": "2", "first": "one();", "new_string": "\t1();\n\t1b();\n"}])).await;
    assert!(!o.is_error, "{}", o.text);
    assert_eq!(now(&d), "fn a() {\r\n\t1();\r\n\t1b();\r\n\ttwo();\r\n}\r\n");
}

#[tokio::test]
async fn several_edits_count_by_the_tagged_text_and_all_or_none_are_made() {
    let (d, ctx) = lines_context();
    let tag = file(&d, &ctx, FIVE).await;
    let o = edit(
        &ctx,
        &tag,
        json!([{"at": "4", "first": "line four", "new_string": "4"}, {"at": "1", "first": "line one", "new_string": "1\n1b\n1c"},
               {"old_string": "line five", "new_string": "5"}]),
    )
    .await;
    assert!(o.text.contains("lines after 1 moved by +2."), "{}", o.text);
    assert_eq!(now(&d), "1\n1b\n1c\nline two\nline three\n4\n5\n");
    let tag = file(&d, &ctx, FIVE).await;
    for (edits, why) in [
        (
            json!([{"at": "1-3", "first": "line one", "new_string": "x"}, {"at": "3-4", "first": "line three", "new_string": "y"}]),
            "overlap",
        ),
        (json!([{"at": "1-3", "first": "line one", "new_string": "x"}, {"at": "2+", "new_string": "y"}]), "overlap"),
        (
            json!([{"at": "1-3", "first": "line one", "new_string": "x"}, {"old_string": "line two", "new_string": "y"}]),
            "overlap",
        ),
        (
            json!([{"at": "1", "first": "line one", "new_string": "x"}, {"at": "9", "first": "line nine", "new_string": "y"}]),
            "had 5 lines",
        ),
        (
            json!([{"at": "1", "first": "line one", "new_string": "x"}, {"old_string": "nowhere", "new_string": "y"}]),
            "edit 2: old_string was not found",
        ),
        (json!([{"at": "1+", "new_string": ""}]), "nothing to insert"),
        (json!([{"at": "one", "first": "line one", "new_string": ""}]), "at is a line"),
        (json!([{"at": "1", "first": "line one"}]), "new_string is missing"),
        (
            json!([{"at": "1", "first": "line one", "old_string": "line two\n", "new_string": "x"}]),
            "name different text",
        ),
    ] {
        let o = edit(&ctx, &tag, edits).await;
        assert!(o.is_error && o.text.contains(why), "{why}: {}", o.text);
        assert_eq!(now(&d), FIVE);
    }
    // Arguments filled in with nothing are not given.
    let o = edit(&ctx, &tag, json!([{"at": "2", "first": "line two", "old_string": "", "new_string": "2"}, {"at": "", "first": "", "old_string": "line three", "new_string": "3"}])).await;
    assert!(!o.is_error, "{}", o.text);
    assert_eq!(now(&d), "line one\n2\n3\nline four\nline five\n");
    let args = json!({"path": "a.rs", "tag": "", "at": "", "first": "", "old_string": "line four", "new_string": "4"});
    assert!(!call(&ctx, args).await.is_error);
    let tag = file(&d, &ctx, FIVE).await;
    // Next to each other is no overlap.
    let o = edit(&ctx, &tag, json!([{"at": "2", "first": "line two", "new_string": ""}, {"at": "2+", "new_string": "x"}, {"at": "1+", "new_string": "w"}])).await;
    assert!(!o.is_error, "{}", o.text);
    assert_eq!(now(&d), "line one\nw\nx\nline three\nline four\nline five\n");
}

#[tokio::test]
async fn a_line_that_does_not_begin_so_is_refused_and_the_right_one_named() {
    let (d, ctx) = lines_context();
    let tag = file(&d, &ctx, FIVE).await;
    let o = edit(&ctx, &tag, json!([{"at": "3", "first": "line four", "new_string": "x"}])).await;
    assert!(o.is_error);
    assert_eq!(
        o.text,
        format!(
            "edit 1: line 3 of a.rs does not begin with first. Nothing was changed. a.rs there now, tag {tag}:\n     1\tline one\n     2\tline two\n     3\tline three\n     4\tline four\n     5\tline five\nLine 4 begins with first."
        )
    );
    assert_eq!(now(&d), FIVE);
    let o = edit(&ctx, &tag, json!([{"at": "3", "first": "line", "new_string": "x"}])).await;
    assert!(o.text.contains("first is too short"), "{}", o.text);
    let o = edit(&ctx, &tag, json!([{"at": "3", "new_string": "x"}])).await;
    assert!(o.text.contains("first is missing"), "{}", o.text);
    // A pasted number, and more than the line itself: its first line counts.
    let o = edit(
        &ctx,
        &tag,
        json!([{"at": "3", "first": "     3\tline three\n     4\tline", "new_string": "     3\tthree"}]),
    )
    .await;
    assert!(o.text.contains("ignoring line-number prefixes in new_string"), "{}", o.text);
    assert_eq!(now(&d), FIVE.replace("line three", "three"));
}

#[tokio::test]
async fn numbers_that_are_the_files_own_are_kept() {
    let (d, ctx) = lines_context();
    let tag = file(&d, &ctx, "1\tapples\n2\tpears\n").await;
    let o = edit(&ctx, &tag, json!([{"at": "2", "first": "2\tpears", "new_string": "2\tplums"}])).await;
    assert!(!o.is_error, "{}", o.text);
    assert_eq!(now(&d), "1\tapples\n2\tplums\n");
}

#[tokio::test]
async fn an_older_tag_is_followed_through_our_own_edits() {
    let (d, ctx) = lines_context();
    let one = file(&d, &ctx, FIVE).await;
    assert!(!edit(&ctx, &one, json!([{"at": "1", "first": "line one", "new_string": "1\n1b"}])).await.is_error);
    // As two calls of one answer do: both count by the text the model read.
    let o = edit(&ctx, &one, json!([{"at": "3", "first": "line three", "new_string": "3\n3b"}])).await;
    assert!(!o.is_error, "{}", o.text);
    assert_eq!(now(&d), "1\n1b\nline two\n3\n3b\nline four\nline five\n");
    assert!(
        o.text.ends_with("; lines after 1 moved by +1, after 3 by +2."),
        "by the lines the call counted by: {}",
        o.text
    );
    // What an edit changed is not what was read.
    let o = edit(&ctx, &one, json!([{"at": "3", "first": "line three", "new_string": "x"}])).await;
    assert!(o.is_error && o.text.contains("changed since tag"), "{}", o.text);
    // One by old text is followed too.
    let o = call(&ctx, json!({"path": "a.rs", "old_string": "line four\n", "new_string": "4\n4b\n"})).await;
    assert!(o.text.contains("). tag ") && o.text.ends_with("; lines after 6 moved by +1."), "{}", o.text);
    let o = edit(&ctx, &one, json!([{"at": "5", "first": "line five", "new_string": "5"}])).await;
    assert!(!o.is_error, "{}", o.text);
    assert_eq!(now(&d), "1\n1b\nline two\n3\n3b\n4\n4b\n5\n");
    // Only the last few texts are kept.
    let o = edit(&ctx, &one, json!([{"at": "3", "first": "line three", "new_string": "x"}])).await;
    assert!(o.is_error && o.text.contains("is no tag of a.rs that is kept"), "{}", o.text);
}

#[tokio::test]
async fn after_someone_elses_change_only_lines_surely_untouched_are_edited() {
    let (d, ctx) = lines_context();
    let block = "fn x() {\n    same();\n}\n";
    let text = format!("top line here\n{block}{block}alpha line\nbeta line\ngamma line\n");
    let tag = file(&d, &ctx, &text).await;
    std::fs::write(d.path().join("a.rs"), format!("new line\n{text}")).expect("write");
    let o = edit(&ctx, &tag, json!([{"at": "9", "first": "beta line", "new_string": "BETA"}])).await;
    assert!(!o.is_error, "{}", o.text);
    assert_eq!(now(&d), format!("new line\n{text}").replace("beta line", "BETA"));
    assert!(o.text.contains("someone else changed the file too: read_file lines again"), "{}", o.text);
    // In one of two blocks that read the same, nothing is guessed.
    let o = edit(&ctx, &tag, json!([{"at": "3", "first": "same();", "new_string": "x"}])).await;
    assert!(o.is_error && o.text.contains("changed since tag"), "{}", o.text);
    assert!(o.text.contains("a.rs there now, tag "), "{}", o.text);
    // Nor beside a line that changed.
    let o = edit(&ctx, &tag, json!([{"at": "8", "first": "alpha line", "new_string": "x"}])).await;
    assert!(o.is_error, "{}", o.text);
    assert!(edit(&ctx, &tag, json!([{"at": "0+", "new_string": "x"}])).await.is_error, "the start is another");
    // The refusal's lines and tag are enough to go on.
    let new = o.text.split("there now, tag ").nth(1).expect("a tag")[..4].to_string();
    let o = edit(&ctx, &new, json!([{"at": "9", "first": "alpha line", "new_string": "ALPHA"}])).await;
    assert!(!o.is_error, "{}", o.text);
    assert!(now(&d).contains("ALPHA\nBETA\n"));
}

#[tokio::test]
async fn lines_the_model_does_not_have_before_it_are_refused() {
    let (d, ctx) = lines_context();
    std::fs::write(d.path().join("a.rs"), FIVE).expect("write");
    let tag = tag_of(&read(&ctx, json!({"path": "a.rs", "limit": 3})).await);
    let o = edit(&ctx, &tag, json!([{"at": "3-4", "first": "line three", "new_string": "x"}])).await;
    assert!(o.is_error && o.text.contains("read_file them first (offset 3, limit 2)"), "{}", o.text);
    assert!(!o.text.contains("line four"), "it is not shown by the way: {}", o.text);
    // A read that is cleared from the window.
    ctx.reads.forget(&ctx.workspace.resolve("a.rs").expect("path"), (1, 3), &[]);
    let o = edit(&ctx, &tag, json!([{"at": "3", "first": "line three", "new_string": "x"}])).await;
    assert!(o.is_error && o.text.contains("read_file them first"), "{}", o.text);
    ctx.reads.clear();
    let o = edit(&ctx, &tag, json!([{"at": "3", "first": "line three", "new_string": "x"}])).await;
    assert!(o.is_error && o.text.contains("is no tag of a.rs"), "{}", o.text);
    // A line shown only in part.
    let long = format!("short line\n{}\nlast line\n", "x".repeat(LONG_LINE + 1));
    let tag = file(&d, &ctx, &long).await;
    let o = edit(&ctx, &tag, json!([{"at": "2", "first": "xxxxxxxxxx", "new_string": "x"}])).await;
    assert!(o.is_error && o.text.contains("over 2000 characters"), "{}", o.text);
    assert!(!edit(&ctx, &tag, json!([{"at": "3", "first": "last line", "new_string": "x"}])).await.is_error);
    assert!(
        edit(&ctx, "", json!([{"at": "3", "first": "last line", "new_string": "x"}]))
            .await
            .text
            .contains("at needs tag")
    );
}

/// A made-up token of a known shape, put together so that no scanner takes this file for a leak.
fn token() -> String {
    ["gh", "p_", "aZ3kQ9mT7xW2vB8nR4cY6dF1gH5jL0pS2uE7"].concat()
}

#[tokio::test]
async fn a_secret_is_neither_edited_by_number_nor_shown() {
    let (d, ctx) = lines_context();
    let text = format!("let a = 1;\nlet key = \"{}\";\nlet b = 2;\nlet c = 3;\n", token());
    let tag = file(&d, &ctx, &text).await;
    let o = edit(&ctx, &tag, json!([{"at": "1-2", "first": "let a = 1;", "new_string": "x"}])).await;
    assert!(o.is_error && o.text.contains("line 2 holds what looks like a secret"), "{}", o.text);
    let o = edit(&ctx, &tag, json!([{"at": "3", "first": "let c = 3;", "new_string": "x"}])).await;
    assert!(o.is_error && o.text.contains("     2\t(hidden: it holds a secret)"), "{}", o.text);
    assert!(!o.text.contains(&token()));
    // A file named as one that holds them: no line of it, in any case.
    std::fs::write(d.path().join(".env"), "MODE=production\nLEVEL=1\n").expect("write");
    let tag = tag_of(&read(&ctx, json!({"path": ".env"})).await);
    let args =
        json!({"path": ".env", "tag": tag, "edits": [{"at": "2", "first": "MODE=production", "new_string": "x"}]});
    let o = call(&ctx, args).await;
    assert!(o.is_error && o.text.contains("may hold secrets") && !o.text.contains("LEVEL"), "{}", o.text);
    // A marker of ours is never written.
    let tag = file(&d, &ctx, FIVE).await;
    let o = edit(&ctx, &tag, json!([{"at": "1", "first": "line one", "new_string": "[secret hidden: GitHub token]"}]))
        .await;
    assert!(o.is_error && o.text.contains("stands where Code Arena hid"), "{}", o.text);
    assert_eq!(now(&d), FIVE);
}

#[tokio::test]
async fn the_call_shows_the_text_of_its_lines_and_runs_only_on_the_file_it_was_asked_for() {
    let (d, ctx) = lines_context();
    let one = file(&d, &ctx, FIVE).await;
    assert!(!edit(&ctx, &one, json!([{"at": "1", "first": "line one", "new_string": "1\n1b"}])).await.is_error);
    let args = json!({"path": "a.rs", "tag": one, "edits": [
        {"at": "3-4", "first": "line three", "new_string": "     3\t3"},
        {"at": "5+", "new_string": "6"},
        {"old_string": "line two", "new_string": "2"},
    ]});
    let placed = LineEdit.placed(args, &ctx).expect("placed");
    let e = &placed["edits"];
    assert_eq!(
        (&e[0]["at"], &e[0]["old_string"], &e[0]["new_string"]),
        (&json!("4-5"), &json!("line three\nline four\n"), &json!("3\n"))
    );
    assert_eq!((&e[1]["at"], &e[1]["old_string"], &e[1]["new_string"]), (&json!("6+"), &json!(""), &json!("6\n")));
    assert_eq!(e[2], json!({"old_string": "line two", "new_string": "2"}));
    assert_ne!(placed["tag"], json!(one), "the tag of the file as it is");
    assert_eq!(LineEdit.placed(placed.clone(), &ctx).expect("again"), placed, "placed again, it is the same");
    // Someone else writes while the person decides, however far away.
    let was = now(&d);
    std::fs::write(d.path().join("a.rs"), format!("{was}more\n")).expect("write");
    let o = LineEdit.run(placed.clone(), &ctx).await;
    assert!(o.is_error && o.text.contains("changed after this edit was asked for"), "{}", o.text);
    assert_eq!(now(&d), format!("{was}more\n"));
    std::fs::write(d.path().join("a.rs"), &was).expect("write");
    let o = LineEdit.run(placed, &ctx).await;
    assert!(!o.is_error, "{}", o.text);
    assert_eq!(now(&d), "1\n1b\n2\n3\nline five\n6\n");
    // The end of a file with no line break: placed twice and run, it is as placed once.
    let tag = file(&d, &ctx, "line one\nline two").await;
    let args = json!({"path": "a.rs", "tag": tag, "edits": [{"at": "2", "first": "line two", "new_string": "2\n\n"}, {"at": "2+", "new_string": "3\n\n"}]});
    let once = LineEdit.placed(args.clone(), &ctx).expect("placed");
    let twice = LineEdit.placed(once.clone(), &ctx).expect("placed");
    assert_eq!(once, twice);
    assert!(!LineEdit.run(twice, &ctx).await.is_error);
    let made = now(&d);
    let tag = file(&d, &ctx, "line one\nline two").await;
    let mut args = args;
    args["tag"] = json!(tag);
    assert!(!LineEdit.run(args, &ctx).await.is_error);
    assert_eq!((now(&d), made.as_str()), (made.clone(), "line one\n2\n\n3\n"));
}

#[tokio::test]
async fn after_two_refusals_in_a_turn_the_old_text_is_asked_for() {
    let (d, mut ctx) = lines_context();
    ctx.owner = Owner::Session(Some(1));
    let tag = file(&d, &ctx, FIVE).await;
    let wrong = json!([{"at": "3", "first": "line nine", "new_string": "x"}]);
    assert!(!edit(&ctx, &tag, wrong.clone()).await.text.contains("give old_string and new_string"));
    assert!(edit(&ctx, &tag, wrong.clone()).await.text.ends_with("give old_string and new_string."));
    ctx.owner = Owner::Session(Some(2));
    assert!(!edit(&ctx, &tag, wrong).await.text.contains("give old_string and new_string"), "another turn");
}

#[tokio::test]
async fn the_text_form_works_as_it_did() {
    let (d, ctx) = lines_context();
    let o = call(&ctx, json!({"path": "a.rs", "old_string": "", "new_string": "one one\n"})).await;
    assert!(!o.is_error && now(&d) == "one one\n", "{}", o.text);
    let o = call(&ctx, json!({"path": "a.rs", "old_string": "one", "new_string": "1", "replace_all": true})).await;
    assert!(o.text.starts_with("Edited a.rs (2 places). tag "), "{}", o.text);
    assert_eq!(now(&d), "1 1\n");
    let o = call(&ctx, json!({"path": "a.rs", "edits": [{"old_string": "1 1", "new_string": "2"}]})).await;
    assert!(!o.is_error && now(&d) == "2\n", "{}", o.text);
    // A file the model wrote whole has a tag once it is read.
    assert!(!WriteFile.run(json!({"path": "b.rs", "content": "x\n"}), &ctx).await.text.contains("tag"));
}

#[tokio::test]
async fn lines_left_out_are_written_out_for_the_question_and_only_where_they_were_shown() {
    let (d, mut ctx) = lines_context();
    ctx.line_edits = false;
    file(&d, &ctx, FIVE).await;
    let args = json!({"path": "a.rs", "old_string": "line one\n…\nline four\n", "new_string": "x\n"});
    let placed = EditFile.placed(args.clone(), &ctx).expect("placed");
    assert_eq!(placed["old_string"], "line one\nline two\nline three\nline four\n");
    let o = EditFile.run(placed, &ctx).await;
    assert_eq!((o.text.as_str(), now(&d).as_str()), ("Edited a.rs (lines 1-1).", "x\nline five\n"));
    // Not placed first: the result says what the dots stood for.
    file(&d, &ctx, FIVE).await;
    let o = EditFile.run(args.clone(), &ctx).await;
    assert_eq!(o.text, "Edited a.rs (lines 1-1; … stood for lines 2-3).");
    // A secret among them was hidden from the model: it is told so, and the question does not hold it.
    let text = format!("line one\nlet key = \"{}\";\nline four\nline five\n", token());
    file(&d, &ctx, &text).await;
    assert_eq!(EditFile.placed(args.clone(), &ctx).expect("as it is"), args);
    let o = EditFile.run(args.clone(), &ctx).await;
    assert!(o.is_error && o.text.contains("line 2 too, which holds what looks like a secret"), "{}", o.text);
    assert!(!o.text.contains(&token()) && now(&d) == text);
    // Only the ends were read.
    ctx.reads.clear();
    std::fs::write(d.path().join("a.rs"), FIVE).expect("write");
    read(&ctx, json!({"path": "a.rs", "limit": 1})).await;
    assert_eq!(EditFile.placed(args.clone(), &ctx).expect("as it is"), args);
    let o = EditFile.run(args, &ctx).await;
    assert!(o.is_error && o.text.contains("lines 2-3, and you were not shown all of them"), "{}", o.text);
    assert_eq!(now(&d), FIVE);
}

#[test]
fn the_line_form_costs_little_more_than_the_text_form() {
    let size = |t: &dyn Tool| serde_json::to_vec(&t.def().to_wire()).expect("json").len();
    let (text, lines) = (size(&EditFile), size(&LineEdit));
    assert_eq!(LineEdit.def().name, EditFile.def().name);
    assert!(lines <= text + 250, "{lines} B, {text} B in the text form");
}

#[tokio::test]
async fn a_carriage_return_within_a_line_does_not_shift_the_lines_after_someone_elses_change() {
    let (d, ctx) = lines_context();
    let text = "a\rb\rc\rd\nline two\nline three\nline four\n";
    let tag = file(&d, &ctx, text).await;
    std::fs::write(d.path().join("a.rs"), format!("{text}more\n")).expect("write");
    let o = edit(&ctx, &tag, json!([{"at": "3", "first": "line three", "new_string": "3"}])).await;
    assert!(!o.is_error, "{}", o.text);
    assert_eq!(now(&d), format!("{text}more\n").replace("line three", "3"));
    // Changed within the first line: the lines after it are untouched all the same.
    let tag = file(&d, &ctx, text).await;
    let theirs = text.replace("b\r", "B\r");
    std::fs::write(d.path().join("a.rs"), &theirs).expect("write");
    let o = edit(&ctx, &tag, json!([{"at": "3", "first": "line three", "new_string": "3"}])).await;
    assert!(!o.is_error, "{}", o.text);
    assert_eq!(now(&d), theirs.replace("line three", "3"));
}

#[tokio::test]
async fn numbers_that_are_the_new_texts_own_are_kept_beside_such_lines_and_taken_off_once() {
    let (d, ctx) = lines_context();
    // At the start and after a heading, beside lines that begin with a number of their own.
    let tag = file(&d, &ctx, "2\tplums\n").await;
    let o = edit(&ctx, &tag, json!([{"at": "0+", "new_string": "1\tapples"}])).await;
    assert!(!o.is_error, "{}", o.text);
    assert_eq!(now(&d), "1\tapples\n2\tplums\n");
    let tag = file(&d, &ctx, "id\tname\n2\tplums\n").await;
    assert!(!edit(&ctx, &tag, json!([{"at": "1+", "new_string": "1\tapples"}])).await.is_error);
    assert_eq!(now(&d), "id\tname\n1\tapples\n2\tplums\n");
    // Pasted with a read's numbers, the text's own stay when the call is placed again and run.
    let tag = file(&d, &ctx, "id\tname\nend\n").await;
    let o = edit(&ctx, &tag, json!([{"at": "2", "first": "end", "new_string": "     2\t7\tpears"}])).await;
    assert!(o.text.contains("ignoring line-number prefixes in new_string"), "{}", o.text);
    assert_eq!(now(&d), "id\tname\n7\tpears\n");
}

#[tokio::test]
async fn an_empty_line_goes_after_an_open_last_line_and_an_empty_first_is_none() {
    let (d, ctx) = lines_context();
    let tag = file(&d, &ctx, "line one\nline two").await;
    let o = edit(&ctx, &tag, json!([{"at": "2+", "first": "", "new_string": "\n"}])).await;
    assert!(!o.is_error, "{}", o.text);
    assert_eq!(now(&d), "line one\nline two\n");
    assert!(edit(&ctx, &tag_of(&o.text), json!([{"at": "2+", "new_string": ""}])).await.is_error);
}

#[tokio::test]
async fn the_nearest_lines_of_a_missed_old_text_show_no_secret_to_whoever_asked() {
    let (d, ctx) = lines_context();
    let text = format!("line one\nlet the_key = \"{}\";\nlet the_other_value = 2;\n", token());
    let tag = file(&d, &ctx, &text).await;
    let edits = json!([
        {"at": "1", "first": "line one", "new_string": "1"},
        {"old_string": format!("let the_key = \"{}\";\nlet the_other_valye = 2;\n", token()), "new_string": "x\n"},
    ]);
    let o = edit(&ctx, &tag, edits).await;
    assert!(o.is_error && o.text.contains("closest") && o.text.contains("[secret hidden"), "{}", o.text);
    assert!(!o.text.contains(&token()), "{}", o.text);
}

#[tokio::test]
async fn of_two_blocks_that_read_the_same_one_taken_away_by_someone_else_leaves_no_place_to_guess() {
    let (d, ctx) = lines_context();
    // Which of the two went, nobody can tell from the texts.
    let text = "top line\nopen it\nsame thing();\nclose it\nmiddle line\nopen it\nsame thing();\nclose it\nlast line\n";
    let now_is = "top line\nopen it\nsame thing();\nclose it\nlast line\n";
    for at in ["3", "7", "3+", "7+"] {
        let tag = file(&d, &ctx, text).await;
        std::fs::write(d.path().join("a.rs"), now_is).expect("write");
        let o = edit(&ctx, &tag, json!([{"at": at, "first": "same thing();", "new_string": "x"}])).await;
        assert!(o.is_error && o.text.contains("changed since tag"), "{at}: {}", o.text);
        assert_eq!(now(&d), now_is);
    }
}

#[tokio::test]
async fn nothing_is_put_at_an_end_where_someone_else_put_lines() {
    let (d, ctx) = lines_context();
    let tag = file(&d, &ctx, FIVE).await;
    let more = format!("{FIVE}their line\n");
    std::fs::write(d.path().join("a.rs"), &more).expect("write");
    let o = edit(&ctx, &tag, json!([{"at": "5+", "new_string": "mine"}])).await;
    assert!(
        o.is_error && o.text.contains("lines were put after line 5") && o.text.contains("their line"),
        "{}",
        o.text
    );
    assert_eq!(now(&d), more);
    // The last line itself is sure.
    assert!(!edit(&ctx, &tag, json!([{"at": "5", "first": "line five", "new_string": "5"}])).await.is_error);
    assert_eq!(now(&d), more.replace("line five", "5"));
    // A file our edit left empty, and someone filled.
    let tag = file(&d, &ctx, "only line\n").await;
    let o = edit(&ctx, &tag, json!([{"at": "1", "first": "only line", "new_string": ""}])).await;
    let tag = tag_of(o.text.split(';').next().expect("tag"));
    std::fs::write(d.path().join("a.rs"), "their line\n").expect("write");
    let o = edit(&ctx, &tag, json!([{"at": "0+", "new_string": "mine"}])).await;
    assert!(o.is_error && o.text.contains("the start of a.rs changed"), "{}", o.text);
    assert_eq!(now(&d), "their line\n");
}

#[tokio::test]
async fn a_place_said_in_two_ways_is_refused() {
    let (d, ctx) = lines_context();
    assert!(At::parse(&json!("1 4")).is_none() && At::parse(&json!("1 4+")).is_none());
    // Two lines that read the same: only the numbers tell them apart.
    let text = "line one\nreturn value;\nreturn value;\nline four\n";
    let tag = file(&d, &ctx, text).await;
    for (e, why) in [
        (json!({"at": "2", "first": "return value;", "end_line": 3, "new_string": "x"}), "end_line is beside at"),
        (json!({"at": "2", "first": "return value;", "lines": "2-3", "new_string": "x"}), "lines is beside at"),
        (json!({"at": "2", "first": "     3\treturn value;", "new_string": "x"}), "the number of another line"),
    ] {
        let o = edit(&ctx, &tag, json!([e])).await;
        assert!(o.is_error && o.text.contains(why), "{why}: {}", o.text);
        assert_eq!(now(&d), text);
    }
    // Filled in with nothing, it says nothing; and the right number is fine, also where the line has moved since.
    let o = edit(&ctx, &tag, json!([{"at": "0+", "end": null, "to": "", "new_string": "top"}])).await;
    assert!(!o.is_error, "{}", o.text);
    let o = edit(&ctx, &tag, json!([{"at": "3", "first": "     3\treturn value;", "new_string": "x"}])).await;
    assert!(!o.is_error, "{}", o.text);
    assert_eq!(now(&d), "top\nline one\nreturn value;\nx\nline four\n");
}

#[tokio::test]
async fn lines_left_out_beside_an_edit_by_line_are_written_out_for_the_question() {
    let (d, ctx) = lines_context();
    let tag = file(&d, &ctx, FIVE).await;
    let args = json!({"path": "a.rs", "tag": tag, "edits": [
        {"at": "5", "first": "line five", "new_string": "5"},
        {"old_string": "line one\n…\nline three\n", "new_string": "1\n"},
    ]});
    let placed = LineEdit.placed(args, &ctx).expect("placed");
    assert_eq!(placed["edits"][1]["old_string"], "line one\nline two\nline three\n");
    assert!(!LineEdit.run(placed, &ctx).await.is_error);
    assert_eq!(now(&d), "1\nline four\n5\n");
}

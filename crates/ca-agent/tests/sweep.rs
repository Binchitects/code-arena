//! The lines of a file read again and again with nothing written are told, in a note, where to put what the model
//! takes from them; the turn goes on, and a write between the reads starts the count over.

mod common;

use ca_agent::policy::Mode;
use common::*;
use serde_json::json;

const NOTE: &str = "(Code Arena: you have read lines of";

fn rows() -> tempfile::TempDir {
    let d = tempfile::tempdir().expect("temp");
    let text: String = (1..=40).map(|i| format!("row {i}\n")).collect();
    std::fs::write(d.path().join("rows.txt"), text).expect("write");
    d
}

/// A read of some of the file's lines: each call differs, so that it is no repeat of the call before it.
fn read(n: usize, offset: usize, limit: usize) -> String {
    call(n, "read_file", json!({"path": "rows.txt", "offset": offset, "limit": limit}))
}

#[tokio::test]
async fn lines_read_again_with_nothing_written_are_one_note_and_the_turn_goes_on() {
    let d = rows();
    let answers = vec![read(1, 1, 10), read(2, 1, 9), read(3, 2, 9), read(4, 1, 8), read(5, 3, 7), say("Read.")];
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent(&server, d.path(), file_tools(), ca_agent::Window::default(), Mode::Yolo, "sys");
    let out = a.turn("Read rows.txt.", &mut Quiet).await.expect("turn");
    assert_eq!(out.answer, "Read.");
    let reqs = main_requests(&seen);
    assert!(notes_in(&reqs[3], NOTE).is_empty(), "two reads again are none");
    let notes = notes_in(&reqs[4], NOTE);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("rows.txt again 3 times") && notes[0].contains("write the code"), "{}", notes[0]);
    assert!(reqs.iter().all(|r| r["tool_choice"].is_null()), "every request had its tools: it never ends the turn");
}

#[tokio::test]
async fn a_write_between_the_reads_keeps_the_count_from_building() {
    let d = rows();
    let mut answers = vec![];
    for round in 0..4 {
        let n = round * 3 + 1;
        answers.push(read(n, 1, 10));
        answers.push(read(n + 1, 1, 9));
        answers.push(call(n + 2, "write_file", json!({"path": format!("out{round}.txt"), "content": "x\n"})));
    }
    answers.push(say("Done."));
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent(&server, d.path(), file_tools(), ca_agent::Window::default(), Mode::Yolo, "sys");
    a.turn("Read and write.", &mut Quiet).await.expect("turn");
    let reqs = main_requests(&seen);
    assert!(notes_in(reqs.last().expect("last"), NOTE).is_empty());
}

#[tokio::test]
async fn a_file_the_turn_wrote_itself_is_read_as_often_as_it_needs_with_no_note() {
    let d = rows();
    let notes = |n: usize| call(n, "read_file", json!({"path": "notes.md", "offset": 1, "limit": 10 + n}));
    let mut answers =
        vec![call(1, "write_file", json!({"path": "notes.md", "content": "row 1 is first\nrow 40 is last\n"}))];
    answers.extend((2..8).map(notes));
    answers.push(say("Done."));
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent(&server, d.path(), file_tools(), ca_agent::Window::default(), Mode::Yolo, "sys");
    a.turn("Keep notes on rows.txt and use them.", &mut Quiet).await.expect("turn");
    let reqs = main_requests(&seen);
    assert_eq!(reqs.len(), 8);
    assert!(reqs.iter().all(|r| notes_in(r, NOTE).is_empty()), "the turn's own notes file is no read again");
    // The same reads of a file it did not write are a note.
    let mut answers: Vec<String> = (1..7).map(|n| read(n, 1, 10 + n)).collect();
    answers.push(say("Done."));
    let (server, seen) = model(answers, "unused").await;
    let mut a = agent(&server, d.path(), file_tools(), ca_agent::Window::default(), Mode::Yolo, "sys");
    a.turn("Read rows.txt.", &mut Quiet).await.expect("turn");
    assert!(!notes_in(main_requests(&seen).last().expect("last"), NOTE).is_empty());
}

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

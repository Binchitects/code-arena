//! The program run again to draw one Mermaid diagram (`code-arena __draw-mermaid`), as the IDE's driver runs it: in
//! a folder of its own, its font cache in a folder it is told. What it draws is checked by its shape, not its pixels,
//! so these hold on a machine with no fonts too.

use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

/// The program drawing `source` in a new folder under `d`, given `seconds`, its cache and its home in `d` too: its
/// exit code, its SVG and what it said.
fn draw(d: &Path, name: &str, source: &str, seconds: u64) -> (Option<i32>, Option<String>, String) {
    let dir = d.join(name);
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(dir.join("in.mmd"), source).expect("w");
    let out = Command::new(env!("CARGO_BIN_EXE_code-arena"))
        .arg("__draw-mermaid")
        .arg(seconds.to_string())
        .current_dir(&dir)
        .env("XDG_CACHE_HOME", d.join("cache"))
        .env("HOME", d.join("home"))
        .output()
        .expect("run");
    let svg = std::fs::read_to_string(dir.join("out.svg")).ok();
    (out.status.code(), svg, String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn a_flowchart_is_drawn_as_svg_shapes_with_its_labels_as_text() {
    let d = tempfile::tempdir().expect("temp");
    let source =
        "flowchart TD\n  A[Start] --> B{Is it?}\n  B -->|Yes| C[OK]\n  B -->|No| D[Find out]\n  C --> E((End))";
    let (code, svg, said) = draw(d.path(), "flow", source, 10);
    assert_eq!(code, Some(0), "{said}");
    let svg = svg.expect("an SVG");
    assert!(svg.starts_with("<svg") && svg.trim_end().ends_with("</svg>"));
    for label in ["Start", "Is it?", "OK", "Find out", "End", "Yes", "No"] {
        assert!(svg.contains(&format!(">{label}<")), "{label} is text of its own");
    }
    assert!(!svg.contains("foreignObject") && !svg.contains("<script"));
    // A class's annotation, which the library's own check refuses, is drawn.
    let class = "classDiagram\n  class Shape {\n    <<interface>>\n    +area() float\n  }\n  Shape <|-- Circle";
    let (code, svg, said) = draw(d.path(), "class", class, 10);
    assert_eq!(code, Some(0), "{said}");
    assert!(svg.expect("svg").contains("interface"));
}

#[test]
fn what_is_not_a_diagram_is_said_and_writes_nothing_outside_its_folders() {
    let d = tempfile::tempdir().expect("temp");
    for (name, source) in [
        ("empty", ""),
        ("unknown", "notADiagram\n  a --> b"),
        ("deep", &format!("%%{{init: {}}}%%\nflowchart TD\n  A-->B", "[".repeat(5000))),
    ] {
        let (code, svg, said) = draw(d.path(), name, source, 10);
        assert_ne!(code, Some(0), "{name}: {said}");
        assert!(svg.is_none(), "{name}");
        assert!(!said.trim().is_empty(), "{name}: it says why");
    }
    // Control characters, a NUL among them, and a link to a script: drawn, the link as the driver takes it out.
    let (code, _, said) =
        draw(d.path(), "hostile", "flowchart TD\n  A[a\u{0}b\u{1b}] --> B\n  click A \"javascript:alert(1)\"", 10);
    assert_eq!(code, Some(0), "{said}");
    // Its home was not written: what it keeps is under the cache it was told.
    assert!(!d.path().join("home").exists());
}

#[test]
fn a_drawing_that_takes_too_long_stops_itself() {
    let d = tempfile::tempdir().expect("temp");
    // Some thousands of edges among a few hundred nodes: minutes of layout.
    let mut source = String::from("flowchart TD\n");
    let mut seed = 7u64;
    for _ in 0..3000 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let (a, b) = ((seed >> 33) % 400, (seed >> 13) % 400);
        source.push_str(&format!("  n{a} --> n{b}\n"));
    }
    let start = Instant::now();
    let (code, svg, said) = draw(d.path(), "slow", &source, 1);
    assert!(start.elapsed() < Duration::from_secs(8), "{:?}", start.elapsed());
    assert_ne!(code, Some(0));
    assert!(svg.is_none());
    assert!(said.contains("longer than 1 seconds") || code.is_none(), "{code:?} {said}");
}

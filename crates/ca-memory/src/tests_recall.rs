//! Recall v2: rare words before common ones, recent memories before old, what the person corrected before the rest on
//! a question of how things are done, labels of age and type, and the sizes that follow the window.

use std::path::{Path, PathBuf};

use chrono::NaiveDate;

use crate::local::{self, Opts};
use crate::{Limits, Memory};

fn day(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").expect("day")
}

const TODAY: &str = "2026-12-20";

fn front(kind: &str, updated: &str) -> String {
    if kind.is_empty() { String::new() } else { format!("---\ntype: {kind}\nupdated: {updated}\n---\n") }
}

fn corpus(files: &[(&str, &str, &str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::tempdir().expect("temp");
    let folder = d.path().join(".remember");
    std::fs::create_dir_all(&folder).expect("dir");
    for (name, kind, updated, body) in files {
        std::fs::write(folder.join(name), format!("{}{body}", front(kind, updated))).expect("file");
    }
    (d, folder)
}

fn labels(folder: &Path, q: &str, most: usize, opts: Opts) -> Vec<String> {
    local::search_sections_at(folder, false, q, &[], most, opts).into_iter().map(|f| f.label).collect()
}

fn fixture() -> (tempfile::TempDir, PathBuf) {
    corpus(&[
        (
            "build.md",
            "reference",
            "2026-12-10",
            "# Build\n\n## Build\n\nmake ci runs fmt, clippy and the tests.\n\n## Release\n\nTag a version with make release, then push the tag.\n\n## Cache\n\nThe cargo target directory is cached on the builder volume.\n",
        ),
        (
            "testing.md",
            "project",
            "2026-11-01",
            "# Testing\n\n## Running tests\n\nUse cargo nextest run. Never cargo test: the pty tests hang.\n\n## Fixtures\n\nFixtures live in tests/fixtures and are regenerated with make fixtures.\n\n## Flaky tests\n\nThe pty test is flaky on Windows: retry it once.\n",
        ),
        (
            "style.md",
            "feedback",
            "2026-12-15",
            "# Style\n\n## Comments\n\nComments say why, not what.\n\n## Naming\n\nPrefer short names for locals and descriptive names for public items.\n\n## Errors\n\nNever unwrap in library code: use expect with a reason.\n",
        ),
        (
            "deploy.md",
            "project",
            "2025-06-01",
            "# Deploy\n\n## Staging\n\nDeploys to staging go through the staging branch.\n\n## Production\n\nProduction deploys are promoted by tag, never on friday.\n",
        ),
        (
            "deploy-new.md",
            "project",
            "2026-12-18",
            "# Deploy now\n\n## Staging\n\nStaging deploys now go through argo.\n\n## Rollback\n\nRoll back with the argo rollback command.\n",
        ),
        (
            "db.md",
            "reference",
            "2026-10-01",
            "# Database\n\n## Postgres\n\nThe database is Postgres 16; migrations run with sqlx migrate.\n\n## Backups\n\nNightly backups go to the object store.\n",
        ),
        (
            "people.md",
            "user",
            "2026-12-01",
            "# The person\n\n## Answers\n\nThe person prefers short answers in plain sentences.\n\n## Language\n\nAnswers and code comments are in English.\n",
        ),
        (
            "api.md",
            "reference",
            "2026-09-01",
            "# API\n\n## Endpoints\n\nThe REST endpoints live in crates/server/src/routes.\n\n## Auth\n\nRequests carry a bearer token checked by the auth middleware.\n",
        ),
        (
            "perf.md",
            "project",
            "2026-12-12",
            "# Performance\n\n## Startup\n\nStartup stays under 200 ms, measured with the startup benchmark.\n\n## Frames\n\nNothing new on the per-frame path.\n",
        ),
        (
            "ci.md",
            "",
            "",
            "# CI\n\n## Pipeline\n\nThe pipeline runs on tags and pull requests.\n\n## Secrets\n\nCI secrets are set in the repository settings, never in files.\n",
        ),
        (
            "parser.md",
            "",
            "",
            "# Parser\n\n## Lexer\n\nThe lexer treats tabs as one column.\n\n## Recovery\n\nThe parser recovers at the next semicolon.\n",
        ),
        (
            "packaging.md",
            "reference",
            "2026-08-01",
            "# Packaging\n\n## Windows\n\nThe installer is built with wix.\n\n## macOS\n\nThe app is signed and notarized before it is shipped.\n",
        ),
    ])
}

/// 30 questions and the section each is answered by.
const PAIRS: [(&str, &str); 30] = [
    ("how do I run the tests", "testing.md § Running tests"),
    ("why does cargo test hang", "testing.md § Running tests"),
    ("where do the fixtures live", "testing.md § Fixtures"),
    ("regenerate fixtures", "testing.md § Fixtures"),
    ("the pty test fails on windows", "testing.md § Flaky tests"),
    ("how do we deploy to staging", "deploy-new.md § Staging"),
    ("how do I roll back a deploy", "deploy-new.md § Rollback"),
    ("when can production be deployed", "deploy.md § Production"),
    ("can we ship on friday", "deploy.md § Production"),
    ("what does make ci run", "build.md § Build"),
    ("how do I release a version", "build.md § Release"),
    ("where is the cargo cache", "build.md § Cache"),
    ("should I unwrap in library code", "style.md § Errors"),
    ("how are locals named", "style.md § Naming"),
    ("what should comments say", "style.md § Comments"),
    ("which postgres version", "db.md § Postgres"),
    ("where do the backups go", "db.md § Backups"),
    ("how long may startup take", "perf.md § Startup"),
    ("can I add work on the frame path", "perf.md § Frames"),
    ("where are the endpoints", "api.md § Endpoints"),
    ("how is the bearer token checked", "api.md § Auth"),
    ("how does the person like answers", "people.md § Answers"),
    ("what language are the comments in", "people.md § Language"),
    ("when does the pipeline run", "ci.md § Pipeline"),
    ("where do the ci secrets go", "ci.md § Secrets"),
    ("how does the lexer count tabs", "parser.md § Lexer"),
    ("where does the parser recover", "parser.md § Recovery"),
    ("how is the windows installer built", "packaging.md § Windows"),
    ("is the mac app notarized", "packaging.md § macOS"),
    ("argo", "deploy-new.md § Staging"),
];

/// How many questions have their section among the first `top` found.
fn hits(folder: &Path, old: bool, top: usize) -> usize {
    let mut opts = Opts::at(day(TODAY));
    opts.old = old;
    PAIRS
        .iter()
        .filter(|(q, want)| {
            let (file, heading) = want.split_once(" § ").expect("pair");
            labels(folder, q, top, opts).iter().any(|l| *l == format!(".remember/{file} § {heading}"))
        })
        .count()
}

#[test]
fn the_new_ranker_finds_the_answer_in_the_top_three_at_least_as_often_as_the_old() {
    let (_d, folder) = fixture();
    let (new3, old3) = (hits(&folder, false, 3), hits(&folder, true, 3));
    let (new1, old1) = (hits(&folder, false, 1), hits(&folder, true, 1));
    println!("eval top 3: new {new3} old {old3}; top 1: new {new1} old {old1}");
    assert!(new3 >= old3, "top 3: new {new3} old {old3}");
    assert!(new1 >= old1, "top 1: new {new1} old {old1}");
    assert!(new3 >= 28 && new1 >= 26, "new: {new3} in the top 3 and {new1} first, of 30");
}

#[test]
fn a_rare_word_outweighs_a_common_one() {
    // "deploy" is in most sections, "argo" in one: the section with argo comes first though others hold deploy twice.
    let (_d, folder) = corpus(&[
        ("a.md", "", "", "# A\n\n## Flow\n\nThe deploy goes to staging. The deploy is checked.\n"),
        ("b.md", "", "", "# B\n\n## Notes\n\nDeploy runs on tags; deploy logs are kept.\n"),
        ("c.md", "", "", "# C\n\n## Tools\n\nArgo handles it.\n"),
        ("d.md", "", "", "# D\n\n## Tags\n\nDeploys are on tags.\n"),
    ]);
    let found = labels(&folder, "argo deploy", 3, Opts::at(day(TODAY)));
    assert!(found[0].ends_with("c.md § Tools"), "{found:?}");
}

#[test]
fn a_memory_kept_lately_counts_for_more_and_a_tie_is_broken_by_name() {
    let same = "# T\n\n## Setting\n\nThe cache setting is kept in the config file.\n";
    let (_d, folder) = corpus(&[
        ("old.md", "project", "2025-01-01", same),
        ("new.md", "project", "2026-12-19", same),
        ("zz.md", "project", "2026-12-19", same),
    ]);
    let found = labels(&folder, "cache setting", 3, Opts::at(day(TODAY)));
    assert_eq!(
        found.iter().map(|l| l.rsplit_once('/').map(|x| x.1.to_string()).unwrap_or_default()).collect::<Vec<_>>(),
        vec!["new.md § Setting", "zz.md § Setting", "old.md § Setting"]
    );
    // A day far on, the same boost is spent: the order is the tie-break's.
    let later = labels(&folder, "cache setting", 3, Opts::at(day("2040-01-01")));
    assert!(later[0].ends_with("new.md § Setting"), "{later:?}");
}

#[test]
fn what_the_person_corrected_counts_more_when_the_question_asks_how_things_are_done() {
    let same = "# T\n\n## Errors\n\nHandle errors with expect and a reason.\n";
    let (_d, folder) = corpus(&[("a.md", "reference", "2026-12-01", same), ("z.md", "feedback", "2026-12-01", same)]);
    let plain = labels(&folder, "handle errors with expect", 2, Opts::at(day(TODAY)));
    assert!(plain[0].contains("a.md"), "{plain:?}");
    let asked = labels(&folder, "always handle errors with expect", 2, Opts::at(day(TODAY)));
    assert!(asked[0].contains("z.md"), "{asked:?}");
}

#[test]
fn a_weak_match_is_given_to_the_models_own_search_and_not_to_a_short_message() {
    let (_d, folder) = corpus(&[("p.md", "", "", "# P\n\n## Lexer\n\nThe lexer treats tabs as one column.\n")]);
    let q = "what happens with tabs when the build runs on the weekly schedule";
    assert!(local::search_sections_at(&folder, false, q, &[], 3, Opts::at(day(TODAY))).is_empty());
    let weak = local::search_sections_at(&folder, false, q, &[], 3, Opts::at(day(TODAY)).partial(true));
    assert_eq!(weak.len(), 1);
    // A short message needs all its words, as before.
    assert!(
        local::search_sections_at(
            &folder,
            false,
            "tabs weekly",
            &[],
            3,
            Opts::at(day(TODAY)).strict(true).partial(true)
        )
        .is_empty()
    );
}

#[test]
fn a_front_matter_is_no_section_and_the_tag_is_part_of_the_snippet() {
    let (_d, folder) =
        corpus(&[("s.md", "feedback", "2026-12-17", "# Style\n\n## Comments\n\nComments say why, not what.\n")]);
    // Words of the front matter ("feedback") find nothing.
    assert!(labels(&folder, "feedback updated", 3, Opts::at(day(TODAY))).is_empty());
    let found = local::search_sections_at(&folder, false, "comments why", &[], 3, Opts::at(day(TODAY)));
    assert_eq!(found[0].tag, "(feedback, 3d ago)");
    assert_eq!(found[0].shown(), ".remember/s.md § Comments: (feedback, 3d ago) Comments say why, not what.");
    assert_eq!(found[0].plain(), ".remember/s.md § Comments: Comments say why, not what.");
    let long = format!("# L\n\n## Deployment\n\n{}\n", "deploy ".repeat(200));
    let (_d2, f2) = corpus(&[("l.md", "feedback", "2026-12-17", &long)]);
    let found = local::search_sections_at(&f2, false, "deployment", &[], 3, Opts::at(day(TODAY)));
    assert!(found[0].shown().chars().count() <= local::SNIPPET_CHARS);
}

fn dirs() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let d = tempfile::tempdir().expect("temp");
    let (c, data, repo) = (d.path().join("config"), d.path().join("data"), d.path().join("repo"));
    std::fs::create_dir_all(repo.join(".git")).expect("repo");
    (d, c, data, repo)
}

#[tokio::test]
async fn recalled_sections_carry_type_and_age_the_hint_and_are_given_once() {
    let (_d, config, data, repo) = dirs();
    std::fs::create_dir_all(repo.join(".remember")).expect("dir");
    std::fs::write(
        repo.join(".remember/style.md"),
        "---\ntype: feedback\nupdated: 2026-12-17\n---\n# Style\n\n## Errors\n\nNever unwrap in library code: use expect with a reason.\n",
    )
    .expect("w");
    let m = Memory::new(None, &repo, &config, &data, None);
    m.set_today(Some(day(TODAY)));
    let note = m.recall("should we unwrap errors in library code", 1_500).await.expect("found");
    assert!(note.starts_with(crate::SECTIONS_HEADING), "{note}");
    assert!(note.contains("- .remember/style.md § Errors: (feedback, 3d ago) Never unwrap"), "{note}");
    assert!(note.contains("memory is a hint from earlier work, so check what it names before relying on it"));
    // Given once, though the label would read the same: what is kept is the plain text.
    assert_eq!(m.recall("should we unwrap errors in library code", 1_500).await, None);
    // The model's own search strips the heading and keeps the labelled line.
    let m = Memory::new(None, &repo, &config, &data, None);
    m.set_today(Some(day(TODAY)));
    let body = m.recall_for_tool("unwrap library code", 6_000).await.expect("found");
    assert!(body.starts_with("- .remember/style.md § Errors: (feedback, 3d ago)"), "{body}");
}

#[tokio::test]
async fn the_files_lines_come_with_the_hint_in_their_heading() {
    let (_d, config, data, repo) = dirs();
    let m = Memory::new(None, &repo, &config, &data, None);
    m.files.add(false, "The parser fails on tab characters in headers").expect("add");
    let note = m.recall("why does the parser fail on tab characters", 1_500).await.expect("found");
    assert!(note.starts_with(crate::RECALL_HEADING));
    assert!(crate::RECALL_HEADING.contains("Memory is a hint from earlier work"));
    assert!(!crate::RECALL_HEADING.contains('\n'));
}

#[test]
fn what_comes_with_a_message_is_a_share_of_the_window() {
    let l = Limits::default();
    assert_eq!((l.recall(), l.index(), l.recall_count), (1_500, 12_000, 5), "an unknown window keeps today's");
    let small = Limits { window_tokens: 16_384, ..l };
    assert_eq!(small.recall(), 573);
    assert_eq!(small.index(), 5_734);
    let big = Limits { window_tokens: 262_144, ..l };
    assert_eq!((big.recall(), big.index()), (1_500, 12_000));
    // A setting raised is still held to its share, and a tiny window to the floors.
    assert_eq!(Limits { recall_chars: 20_000, window_tokens: 262_144, ..l }.recall(), 9_175);
    let tiny = Limits { window_tokens: 1_000, ..l };
    assert_eq!((tiny.recall(), tiny.index()), (400, 2_000));
}

#[tokio::test]
async fn a_message_to_a_small_window_gets_a_small_note_and_a_large_one_the_whole() {
    let (_d, config, data, repo) = dirs();
    std::fs::create_dir_all(repo.join(".remember")).expect("dir");
    let mut body = String::from("# Deploys\n");
    for i in 0..8 {
        body.push_str(&format!(
            "\n## Deploy step {i}\n\nDeploy step {i}: {}\n",
            "run the staging deploy and check the logs ".repeat(8)
        ));
    }
    std::fs::write(repo.join(".remember/deploy.md"), body).expect("w");
    let ask = "how do the staging deploy steps go";
    let m = Memory::new(None, &repo, &config, &data, None);
    m.set_limits(Limits { window_tokens: 16_384, ..Limits::default() });
    let small = m.recall(ask, 1_500).await.expect("found");
    assert!(small.len() <= 573, "{}", small.len());
    let m = Memory::new(None, &repo, &config, &data, None);
    m.set_limits(Limits { window_tokens: 262_144, ..Limits::default() });
    let big = m.recall(ask, 1_500).await.expect("found");
    assert!(big.len() > small.len() && big.len() <= 1_500, "{} {}", big.len(), small.len());
    // memory.recallCount limits the lines and sections.
    let m = Memory::new(None, &repo, &config, &data, None);
    m.set_limits(Limits { recall_count: 1, window_tokens: 262_144, ..Limits::default() });
    let one = m.recall(ask, 1_500).await.expect("found");
    assert_eq!(one.matches("\n- ").count(), 1, "{one}");
}

#[tokio::test]
async fn a_typed_section_is_still_given_on_a_small_window() {
    let (_d, config, data, repo) = dirs();
    std::fs::create_dir_all(repo.join(".remember")).expect("dir");
    let body = format!(
        "# Style\n\n## Errors\n\nNever unwrap in library code: {}\n",
        "use expect with a reason and say why. ".repeat(12)
    );
    std::fs::write(repo.join(".remember/style.md"), format!("---\ntype: feedback\nupdated: 2026-12-17\n---\n{body}"))
        .expect("w");
    let m = Memory::new(None, &repo, &config, &data, None);
    m.set_today(Some(day(TODAY)));
    m.set_limits(Limits { window_tokens: 16_384, ..Limits::default() });
    let note = m.recall("should we unwrap errors in library code", 1_500).await.expect("a section is given");
    assert!(note.len() <= 573 && note.contains("(feedback, 3d ago)") && note.contains('…'), "{} {note}", note.len());
}

#[tokio::test]
async fn a_raised_recall_chars_setting_gives_more_where_the_window_allows() {
    let (_d, config, data, repo) = dirs();
    {
        let m = Memory::new(None, &repo, &config, &data, None);
        for i in 0..6 {
            m.files
                .add(false, &format!("Deploy step {i}: {}", "run the staging deploy and check the logs ".repeat(8)))
                .expect("add");
        }
    }
    let ask = "how do the staging deploy steps go";
    let at = |chars: usize| {
        let (repo, config, data) = (repo.clone(), config.clone(), data.clone());
        async move {
            let m = Memory::new(None, &repo, &config, &data, None);
            m.set_limits(Limits { recall_chars: chars, window_tokens: 262_144, ..Limits::default() });
            m.recall(ask, 1_500).await.map(|n| n.len()).unwrap_or(0)
        }
    };
    // The caller's 1,500 no longer holds a raised setting back.
    assert!(at(3_000).await > at(1_500).await);
    // A setting under the floors is honoured.
    assert_eq!(Limits { recall_chars: 200, window_tokens: 1_000, ..Limits::default() }.recall(), 200);
    assert_eq!(Limits { index_chars: 1_000, window_tokens: 1_000, ..Limits::default() }.index(), 1_000);
}

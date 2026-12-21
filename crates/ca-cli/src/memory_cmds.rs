//! The parts of `/memory` that look at memory as a whole: `search`, `stats`, `export` and `import`. The work is
//! `ca_memory::share`'s; this is what the terminal says and the files it reads and writes.

use std::path::{Path, PathBuf};

use ca_memory::share::{self, Record};

use crate::ui::Ui;

/// How many results a search shows.
const SHOWN: usize = 15;

/// What a memory subcommand says, or `None` when `rest` is none of these (the caller's own arms follow).
pub async fn run(m: &ca_memory::Memory, root: &Path, rest: &str, ui: Ui) -> Option<String> {
    let (sub, arg) = match rest.split_once(char::is_whitespace) {
        Some((s, a)) => (s, a.trim()),
        None => (rest.trim(), ""),
    };
    Some(match sub {
        "search" => search(m, arg, ui),
        "stats" => stats(m),
        "export" => export(m, arg, root),
        "import" => import(m, arg, root).await,
        _ => return None,
    })
}

fn line(r: &Record, ui: Ui) -> String {
    let kind = if r.kind.is_empty() { String::new() } else { format!(", {}", r.kind) };
    let text: String = r.text.chars().take(200).collect();
    format!("  {text}  {}", ui.dim(&format!("({}{kind}{})", r.scope, if r.pinned { ", pinned" } else { "" })))
}

fn search(m: &ca_memory::Memory, q: &str, ui: Ui) -> String {
    if q.is_empty() {
        return "/memory search WORDS: the memories that bear on them.".into();
    }
    let found = m.search(q, SHOWN);
    if found.is_empty() {
        return format!("Nothing remembered bears on \"{q}\".");
    }
    let mut out = vec![format!("{} found for \"{q}\":", found.len())];
    out.extend(found.iter().map(|r| line(r, ui)));
    out.join("\n")
}

/// The sizes the files may reach, as the memory keeps them.
fn stats(m: &ca_memory::Memory) -> String {
    let s = m.stats();
    let mut out = vec![if s.online {
        "Memory: Arena's, and this machine's files.".to_string()
    } else {
        "Memory: this machine's files (Arena has not answered).".to_string()
    }];
    out.push(format!("  person {}, project {}, company {}", s.person, s.project, s.company));
    out.push(format!(
        "  lines on this machine: {} ({} characters; the prompt takes {} of each file)",
        s.lines,
        s.line_chars,
        ca_memory::local::MAX_CHARS
    ));
    out.push(format!(
        "  .remember/: {} bullets in {} files, {} characters (the capture stops adding at {}); MEMORY.md {} (the prompt takes {})",
        s.bullets,
        s.files,
        s.remember_chars,
        ca_memory::auto::TOTAL_CAP,
        s.main_chars,
        m.limits().index()
    ));
    out.push(match s.recall_ms {
        Some(ms) => format!("  the last recall took {ms} ms"),
        None => "  no recall yet this session".into(),
    });
    out.join("\n")
}

fn resolve(root: &Path, arg: &str) -> PathBuf {
    let p = Path::new(arg);
    if p.is_absolute() { p.to_path_buf() } else { root.join(p) }
}

fn export(m: &ca_memory::Memory, arg: &str, root: &Path) -> String {
    let all: Vec<Record> = m.records().into_iter().filter(|r| r.scope != "company").collect();
    if all.is_empty() {
        return "Nothing to export.".into();
    }
    let md = share::export_markdown(&all);
    if arg.is_empty() {
        return md.trim_end().to_string();
    }
    let path = resolve(root, arg);
    if path.exists() {
        return format!("{} is there already: give another name, nothing was written.", path.display());
    }
    if path.extension().is_none_or(|e| e != "md") {
        return "The file is a Markdown file: /memory export NAME.md".into();
    }
    match std::fs::write(&path, md) {
        Ok(()) => {
            format!("Exported {} memories to {} (the company's are Arena's, and not in it).", all.len(), path.display())
        }
        Err(e) => format!("Could not write {}: {e}", path.display()),
    }
}

async fn import(m: &ca_memory::Memory, arg: &str, root: &Path) -> String {
    if arg.is_empty() {
        return "/memory import PATH.md (or a folder of them): adds what is not remembered yet.".into();
    }
    let path = resolve(root, arg);
    let files = share::markdown_in(&path);
    if files.is_empty() {
        return format!("No Markdown file at {}.", path.display());
    }
    let mut imported = Vec::new();
    for f in &files {
        match std::fs::read_to_string(f) {
            Ok(t) => imported.extend(share::parse_file(&t)),
            Err(e) => return format!("Could not read {}: {e}", f.display()),
        }
    }
    let total = imported.len();
    let (added, there, refused) = m.import_records(&imported).await;
    format!(
        "Read {total} memories from {} file(s): {added} added, {there} there already, {refused} left out (a secret, an instruction or too long).",
        files.len()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ui() -> Ui {
        Ui::new(false, true)
    }

    fn memory(dir: &Path) -> ca_memory::Memory {
        let repo = dir.join("repo");
        std::fs::create_dir_all(repo.join(".git")).expect("repo");
        let m = ca_memory::Memory::new(None, &repo, &dir.join("config"), &dir.join("data"), None);
        m.files.add(false, "The tests run with cargo nextest").expect("add");
        m.files.add(true, "Answers in short sentences").expect("add");
        std::fs::create_dir_all(repo.join(".remember")).expect("dir");
        std::fs::write(repo.join(".remember/deploy.md"), "# Deploy\n\n- Staging deploys go through argo.\n")
            .expect("w");
        m
    }

    #[tokio::test]
    async fn the_subcommands_are_told_apart_and_the_rest_is_left_to_memory() {
        let d = tempfile::tempdir().expect("temp");
        let m = memory(d.path());
        for rest in ["", "forget 1", "forgotten", "searching"] {
            assert_eq!(run(&m, d.path(), rest, ui()).await, None, "{rest:?}");
        }
        assert!(run(&m, d.path(), "search", ui()).await.expect("usage").contains("/memory search WORDS"));
        assert!(run(&m, d.path(), "import", ui()).await.expect("usage").contains("/memory import PATH.md"));
    }

    #[tokio::test]
    async fn search_lists_what_bears_on_the_words_and_says_when_nothing_does() {
        let d = tempfile::tempdir().expect("temp");
        let m = memory(d.path());
        let out = run(&m, d.path(), "search how do staging deploys go", ui()).await.expect("said");
        assert!(
            out.starts_with(
                "1 found for \"how do staging deploys go\":\n  Staging deploys go through argo.  (remember)"
            ),
            "{out}"
        );
        let none = run(&m, d.path(), "search kubernetes", ui()).await.expect("said");
        assert_eq!(none, "Nothing remembered bears on \"kubernetes\".");
    }

    #[tokio::test]
    async fn stats_counts_and_names_the_caps() {
        let d = tempfile::tempdir().expect("temp");
        let m = memory(d.path());
        let out = run(&m, d.path(), "stats", ui()).await.expect("said");
        assert!(out.contains("person 1, project 1, company 0"), "{out}");
        assert!(out.contains("lines on this machine: 2"), "{out}");
        assert!(out.contains(".remember/: 1 bullets in 1 files"), "{out}");
        assert!(
            out.contains("(the capture stops adding at 60000)") && out.contains("no recall yet this session"),
            "{out}"
        );
    }

    #[tokio::test]
    async fn export_to_a_file_and_import_into_a_new_project_round_trips_and_never_overwrites() {
        let d = tempfile::tempdir().expect("temp");
        let m = memory(d.path());
        let said = run(&m, d.path(), "export mem.md", ui()).await.expect("said");
        assert!(said.starts_with("Exported 3 memories to "), "{said}");
        let md = std::fs::read_to_string(d.path().join("mem.md")).expect("file");
        assert!(md.contains("scope: person\n") && md.contains("scope: remember\n"), "{md}");
        // A file there is never overwritten; a name that is no Markdown file is refused.
        assert!(run(&m, d.path(), "export mem.md", ui()).await.expect("said").contains("is there already"));
        assert!(run(&m, d.path(), "export mem.txt", ui()).await.expect("said").contains("Markdown file"));
        // Printed when no file is given.
        assert!(run(&m, d.path(), "export", ui()).await.expect("said").starts_with("---\nname: "));
        // Another project reads it back, once.
        let d2 = tempfile::tempdir().expect("temp");
        let other = memory_empty(d2.path());
        let into = run(&other, d.path(), "import mem.md", ui()).await.expect("said");
        assert!(into.contains("3 added, 0 there already, 0 left out"), "{into}");
        let again = run(&other, d.path(), "import mem.md", ui()).await.expect("said");
        assert!(again.contains("0 added, 3 there already"), "{again}");
        assert!(
            run(&other, d.path(), "import nothing.md", ui()).await.expect("said").starts_with("No Markdown file at")
        );
    }

    fn memory_empty(dir: &Path) -> ca_memory::Memory {
        let repo = dir.join("repo");
        std::fs::create_dir_all(repo.join(".git")).expect("repo");
        ca_memory::Memory::new(None, &repo, &dir.join("config"), &dir.join("data"), None)
    }
}

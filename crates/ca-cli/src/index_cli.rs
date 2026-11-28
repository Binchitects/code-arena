//! The folder's code index from the command line (`code-arena index`, `code-arena search WORDS…`) and in a
//! conversation (`/index`, `/index off|on|rebuild`).

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use ca_tools::code_index::{self, CodeIndex};

use crate::app::App;

/// The index of the folder Code Arena runs in (`--cwd`, or this one): its project's root, kept in the data folder.
fn of(app: &App, cwd: Option<&Path>) -> anyhow::Result<Arc<CodeIndex>> {
    let cwd = match cwd {
        Some(c) => c.to_path_buf(),
        None => std::env::current_dir()?,
    };
    let ws = ca_workspace::Workspace::open(&cwd, &[]).map_err(|e| anyhow::anyhow!("{}: {e}", cwd.display()))?;
    Ok(code_index::shared(ws.root(), Some(&app.paths.data)))
}

/// What an index holds, in a line.
pub fn describe(ix: &CodeIndex) -> String {
    let s = ix.state();
    let n = |n: usize, one: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") };
    let mut out = format!("The code index has {} and {}", n(s.files, "file"), n(s.symbols, "symbol"));
    if let Some(f) = ix.file() {
        out.push_str(&format!(", kept in {}", f.display()));
    }
    out.push('.');
    if !s.whole {
        out.push_str(" It is still reading the folder.");
    }
    if s.off {
        out.push_str(" It is off for this session (/index on turns it on).");
    }
    out
}

/// `code-arena index [--rebuild]`.
pub fn index(app: &App, cwd: Option<&Path>, rebuild: bool) -> anyhow::Result<i32> {
    let ix = of(app, cwd)?;
    let began = Instant::now();
    let s = if rebuild { ix.rebuild() } else { ix.sync(None) };
    let took = began.elapsed().as_secs_f64();
    let what = if s.changed { "brought up to date" } else { "already up to date" };
    println!("{} ({what} in {took:.1} s)", describe(&ix));
    Ok(0)
}

/// `code-arena search WORDS… [--limit N]`.
pub fn search(app: &App, cwd: Option<&Path>, q: &str, limit: Option<usize>) -> anyhow::Result<i32> {
    let ix = of(app, cwd)?;
    ix.sync(None);
    let limit = limit.unwrap_or(20).clamp(1, 1000);
    println!("{}", ix.with(|files| code_index::tools::search_text(files, q, limit)));
    Ok(0)
}

/// `/index`: what it holds; `off` and `on` for this session; `rebuild` reads the folder again whole.
pub fn command(rest: &str, ix: Option<&Arc<CodeIndex>>) -> String {
    let Some(ix) = ix else { return "This session has no code index.".into() };
    match rest.trim() {
        "" => describe(ix),
        "off" => {
            ix.set_off(true);
            "The code index is off for this session: it is not brought up to date, and the code tools say so (/index on turns it on).".into()
        }
        "on" => {
            ix.set_off(false);
            ix.sync(None);
            format!("The code index is on. {}", describe(ix))
        }
        "rebuild" => {
            ix.set_off(false);
            ix.rebuild();
            format!("Read again whole. {}", describe(ix))
        }
        other => format!("/index takes off, on or rebuild, not {other:?}."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_slash_command_turns_it_off_on_and_rebuilds_it() {
        let d = tempfile::tempdir().expect("temp");
        std::fs::write(d.path().join("a.py"), "def go():\n    pass\n").expect("w");
        let ix = Arc::new(CodeIndex::new(d.path(), None));
        assert_eq!(command("", None), "This session has no code index.");
        assert!(command("rebuild", Some(&ix)).ends_with("The code index has 1 file and 1 symbol."));
        assert!(command("off", Some(&ix)).starts_with("The code index is off") && ix.is_off());
        assert!(describe(&ix).ends_with("(/index on turns it on)."));
        assert!(command("on", Some(&ix)).starts_with("The code index is on.") && !ix.is_off());
        assert!(command("wipe", Some(&ix)).starts_with("/index takes off, on or rebuild"));
    }
}

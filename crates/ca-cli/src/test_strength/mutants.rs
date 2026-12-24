//! Small faults put into the changed lines by a tool the person has installed (cargo-mutants, Stryker or mutmut), in
//! the worktree, for a while at most: those that no test noticed, a line each.

use std::path::Path;
use std::time::Duration;

use ca_agent::worktree::apart::{Apart, Ran, may_run, tail};
use ca_tools::commits::git;
use ca_workspace::Workspace;
use serde_json::Value;

use crate::aside::Desk;
use crate::forge::run::find;

/// The change, for a tool that reads it as a patch.
const PATCH: &str = ".code-arena-change.diff";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    CargoMutants,
    Stryker,
    Mutmut,
}

/// The tools that are installed and have something to do in these files.
pub async fn installed(apart: &Apart, ws: &Workspace, paths: &[&str], desk: &Desk<'_>) -> Vec<Tool> {
    let path = crate::pull_request::search_path();
    let any = |ends: &[&str]| paths.iter().any(|p| p.rsplit_once('.').is_some_and(|(_, e)| ends.contains(&e)));
    let mut all = Vec::new();
    if any(&["rs"]) && apart.top().join("Cargo.toml").is_file() && find("cargo-mutants", &path).is_some() {
        all.push(Tool::CargoMutants);
    }
    if any(&["js", "jsx", "mjs", "ts", "tsx"]) && ws.root().join("node_modules/@stryker-mutator/core").is_dir() {
        all.push(Tool::Stryker);
    }
    if any(&["py"]) && find("mutmut", &path).is_some() {
        all.push(Tool::Mutmut);
    }
    if desk.stop.asked() { vec![] } else { all }
}

impl Tool {
    pub fn name(self) -> &'static str {
        match self {
            Tool::CargoMutants => "cargo-mutants",
            Tool::Stryker => "Stryker",
            Tool::Mutmut => "mutmut",
        }
    }

    /// The faults that no test noticed, and whether it got through all it had to try.
    pub async fn run(
        self,
        apart: &Apart,
        base: &str,
        paths: &[&str],
        time: Duration,
        desk: &Desk<'_>,
    ) -> Result<(Vec<String>, bool), String> {
        let top = apart.top();
        // Files git does not track yet are part of the change.
        let mut args = vec!["--literal-pathspecs", "add", "-N", "--"];
        args.extend(paths.iter().filter(|p| top.join(p).exists()));
        git(top, &args, None).await?;
        // As these tools read it, whatever the person's git is set to.
        let mut args = vec!["--literal-pathspecs", "diff", "--no-ext-diff", "--no-textconv", "--no-color"];
        args.extend(["--src-prefix=a/", "--dst-prefix=b/", "--diff-filter=d", base, "--"]);
        args.extend(paths);
        let diff = git(top, &args, None).await?;
        if diff.is_empty() {
            return Err("no line of the change is there to try".into());
        }
        std::fs::write(top.join(PATCH), &diff).map_err(|e| e.to_string())?;
        let go = |command: String, time| async move {
            may_run(apart.inside(), &command).await.map_err(|why| format!("not run, {why}"))?;
            desk.tell(&format!("Running `{command}`, for {} minutes at most.", time_words(time)));
            Ok::<Ran, String>(apart.run(&command, time, true, &desk.stop).await)
        };
        match self {
            Tool::CargoMutants => {
                let out = ".code-arena-mutants";
                let command = format!("cargo mutants --in-place --no-shuffle --in-diff {PATCH} -o {out}");
                let ran = go(command, time).await?;
                let kept = top.join(out).join("mutants.out");
                let missed = std::fs::read_to_string(kept.join("missed.txt"));
                let missed = missed.map_err(|_| failed(&ran))?;
                // Its own count of what it had to do is written before it begins, and each one's end after.
                let ended = kept.join("outcomes.json");
                let whole = std::fs::read(ended).ok().and_then(|t| serde_json::from_slice::<Value>(&t).ok());
                let whole = whole.is_some_and(|v| v["end_time"].is_string()) || matches!(ran, Ran::Passed(_));
                Ok((lines(&missed), whole))
            }
            Tool::Stryker => {
                let command = stryker_command(&ranges(&diff))?;
                let report = top.join("reports/mutation/mutation.json");
                // One of an earlier run, where the project keeps it.
                let _ = std::fs::remove_file(&report);
                let ran = go(command, time).await?;
                let said = std::fs::read(report).map_err(|_| failed(&ran))?;
                let said = serde_json::from_slice(&said).map_err(|e| format!("its report could not be read ({e})"))?;
                Ok((stryker(&said), true))
            }
            Tool::Mutmut => {
                let version = match go("mutmut --version".into(), Duration::from_secs(60)).await? {
                    Ran::Passed(t) => t,
                    r => return Err(failed(&r)),
                };
                if !version.contains(" 2.") {
                    return Err(
                        "this version cannot be held to the changed lines (one of 2.x can), so it was not run".into()
                    );
                }
                let ran = go(format!("mutmut run --no-progress --use-patch-file {PATCH}"), time).await?;
                let Ran::Passed(ids) = go("mutmut result-ids survived".into(), Duration::from_secs(60)).await? else {
                    return Err(failed(&ran));
                };
                // All in one command, so that the person is asked once.
                let ids = ids.split_whitespace().filter(|i| i.chars().all(|c| c.is_ascii_digit()));
                let show: Vec<String> = ids.take(100).map(|id| format!("mutmut show {id}")).collect();
                let mut out = Vec::new();
                if !show.is_empty() {
                    match go(show.join(" && "), Duration::from_secs(300)).await? {
                        Ran::Stopped => return Err("it was stopped".into()),
                        r => out.extend(patches(r.text()).iter().filter_map(|p| one_change(p))),
                    }
                    if out.is_empty() {
                        return Err(format!("{} faults were not noticed, and it did not show them", show.len()));
                    }
                }
                Ok((out, !ran.text().starts_with("Stopped after ")))
            }
        }
    }
}

fn time_words(t: Duration) -> u64 {
    t.as_secs().div_ceil(60)
}

fn failed(ran: &Ran) -> String {
    let last = tail(ran.text(), 2000).lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("it was stopped");
    format!("it said nothing of the lines ({})", last.chars().take(200).collect::<String>())
}

fn lines(text: &str) -> Vec<String> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| l.chars().take(200).collect()).collect()
}

/// The lines a patch adds or changes, by file: its first and last.
fn ranges(diff: &str) -> Vec<(String, u64, u64)> {
    let mut out: Vec<(String, u64, u64)> = Vec::new();
    let (mut path, mut at) = (String::new(), 0);
    let mut within = false;
    for l in diff.lines() {
        if let Some(p) = l.strip_prefix("+++ b/").filter(|_| !within) {
            path = p.trim_end_matches('\t').to_string();
        } else if let Some(h) = l.strip_prefix("@@ ") {
            let new = h.split('+').nth(1).unwrap_or("");
            at = new.split([',', ' ']).next().and_then(|n| n.parse().ok()).unwrap_or(0);
            within = true;
        } else if l.starts_with("diff --git ") {
            within = false;
        } else if within && l.starts_with('+') {
            match out.last_mut() {
                Some((p, _, end)) if *p == path && *end + 1 == at => *end = at,
                _ => out.push((path.clone(), at, at)),
            }
            at += 1;
        } else if within && l.starts_with(' ') {
            at += 1;
        }
    }
    out
}

/// The command that tries these lines alone. A name that the shell or Stryker would read as something else is refused.
fn stryker_command(ranges: &[(String, u64, u64)]) -> Result<String, String> {
    let plain = |c: char| c.is_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | '+' | '@' | ' ' | '~' | '=');
    if let Some((p, ..)) = ranges.iter().find(|(p, ..)| !p.chars().all(plain)) {
        return Err(format!("the name of {p} cannot be given to it, so it was not run"));
    }
    if ranges.is_empty() {
        return Err("no line of the change is there to try".into());
    }
    let ranges: Vec<String> = ranges.iter().map(|(p, a, b)| format!("{p}:{a}-{b}")).collect();
    Ok(format!("npx --no-install stryker run --reporters json --mutate \"{}\"", ranges.join(",")))
}

fn stryker(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for (path, f) in v["files"].as_object().into_iter().flatten() {
        for m in f["mutants"].as_array().into_iter().flatten() {
            if !matches!(m["status"].as_str(), Some("Survived" | "NoCoverage")) {
                continue;
            }
            let new = m["replacement"].as_str().or(m["mutatorName"].as_str()).unwrap_or("another text");
            let new: String = new.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect();
            out.push(format!("{path}:{}: replaced with {new}", m["location"]["start"]["line"]));
        }
    }
    out
}

/// Patches that follow each other, one by one.
fn patches(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut all: Vec<String> = Vec::new();
    for (n, l) in lines.iter().enumerate() {
        if l.starts_with("--- ") && lines.get(n + 1).is_some_and(|l| l.starts_with("+++ ")) {
            all.push(String::new());
        }
        if let Some(p) = all.last_mut() {
            p.push_str(l);
            p.push('\n');
        }
    }
    all
}

/// A patch of one changed line, as a line.
fn one_change(patch: &str) -> Option<String> {
    let path = patch.lines().find_map(|l| l.strip_prefix("+++ "))?.trim();
    let path = Path::new(path.strip_prefix("b/").unwrap_or(path)).display().to_string();
    let added = patch.lines().find(|l| l.starts_with('+') && !l.starts_with("+++"))?;
    let (_, line, _) =
        ranges(&patch.replacen("+++ ", "+++ b/", usize::from(!patch.contains("+++ b/")))).into_iter().next()?;
    Some(format!("{path}:{line}: replaced with {}", added[1..].trim().chars().take(120).collect::<String>()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1,3 +1,5 @@\n one\n-two\n+2\n+3\n four\n+5\ndiff --git a/b.py b/b.py\n--- /dev/null\n+++ b/b.py\n@@ -0,0 +1 @@\n+x = 1\n";

    #[test]
    fn a_patchs_new_lines_by_file() {
        let all = [("src/a.ts", 2, 3), ("src/a.ts", 5, 5), ("b.py", 1, 1)];
        assert_eq!(ranges(DIFF), all.map(|(p, a, b)| (p.to_string(), a, b)));
    }

    #[test]
    fn a_name_that_a_shell_would_run_is_not_given_to_it() {
        let of = |p: &str| stryker_command(&[(p.to_string(), 2, 3)]);
        assert!(of("src/a b.ts").is_ok_and(|c| c.ends_with("--mutate \"src/a b.ts:2-3\"")));
        for p in ["$(id).ts", "a`id`.ts", "a\";id;\".ts", "%PATH%.ts", "a,b.ts", "[id].ts"] {
            assert!(of(p).is_err(), "{p}");
        }
        // With no line named it would try them all.
        assert!(stryker_command(&[]).is_err());
    }

    #[test]
    fn what_survived_is_a_line_each() {
        let v = serde_json::json!({"files": {"src/a.ts": {"mutants": [
            {"status": "Survived", "replacement": "a -\n b", "location": {"start": {"line": 2}}},
            {"status": "Killed", "replacement": "x", "location": {"start": {"line": 3}}}]}}});
        assert_eq!(stryker(&v), ["src/a.ts:2: replaced with a - b"]);
        let shown = "--- a.py\n+++ a.py\n@@ -1,3 +1,3 @@\n def add(a, b):\n-    return a + b\n+    return a - b\n \n";
        assert_eq!(one_change(shown).as_deref(), Some("a.py:2: replaced with return a - b"));
        assert_eq!(one_change("nothing"), None);
        let two = patches(&format!("a word before\n{shown}\n{}", shown.replace("a.py", "b.py")));
        let two: Vec<_> = two.iter().filter_map(|p| one_change(p)).collect();
        assert_eq!(two, ["a.py:2: replaced with return a - b", "b.py:2: replaced with return a - b"]);
        assert_eq!(
            lines("src/lib.rs:2:5: replace add -> i32 with 0\n\n"),
            ["src/lib.rs:2:5: replace add -> i32 with 0"]
        );
    }
}

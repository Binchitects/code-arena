//! A `gh` or `glab` for the tests of a request that is read and reviewed: it answers each question by the words in
//! it, from files beside it, and writes down what it is sent. It reaches nothing. Unix only, being a shell script;
//! what is done with its answers has tests of its own that run everywhere.

use std::cell::Cell;
use std::path::PathBuf;

use serde_json::Value;

pub struct StandIn {
    dir: tempfile::TempDir,
    rules: Cell<usize>,
}

const SCRIPT: &str = r#"#!/bin/sh
D="$(dirname "$0")"
printf '%s\n' "$*" >> "$D/calls"
case "$*" in
  *"--input -"*) { printf '%s\t' "$*"; cat; echo; } >> "$D/sent" ;;
esac
for R in "$D"/rules/*; do
  W="$(cat "$R/words")"
  case "$*" in
    *"$W"*)
      cat "$R/answer"
      if [ -f "$R/said" ]; then cat "$R/said" >&2; exit 1; fi
      exit 0 ;;
  esac
done
echo "nothing is known of: $*" >&2
exit 1
"#;

impl StandIn {
    pub fn new(program: &str) -> StandIn {
        let dir = tempfile::tempdir().expect("temp");
        std::fs::create_dir(dir.path().join("rules")).expect("rules");
        let draft = dir.path().join("draft");
        std::fs::write(&draft, SCRIPT).expect("script");
        // Written by a process of its own: a file this one writes may still be open in a child another test starts,
        // and running it is then refused as busy.
        let copied = std::process::Command::new("sh")
            .args(["-c", r#"cat "$0" > "$1" && chmod 755 "$1""#])
            .args([&draft, &dir.path().join(program)])
            .status();
        assert!(copied.expect("sh").success(), "the stand-in was not written");
        StandIn { dir, rules: Cell::new(0) }
    }

    /// What a call with these words in it is answered with. A later one goes before those given earlier.
    pub fn on(&self, words: &str, answer: &Value) -> &StandIn {
        self.raw(words, &answer.to_string(), None)
    }

    /// Such a call is refused: the forge's own answer, and what the program says of it.
    pub fn refuses(&self, words: &str, answer: &Value, said: &str) -> &StandIn {
        self.raw(words, &answer.to_string(), Some(said))
    }

    pub fn raw(&self, words: &str, answer: &str, said: Option<&str>) -> &StandIn {
        self.rules.set(self.rules.get() + 1);
        let rule = self.dir.path().join(format!("rules/{:04}", 9999 - self.rules.get()));
        std::fs::create_dir(&rule).expect("rule");
        std::fs::write(rule.join("answer"), answer).expect("answer");
        if let Some(said) = said {
            std::fs::write(rule.join("said"), said).expect("said");
        }
        std::fs::write(rule.join("words"), words).expect("words");
        self
    }

    pub fn calls(&self) -> Vec<String> {
        let all = std::fs::read_to_string(self.dir.path().join("calls")).unwrap_or_default();
        all.lines().map(str::to_string).collect()
    }

    /// What was sent, but for questions (GitHub's `graphql`): how, and where to, and what.
    pub fn sent(&self) -> Vec<(String, Value)> {
        let all = std::fs::read_to_string(self.dir.path().join("sent")).unwrap_or_default();
        all.lines()
            .filter_map(|l| l.split_once('\t'))
            .map(|(call, body)| {
                let words: Vec<&str> = call.split(' ').collect();
                let method = words.iter().position(|w| *w == "--method").and_then(|i| words.get(i + 1));
                (format!("{} {}", method.unwrap_or(&""), words.last().unwrap_or(&"")), body)
            })
            .filter(|(call, _)| call != "POST graphql")
            .map(|(call, body)| (call, serde_json::from_str(body).expect("json")))
            .collect()
    }

    pub fn folder(&self) -> PathBuf {
        self.dir.path().to_path_buf()
    }
}

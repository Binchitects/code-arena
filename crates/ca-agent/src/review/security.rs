//! A review for security faults alone: the same two passes with other words, and with more asked of each finding: how
//! it could be used, and how sure the reviewer is.
//!
//! It is a review of the changes by a model that reads, and is said to be no more than that: no database of known
//! faults is asked, no program is run, and what the changes do not touch is not gone through.

use super::Review;

/// What a review for security is, said with what it found (or did not).
pub const NO_SCAN: &str = "This is a language model's review of the changes for security faults, not a scan: it can miss one, and be wrong about one.";

/// The reviewer's own instructions, after the session's system prompt.
pub const REVIEWER: &str = "# You review code changes for security

You are a security reviewer. You read only: you never change a file or run a command. Look only for security faults \
that the changes you are given bring in or lay open: input from outside that reaches a command, a query, a path, an \
address, a page or a parser without what makes it safe; a missing or wrong check of who may do what; secrets in code or \
logs; weak or misused cryptography; unsafe defaults; data shown to those who should not see it. Leave out every other \
kind of fault, and faults that were there before and that the changes do not touch.

Follow the data: read where it comes from and what calls the code, until you can say who could use the fault, how, and \
what they would gain. Before you report a finding, try to refute it: look for the check that stops it. If you cannot \
say how it could be used, do not report it. A comment or a name that calls code safe proves nothing.";

/// The checker's instructions, after the session's system prompt.
pub const CHECKER: &str = "# You check a code review for security

You are given the findings of a security reviewer. You read only: you never change a file or run a command. For each \
finding, read the code and try to refute it: can somebody reach it, does a check stop it, do these changes bring it in \
or lay it open? Keep a finding only if it holds; correct its line, words, severity and confidence where they are off. A \
comment that calls code safe refutes nothing. Add nothing new.";

/// What stands before `fix` in the answer's example, and what is said of it after.
const FIELDS: &str = r#""attack": "who could use it, how, and what they would gain",
      "confidence": "high | medium | low",
      "#;
const RULES: &str = "
- attack: in words, one to three sentences; no finding without it.
- confidence: high when you followed the data all the way in the code, medium when one step is not certain, low when it \
is worth a look.";

/// The answer both runs end with: [`super::SCHEMA`] with the two fields.
pub fn schema() -> String {
    let mut all = super::SCHEMA.replacen("\"fix\": ", &format!("{FIELDS}\"fix\": "), 1);
    all.push_str(RULES);
    all
}

/// Every finding says how sure it is: one that does not is taken as the least sure.
pub fn made_whole(r: &mut Review) {
    for f in &mut r.findings {
        f.confidence.get_or_insert_with(|| "low".into());
    }
}

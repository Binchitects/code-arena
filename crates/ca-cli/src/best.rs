//! `/best N TASK` and `code-arena best N "TASK"`: the tries (`ca_agent::best`) as the person sees them: what it may
//! take, a table of what came of each, the question which one they want, and what is in the folder then.

use std::time::Instant;

use ca_agent::best::{self as tries, Check, HOW, Round, Try};
use ca_agent::worktree::apart::{Back, turn_begins};
use ca_agent::worktree::shown;
use ca_llm::money::Money;

use crate::aside::{Desk, Ended, flags};
use crate::cost;
use crate::forge::visible;
use crate::run::{LIMIT, took_words};
use crate::ui::short;

/// The most files named of one try.
const NAMED: usize = 6;

/// What the person asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Asked {
    pub what: tries::Asked,
    /// The best is put into the folder without a question, unless it failed the check or changed nothing.
    pub take_best: bool,
    pub most: Option<Money>,
}

impl Asked {
    pub fn read(words: &str) -> Result<Asked, String> {
        let (mut n, mut all, mut take_best, mut most) = (None, false, false, None);
        let task = flags(words, |word, next| {
            match word {
                "--all" => all = true,
                "--take-best" => take_best = true,
                "--max-cost" => {
                    most = Some(cost::amount(next, "--max-cost")?);
                    return Ok(2);
                }
                _ if n.is_none() => n = Some(word.parse::<usize>().map_err(|_| HOW.to_string())?),
                _ => return Ok(0),
            }
            Ok(1)
        })?;
        Ok(Asked { what: tries::Asked::new(n.ok_or(HOW)?, all, task)?, take_best, most })
    }
}

/// A line of a table, cell by cell.
pub type Row = Vec<String>;

/// Columns of plain text, as wide as what is in them.
pub fn columns(rows: &[Row]) -> String {
    let wide = |i: usize| rows.iter().filter_map(|r| r.get(i)).map(|c| c.chars().count()).max().unwrap_or(0);
    let widths: Vec<usize> = (0..rows.iter().map(Vec::len).max().unwrap_or(0)).map(wide).collect();
    let line = |r: &Row| {
        let cells: Vec<String> = r.iter().zip(&widths).map(|(c, w)| format!("{c:<w$}")).collect();
        cells.join("  ").trim_end().to_string()
    };
    rows.iter().map(line).collect::<Vec<_>>().join("\n")
}

fn found_words((errors, warnings, rest): (usize, usize, usize)) -> String {
    let n = |n: usize, one: &str| (n > 0).then(|| format!("{n} {one}{}", if n == 1 { "" } else { "s" }));
    let all: Vec<String> =
        [n(errors, "error"), n(warnings, "warning"), n(rest, "remark")].into_iter().flatten().collect();
    if all.is_empty() { "nothing found".into() } else { all.join(", ") }
}

/// The tries, the best first, a row each, then what each changed and what went wrong.
fn table(r: &Round, currency: &str) -> String {
    let priced = r.tries.iter().any(|t| cost::words(&t.cost, currency).is_some());
    let reviewed = r.tries.iter().any(|t| t.found.is_some());
    let mut head: Row = ["try", "check", "files", "lines", "tokens", "time"].map(String::from).to_vec();
    head.extend(priced.then(|| "cost".to_string()));
    head.extend(reviewed.then(|| "review".to_string()));
    let mut rows = vec![head];
    for t in &r.tries {
        let mut row = vec![
            t.number.to_string(),
            t.outcome().trim_start_matches("check ").to_string(),
            t.changed.len().to_string(),
            format!("+{} -{}", t.lines.0, t.lines.1),
            short(t.used.usage.prompt + t.used.usage.completion),
            took_words(t.took.as_millis() as u64),
        ];
        if priced {
            row.push(cost::words(&t.cost, currency).unwrap_or_else(|| "not known".into()));
        }
        if reviewed {
            row.push(t.found.map(found_words).unwrap_or_default());
        }
        rows.push(row);
    }
    let mut out = columns(&rows);
    for t in &r.tries {
        out.push_str(&format!("\n\nTry {}{}", t.number, about(t)));
    }
    if r.reviews.requests > 0 {
        let used = r.reviews.usage;
        out.push_str(&format!("\n\nThe reviews took {} tokens more.", short(used.prompt + used.completion)));
    }
    out
}

fn about(t: &Try) -> String {
    let mut files: Vec<String> = t.changed.iter().take(NAMED).map(|c| shown(&c.path)).collect();
    if t.changed.len() > NAMED {
        files.push(format!("and {} more", t.changed.len() - NAMED));
    }
    let mut out = if files.is_empty() { " changed no file.".into() } else { format!(": {}", files.join(", ")) };
    let first =
        |s: &str| s.lines().find(|l| !l.trim().is_empty()).map(|l| l.trim().chars().take(300).collect::<String>());
    if let Some(said) = first(&t.said) {
        out.push_str(&format!("\n  It says: {said}"));
    }
    if let Some(why) = t.trouble.as_deref().and_then(first) {
        out.push_str(&format!("\n  It did not end well: {why}"));
    }
    if let Check::Failed(said) = &t.check {
        let end: Vec<&str> = said.lines().rev().take(4).collect();
        for l in end.iter().rev() {
            out.push_str(&format!("\n  | {}", l.chars().take(200).collect::<String>()));
        }
    }
    out
}

pub async fn run(asked: Asked, desk: &mut Desk<'_>) -> Result<Ended, String> {
    if let Some(why) = desk.no_model().await {
        return Err(why);
    }
    let _limited = desk.limit(asked.most)?;
    let crew = desk.crew()?;
    let began = Instant::now();
    tries::ready(&crew).await?;
    desk.ui.say(&asked.what.takes());
    let ui = desk.ui;
    let round = tries::run(&crew, &asked.what, &desk.stop, &|l| ui.say(&ui.dim(&visible(&l)))).await?;
    if round.stopped {
        let said = "Stopped: the tries were thrown away, and the folder is as it was.";
        return Ok(Ended { used: round.reviews.usage, ..Ended::failed(said) });
    }
    let mut said = table(&round, &crew.gateway.meter.currency());
    if let Err(why) = &round.check {
        said.push_str(&format!("\n\nThe tries were not checked ({why}): only the review and the size rank them."));
    }
    for n in &round.notes {
        said.push_str(&format!("\n\n{n}"));
    }
    if let Some(why) = &round.short {
        said.push_str(&format!("\n\nNot every try was made: {why}"));
    }
    let failed = round.tries.iter().any(|t| matches!(t.check, Check::Failed(_)));
    let passed = round.tries.iter().any(|t| t.check == Check::Passed);
    if failed && !passed {
        said.push_str("\n\nNo try passed. A worktree has none of what git ignores (built files, installed packages, a .env): where the check needs those it fails there for every try.");
    }
    // A try that changed nothing is nothing to put in.
    let some: Vec<usize> = round.tries.iter().filter(|t| !t.changed.is_empty()).map(|t| t.number).collect();
    let mut code = i32::from(!passed && round.check.is_ok());
    if round.short.is_some() && !passed {
        code = if crew.gateway.meter.is_spent().is_some() { LIMIT } else { 1 };
    }
    let best = round.tries.first().filter(|t| !t.changed.is_empty() && !matches!(t.check, Check::Failed(_)));
    let pick = if asked.take_best {
        best.map(|t| t.number)
    } else if desk.person.is_there() && !some.is_empty() {
        for t in round.tries.iter().filter(|t| !t.changed.is_empty()) {
            said.push_str(&format!("\nTry {} is in {} until you pick.", t.number, t.place().display()));
        }
        ui.say(&visible(&said));
        said.clear();
        desk.person.number("Which try goes into the folder?", &some).await
    } else {
        None
    };
    let mut used = round.reviews.usage;
    round.tries.iter().for_each(|t| used.add(t.used.usage));
    let words = pick.and_then(|n| round.tries.iter().find(|t| t.number == n)).map(|t| t.said.clone());
    let Some(number) = pick else {
        round.take(None, &ca_tools::Owner::default(), &desk.stop).await;
        let none = if asked.take_best {
            "\n\nNo try is put into the folder: the best one failed the check, or changed nothing."
        } else if desk.person.is_there() {
            "\n\nNone was taken: the folder is as it was."
        } else {
            "\n\nNothing is put into the folder: nobody was asked. --take-best puts the best in when it did not fail the check."
        };
        said.push_str(none);
        return Ok(Ended { said: said.trim_start().to_string(), code, used });
    };
    let owner = turn_begins(&mut desk.p.agent, &desk.line);
    let back = round.take(Some(number), &owner, &desk.stop).await;
    let (end, ok) = match back {
        Some(Back::Done(put)) => {
            let mut files: Vec<String> = put.files.iter().map(|f| shown(f)).collect();
            if files.len() > 20 {
                let more = files.len() - 20;
                files.truncate(20);
                files.push(format!("and {more} more"));
            }
            let mut end = format!("Try {number} is in the folder: {}. /rewind takes it back.", files.join(", "));
            for n in &put.notes {
                end.push_str(&format!(" {n}"));
            }
            (end, true)
        }
        Some(Back::Kept { why, said }) => {
            (format!("Nothing was put into the folder: {}. {said}", why.join("; ")), false)
        }
        Some(Back::Nothing) | None => ("The folder holds that try's change already.".into(), true),
    };
    let mut turn = end.clone();
    if let Some(w) = words.filter(|w| ok && !w.is_empty()) {
        turn.push_str(&format!("\n\nWhat the try said of its work:\n{w}"));
    }
    desk.kept(&turn, &used, began.elapsed());
    said.push_str(&format!("\n\n{end}"));
    Ok(Ended { said: said.trim_start().to_string(), code: if ok { 0 } else { 1 }, used })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_after_best_are_flags_a_number_and_a_task() {
        let a = Asked::read(" 3 fix the parser\nand its tests").expect("read");
        assert_eq!((a.what.tries, a.what.all, a.what.task.as_str()), (3, false, "fix the parser\nand its tests"));
        for all in ["--all 2 fix --all of 3", "2 --all fix --all of 3"] {
            let a = Asked::read(all).expect("read");
            assert_eq!((a.what.tries, a.what.all, a.what.task.as_str()), (2, true, "fix --all of 3"));
        }
        let a = Asked::read("--take-best --max-cost 0.5 2 fix").expect("read");
        assert!(a.take_best);
        assert_eq!(a.most, Money::parse("0.5"));
        for wrong in ["", "3", "1 fix", "5 fix", "fix it", "2 --all", "two fix"] {
            assert_eq!(Asked::read(wrong), Err(HOW.to_string()), "{wrong}");
        }
        assert!(Asked::read("2 --max-cost much fix").is_err());
    }

    #[test]
    fn columns_line_up() {
        let rows = [vec!["try".to_string(), "check".into()], vec!["1".into(), "passed".into()]];
        assert_eq!(columns(&rows), "try  check\n1    passed");
        assert_eq!(found_words((1, 2, 0)), "1 error, 2 warnings");
    }
}

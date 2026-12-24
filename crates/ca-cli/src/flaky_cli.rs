//! `code-arena flaky TEST [--runs N]`: a test run many times, and what is kept of it for the project.

use std::path::Path;

use ca_tools::flaky::{MOST_RUNS, RUNS, keep, look, target};
use serde_json::json;

use crate::app::App;

/// `code-arena flaky`.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// FILE::NAME, a test's name, or a test command in quotes.
    pub test: String,
    /// How often it is run (2 to 50; ten minutes in all at most).
    #[arg(long, default_value_t = RUNS as u8, value_parser = clap::value_parser!(u8).range(2..=MOST_RUNS as i64))]
    pub runs: u8,
    #[arg(long)]
    pub json: bool,
}

/// Exit code 0 when it never failed, 1 when it did, 2 when it could not be run or is not there.
pub async fn command(app: &App, cwd: Option<&Path>, args: Args) -> anyhow::Result<i32> {
    let ctx = crate::tests_cli::here(app, cwd)?;
    let (at, text) = (ctx.clone(), args.test.clone());
    let not = |why: String| {
        if args.json {
            println!("{}", json!({"id": args.test, "error": why}));
        } else {
            eprintln!("{why}");
        }
        Ok(2)
    };
    let test = match tokio::task::spawn_blocking(move || target(&text, &at)).await? {
        Ok(t) => t,
        Err(why) => return not(why),
    };
    let runs = args.runs as usize;
    let told = |n: usize, failed: usize| eprintln!("run {n} of {runs}, {failed} failed");
    let found = match look(&test, runs, &ctx, &told).await {
        Ok(f) => f,
        Err(why) => return not(why),
    };
    keep(&app.paths.data, ctx.workspace.root(), &test.id, &found)?;
    if args.json {
        let messages: Vec<_> = found.messages.iter().map(|(m, n)| json!({"message": m, "times": n})).collect();
        println!(
            "{}",
            json!({
                "id": test.id, "failed": found.failed, "runs": found.runs, "aloneFailed": found.alone_failed,
                "aloneRuns": found.alone_runs, "flaky": found.flaky(), "messages": messages,
            })
        );
    } else {
        println!("{}", found.text(&test.id));
    }
    Ok(i32::from(found.failed + found.alone_failed > 0))
}

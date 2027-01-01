//! `code-arena`: Farzan Arena's coding agent.

mod account;
mod acp_serve;
mod agent_debugger;
mod agent_servers;
mod app;
mod aside;
mod ask_change;
mod automation;
mod backup;
mod bench;
mod best;
mod browser_open;
mod catalogue;
mod changelog_cli;
mod chat;
mod chat_backlog;
mod checklist;
mod commit;
mod company;
mod conflicts;
mod core_intel;
mod cost;
mod coverage_cli;
mod desktop;
mod docs_cli;
mod edition;
mod export;
mod flaky_cli;
mod forge;
mod goals;
mod headless;
mod hook_trust;
mod ide;
mod ide_account;
mod ide_agents;
mod ide_arena;
mod ide_attach;
mod ide_automation;
mod ide_backlog;
mod ide_banners;
mod ide_browser;
mod ide_catalogue;
mod ide_chat;
mod ide_complete;
mod ide_continue;
mod ide_dap;
mod ide_diffs;
mod ide_editor;
mod ide_editor_mcp;
mod ide_ext;
mod ide_extensions;
mod ide_files;
mod ide_folders;
mod ide_format;
mod ide_git;
mod ide_goal;
mod ide_harness;
mod ide_helper;
mod ide_import;
mod ide_inline;
mod ide_job_board;
mod ide_jobs;
mod ide_left;
mod ide_legacy;
mod ide_look;
mod ide_lsp;
mod ide_matchers;
mod ide_media;
mod ide_memory;
mod ide_metrics;
mod ide_notebook;
mod ide_notify;
mod ide_overview;
mod ide_pets;
mod ide_phone;
mod ide_places;
mod ide_plan;
mod ide_pr;
mod ide_pr_watch;
#[cfg(test)]
mod ide_probe;
mod ide_problems;
mod ide_question;
mod ide_resolve;
mod ide_review;
mod ide_root;
mod ide_scenes;
mod ide_see;
mod ide_sessions;
mod ide_settings;
mod ide_skills;
mod ide_snippets;
mod ide_symbols;
mod ide_tasks;
mod ide_tests;
mod ide_themes;
mod ide_tools;
mod ide_trust;
mod ide_update;
mod ide_vars;
mod ide_view_state;
mod ide_vm;
mod import;
mod import_legacy;
mod index_cli;
mod installed;
mod job;
mod memory_cmds;
mod overview;
mod own;
mod pet_cli;
mod pet_login;
mod phone;
mod phone_cli;
mod plan_file;
// What a native launch claims is not built into an IDE served only to a browser.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
mod instance;
mod keep_going;
mod log;
mod login_env;
mod loops;
#[cfg(unix)]
mod lost_output;
mod mcp_auth;
mod mcp_serve;
mod plugins;
mod pr_watch;
mod profile_cli;
mod projects;
mod pull_request;
mod pull_review;
mod push;
mod remote;
mod remote_face;
mod remote_hold;
mod remote_ports;
mod remote_way;
// The window's side of a host is the native window's.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
mod remote_window;
mod resident;
mod review_run;
mod run;
mod schedules;
mod screen;
mod servers;
mod session;
mod session_hosts;
mod session_tools;
mod share;
mod stats;
mod statusline;
mod stream_json;
mod telemetry;
mod test_strength;
mod tests_cli;
mod tidy_cli;
mod trackers;
mod ui;
mod undo_store;
mod upgrade;
mod web_fetch;
/// The Windows icon resource: build.rs writes it; here for its tests.
#[cfg(test)]
mod winres;
mod worktrees;

use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

#[derive(Parser)]
#[command(
    name = "code-arena",
    version = ca_core::VERSION,
    about = "Farzan Arena's coding agent",
    after_help = "Examples:\n  code-arena login --url https://DOMAIN\n  code-arena -p \"list the TODOs in src/\"\n  git diff | code-arena -p - --output json\n  code-arena doctor"
)]
struct Cli {
    /// Answer once, print the answer and exit (`-` reads the prompt from stdin). Exits 3 when a call that would ask
    /// was not run (this run cannot ask): it waits for a decision.
    #[arg(short = 'p', long = "print", value_name = "PROMPT")]
    print: Option<String>,
    /// A message to start the conversation in this terminal with.
    prompt: Option<String>,
    /// Carry on with this folder's last session.
    #[arg(short = 'c', long = "continue", global = true)]
    continue_last: bool,
    /// A new session that carries on the plan an earlier one of this folder left.
    #[arg(long = "plan", global = true)]
    carry_plan: bool,
    /// Goal mode: work until this goal is met (with -p: the run ends when it is met, stops or is out of budget).
    #[arg(long, value_name = "TEXT")]
    goal: Option<String>,
    /// With -p and --resume: the one call an earlier run could not ask about runs, once ('TOOL SUBJECT', as its
    /// needs_decision names it, whole); every other call is refused as before, in the same mode. It is matched by
    /// its tool and subject only: an edit allowed by its path may write any content there.
    #[arg(long = "allow-once", value_name = "CALL", requires = "print")]
    allow_once: Option<String>,
    /// With -p: the run may use only these tools (comma-separated names, `*` stands for any characters, like
    /// `read_file,grep,mcp__docs__*`). Any other tool is refused with a message naming the list, in every mode, whatever
    /// a rule or a hook says. A schedule's tool list is given this way.
    #[arg(long = "only-tools", value_name = "TOOLS", requires = "print", value_delimiter = ',')]
    only_tools: Option<Vec<String>>,
    /// With -p: end the run after N requests to the model. Exits 4 (limit), exit_reason "max_turns" in the result.
    #[arg(long = "max-turns", value_name = "N", requires = "print", conflicts_with = "goal")]
    max_turns: Option<usize>,
    /// With -p: end the run after this many seconds. Exits 4 (limit), exit_reason "max_seconds" in the result.
    #[arg(long = "max-seconds", value_name = "S", requires = "print")]
    max_seconds: Option<u64>,
    /// With -p: end the run once its requests have cost this much, by your prices (the setting models.prices): the
    /// model's own, its sub-agents', summaries and reviews all count. Checked before each request, so it may be passed
    /// by those on their way. Refuses to start where a model it would use has no price. Exits 4 (limit), exit_reason
    /// "max_cost" in the result.
    #[arg(long = "max-cost", value_name = "N", requires = "print", value_parser = |s: &str| cost::amount(s, "--max-cost"))]
    max_cost: Option<ca_llm::money::Money>,
    /// With -p: end the run once its requests (and its sub-agents') have used this many tokens, prompts and answers
    /// together. Checked before each request. Exits 4 (limit), exit_reason "max_tokens" in the result.
    #[arg(long = "max-tokens", value_name = "N", requires = "print", conflicts_with = "keep_going")]
    max_tokens: Option<u64>,
    /// With -p: the run may load only these skills (comma-separated names); all others are off for it.
    #[arg(
        long = "skills",
        value_name = "NAMES",
        requires = "print",
        value_delimiter = ',',
        conflicts_with = "keep_going"
    )]
    skills: Option<Vec<String>>,
    /// With -p: a JSON file that says the job (keys prompt, skills, maxTokens, maxSeconds, maxTurns, maxCost,
    /// onlyTools, model, mode); a flag given here wins. With no -p the file's prompt is the prompt. See docs/headless.md.
    #[arg(long = "job-file", value_name = "FILE", conflicts_with = "keep_going")]
    job_file: Option<PathBuf>,
    /// With -p: write the result to this file, whole, when the run ends: the result body with `findings` (what the
    /// agent handed over with report_finding, which it is given), `checklist` (the plan's steps) and `transcript`.
    #[arg(long = "result-file", value_name = "FILE", requires = "print", conflicts_with = "keep_going")]
    result_file: Option<PathBuf>,
    /// With -p: when the run's program dies (killed, crashed), it is started again from its session, at most 3 times
    /// with longer and longer pauses, and the model is told which call gave no result. After a restart of the machine,
    /// too, where `code-arena schedule install` set the system's timer. A run that ends by itself, reaches a limit or
    /// is stopped is never started again, and its limits count over all starts. On Linux and macOS it also goes on when
    /// its terminal is closed: what it says then goes to a log it names, and `code-arena schedule stop ID` ends it.
    #[arg(long = "keep-going", requires = "print")]
    keep_going: bool,
    /// What --keep-going starts: one start of the run whose record is in that folder.
    #[arg(long = "kept-run", hide = true, requires = "print", value_name = "DIR", conflicts_with_all = ["keep_going", "take_up"])]
    kept_run: Option<PathBuf>,
    /// What `schedule due` starts: the parent of the run whose record is in that folder.
    #[arg(long = "take-up", hide = true, requires = "print", value_name = "DIR", conflicts_with = "keep_going")]
    take_up: Option<PathBuf>,
    /// With -p: benchmark mode. No web tools, no memory, no Arena sync, no update check; CODE_ARENA_SEED and
    /// CODE_ARENA_TEMPERATURE go to the model where its provider takes them (CODE_ARENA_BENCHMARK=1 does the same).
    #[arg(long, requires = "print")]
    benchmark: bool,
    /// With -p: no notice when it ends (what started it tells of it itself: a schedule).
    #[arg(long = "no-notice", hide = true, requires = "print")]
    no_notice: bool,
    /// Start the conversation in one of your chats in Arena: its number in /web's list, or its id.
    #[arg(long, value_name = "N|ID")]
    web: Option<String>,
    /// Take up a saved session: its id, or none to choose from a list.
    #[arg(long, num_args = 0..=1, default_missing_value = "", global = true)]
    resume: Option<String>,
    /// With --continue or --resume: carry on in a fork of that session (a new session with all of it), leaving it as
    /// it was.
    #[arg(long = "fork-session", global = true)]
    fork_session: bool,
    /// ask, auto-edit, plan or yolo.
    #[arg(long, global = true)]
    mode: Option<String>,
    #[arg(short = 'm', long, global = true)]
    model: Option<String>,
    /// default, off, low, medium, high or xhigh.
    #[arg(long, global = true)]
    thinking: Option<String>,
    #[arg(long, value_enum, default_value_t = Output::Text)]
    output: Output,
    /// Work in this folder.
    #[arg(short = 'C', long = "cd", value_name = "FOLDER", global = true)]
    cwd: Option<PathBuf>,
    /// A folder the tools may use besides the working directory (again for more).
    #[arg(long = "add-dir", value_name = "FOLDER", global = true)]
    add_dir: Vec<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Clone, Copy, ValueEnum)]
enum Output {
    Text,
    Json,
    /// One JSON object a line, as the turn goes (docs/stream-json.md).
    StreamJson,
}

/// What `code-arena import` can bring over besides a setup from another editor.
#[derive(clap::Subcommand, Debug)]
enum ImportSub {
    /// The chats of the older .NET Code Arena (released with Arena 5.x to 8.x, before this program) brought over as
    /// sessions: listed, opened, searched and resumed like any other, with any model. The old files are only read,
    /// never changed or deleted; a chat comes over once (a second run brings none again) and is not joined to a chat in Arena
    /// and none of it is sent. Counts only are said, never a chat's words. Looks in the data folder's sessions/
    /// (~/.local/share/code-arena/sessions or $XDG_DATA_HOME; %LOCALAPPDATA%\code-arena\sessions on Windows;
    /// CODE_ARENA_HOME/data/sessions), and in the same places under the name arena-code.
    Legacy {
        /// A folder (the old data folder, or its sessions/) or one .jsonl file to bring over instead of the usual
        /// places.
        #[arg(long)]
        from: Option<std::path::PathBuf>,
        /// Only count what would come over; write nothing.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum Command {
    /// Sign in to an Arena with your API key (or your user name and password), or keep a provider of your own
    /// (--provider): the standalone edition, with no Arena.
    Login {
        /// A provider instead of an Arena: anthropic, openai, deepseek, openrouter, mistral, ollama, or your own name
        /// with --url (any OpenAI-compatible API). The key is asked without showing it, or read from its variable.
        #[arg(long)]
        provider: Option<String>,
        /// openai or anthropic, for a provider of your own.
        #[arg(long)]
        kind: Option<String>,
        /// The Arena's address; with --provider, the provider's API (without /v1).
        #[arg(long)]
        url: Option<String>,
        /// Sign in with this user name and its password instead of a key.
        #[arg(long)]
        user: Option<String>,
        /// The gateway, when it is not at https://gateway.DOMAIN.
        #[arg(long)]
        gateway: Option<String>,
        /// A CA file to trust besides the system's (a company's own CA).
        #[arg(long)]
        ca: Option<PathBuf>,
    },
    /// Forget the API key (Arena revokes it when Code Arena made it), or with --provider a provider's.
    Logout {
        #[arg(long)]
        provider: Option<String>,
    },
    /// The models your key may use, with their windows.
    Models,
    /// What Code Arena sees: its folders, the Arena and what that Arena has, feature by feature, and a check of the
    /// folder's skills, sub-agents, commands and instruction files.
    Doctor,
    /// Jobs: the work of a goal with its steps, kept in `.code-arena/jobs` and taken up again: `job list`, `job show ID`,
    /// `job resume ID` (a session with the goal, the steps left and the skills; with no terminal it runs as -p),
    /// `job cancel ID [WHY]`, `job new GOAL`; --json for list and show. `-p --job-file F` with an id in F records a job.
    /// See docs/jobs.md.
    Job {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Turn a skill off or on for this project (`skill off NAME`) or for every project (`skill off NAME --user`); `skill
    /// list` says which are off. `skill compact|merge [--apply]` makes skills smaller (a preview, and a backup before
    /// it changes anything) and `skill undo ID` puts them back.
    Skill {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// `memory compact|undo` makes the memory files smaller (a preview, a backup before it changes anything). What is
    /// remembered, with where each memory shared with the company stands: share ID… [--tag TAG]… (never without
    /// memory.company.share, the project's opt-in and the company's policy; a secret is never sent), shared (yours,
    /// private | proposed | approved | rejected), unshare ID. See docs/company-memory.md.
    Memory {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Trust this folder (or FOLDER): its language servers and the project's own tools may start in the terminal's chat,
    /// -p, an editor and the window (see docs/trust.md). Without a terminal it needs --yes.
    Trust(ide_trust::Args),
    /// A conversation in this terminal.
    Chat {
        /// A message to start with.
        prompt: Option<String>,
    },
    /// What your turns cost in time and tokens and how fast the model was, from the sessions kept on this machine:
    /// [--project DIR] [--since 7d|12h|2w|2026-12-01] [--json | --csv]. Nothing is sent anywhere.
    Stats {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The sessions of every folder, newest first: which work, which wait for you, which were interrupted and which stand
    /// idle, with what each has cost by your prices. Nothing of a session is shown but its title.
    Sessions {
        /// Only those with every one of these words in their title or folder.
        words: Vec<String>,
        /// One JSON object, with the command that takes each session up.
        #[arg(long)]
        json: bool,
        /// Only the sessions in this state.
        #[arg(long, value_enum)]
        state: Option<overview::State>,
        /// Only this folder's (-C names another).
        #[arg(long)]
        here: bool,
        /// How many at most; those a program has open are listed past it.
        #[arg(long, value_name = "N", default_value_t = overview::SHOWN)]
        limit: usize,
        /// Open this session in a window of its own; where there is no screen, print the command that takes it up.
        #[arg(long, value_name = "ID", conflicts_with_all = ["words", "json", "state", "here", "limit"])]
        open: Option<String>,
        /// End this session, which goes on by itself on this host since the connection to its window dropped.
        #[arg(long, value_name = "ID", conflicts_with_all = ["words", "json", "state", "here", "limit", "open"])]
        stop: Option<String>,
    },
    /// The settings and data folders in one file (sessions, memory, schedules, undo copies, settings), to restore
    /// after a lost disk or on another machine. Keys and tokens are left out unless --with-secrets.
    Backup {
        /// The file to write (code-arena-backup-DATE-TIME.zip here when not given).
        file: Option<PathBuf>,
        /// Take the keys and tokens too.
        #[arg(long)]
        with_secrets: bool,
        #[command(flatten)]
        timed: backup::timed::Args,
    },
    /// Put a backup's files back. What they replace is moved to before-restore-* folders, not removed. Close every
    /// other Code Arena first.
    Restore { file: PathBuf },
    /// A session to read or share: export --markdown | --html [--session ID] [--out FILE] [--force]. It may hold
    /// secrets: look before sharing it. As JSON lines for a benchmark or a viewer: export --trajectory [--session ID] [--out FILE]
    /// [--spill DIR] (-C FOLDER goes before `export`; the whole output of every tool result the model saw cut goes in DIR, named in its line).
    Export {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// How a session's time went, as one HTML page to open: each turn's steps along a line of time, the model's and the
    /// tools', with what failed or waited for you. The folder's last session when no ID is given. Nothing is sent.
    Trace {
        #[arg(value_name = "SESSION")]
        session: Option<String>,
        /// The file to write (trace-SESSION.html here when not given).
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
        /// Write over a file that is there already.
        #[arg(long)]
        force: bool,
    },
    /// Prompts Code Arena runs on its own, on a schedule: add NAME (--every 2h [--at 09:00] | --cron "0 9 * * 1-5") [--mode M] PROMPT…, list,
    /// run NAME, stop NAME (its run, whichever process runs it), on NAME, off NAME, logs NAME [RUN] (a run's output),
    /// remove NAME, due (what a timer of the system's calls), install (sets that timer up, starts it and says when it
    /// looks next; --files-only starts nothing, --at-boot lets it run before you log in, on Linux), uninstall. The runs of -p --keep-going are listed
    /// with them, and stopped by their id; due takes up those that died with the machine.
    Schedule {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The IDE: a native window of its own; with --web, served to a browser instead (on this machine only).
    Ide {
        /// Serve the IDE to a browser instead of opening its native window.
        #[arg(long = "web", visible_alias = "browser")]
        browser: bool,
        /// With --web: the port to listen on, on 127.0.0.1 (any free one when not given).
        #[arg(long)]
        port: Option<u16>,
        /// With --web: print the address only; open no browser.
        #[arg(long)]
        no_open: bool,
        /// This folder in Arena's Code Studio too, while this runs (needs code-arena login); opens no browser here.
        #[arg(long)]
        connect: bool,
        /// The native window on an SSH host (user@host[:port], or a Host of ~/.ssh/config), through the system's ssh
        /// and your keys; -C names the host's folder. The host needs this version of Code Arena: the window offers
        /// to upload it to a Linux host.
        #[arg(long, value_name = "HOST", conflicts_with_all = ["browser", "connect", "port"])]
        ssh: Option<String>,
        /// A file of the folder that the native window opens in an editor.
        #[arg(long, value_name = "FILE", conflicts_with_all = ["browser", "connect", "port", "ssh"])]
        open: Option<PathBuf>,
        /// The driver of a window on another computer, spoken to over stdin and stdout (what --ssh starts on the host).
        #[arg(long, hide = true, conflicts_with_all = ["browser", "connect", "port", "ssh"])]
        stdio: bool,
        /// With --stdio: the window's folder picker only, no session.
        #[arg(long, hide = true, requires = "stdio")]
        folders: bool,
        /// With --stdio: what the other end is, when it is not a window on another computer ("vscode": the editor
        /// extension; see docs/editor-protocol.md). Any other value is refused with words.
        #[arg(long, hide = true, requires = "stdio", value_name = "NAME")]
        client: Option<String>,
    },
    /// The agent for an editor that speaks the Agent Client Protocol, which starts this itself and talks to it over
    /// stdin and stdout (see docs/acp.md); --mode, --model and --thinking hold for its sessions.
    Acp {
        /// Print the configuration to paste into the editor's settings, and end.
        #[arg(long)]
        print_config: bool,
    },
    /// Your agents in Arena (Agent Studio, 8.1 on): list, run NAME [TEXT…] [--field K=V]… (waits for its answer).
    Agents {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Your scheduled tasks in Arena (8.1 on): list, run NAME (now), runs NAME (how its last runs went).
    Tasks {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Plugins (commands, sub-agents, skills, hooks and MCP servers, in the common layout): list, install PATH|GIT_URL,
    /// enable NAME, disable NAME, remove NAME. From a catalogue you add (a git repository or a folder that lists plugins
    /// and skills): catalogue add ADDRESS, search WORDS, show NAME, install NAME@CATALOGUE, update.
    Plugin {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// The git worktrees sub-agents left, with what each holds that its folder does not: [list] | remove PATH [--force].
    Worktrees {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Several tries at one task, one after another, each in a git worktree of its own that begins with the same files. It
    /// stops at the first that passes the project's check (--all makes all), shows a table, and puts the one you pick
    /// into the folder, or none. It may take N times the tokens and the time of doing it once (see docs/best.md).
    Best {
        /// How many tries, 2 to 4.
        #[arg(value_name = "N", value_parser = clap::value_parser!(u8).range(2..=4))]
        tries: u8,
        /// The task.
        #[arg(required = true)]
        task: Vec<String>,
        /// Make all of them, though an earlier one passes the check.
        #[arg(long)]
        all: bool,
        /// Put the best into the folder without asking, unless it failed the check or changed nothing.
        #[arg(long)]
        take_best: bool,
        /// End it once all the tries together have cost this much, by your prices (the setting models.prices).
        #[arg(long = "max-cost", value_name = "N", value_parser = |s: &str| cost::amount(s, "--max-cost"))]
        most: Option<ca_llm::money::Money>,
    },
    /// What this project depends on, what is out of date or has an advisory by the tools you have, and where the code uses
    /// it; then, without --list, each due package (or PACKAGE) is upgraded in a git worktree with the project's check
    /// after it, and you are asked before it comes into the folder (see docs/upgrades.md).
    Upgrade {
        package: Option<String>,
        /// Only what is known: no model is asked and nothing is changed.
        #[arg(long)]
        list: bool,
        /// End it once it has cost this much, by your prices (the setting models.prices).
        #[arg(long = "max-cost", value_name = "N", value_parser = |s: &str| cost::amount(s, "--max-cost"))]
        most: Option<ca_llm::money::Money>,
    },
    /// Whether the tests would notice if the change were wrong: its code is taken back in a git worktree, its tests stay,
    /// and the project's check runs. No model is asked. Exits 0 when they notice, 1 when they do not, 5 when it cannot be
    /// told (see docs/test-strength.md).
    TestStrength {
        /// What this branch adds since it left REF, in place of what is not committed yet.
        #[arg(long, value_name = "REF")]
        base: Option<String>,
        /// Also have an installed cargo-mutants, Stryker or mutmut put small faults into the changed lines.
        #[arg(long)]
        mutants: bool,
        /// How long that may take.
        #[arg(long, value_name = "N", default_value_t = 10, value_parser = clap::value_parser!(u64).range(1..=600))]
        minutes: u64,
    },
    /// Your MCP servers: add jira or add linear (their makers' own), login NAME (in your browser; kept in the system's
    /// keyring), logout NAME; and serve, this program as an MCP server for another agent.
    #[command(subcommand)]
    Mcp(mcp_auth::command::McpCommand),
    /// A pull request (GitLab: a merge request) of this folder's repository, reviewed: read through your own gh or glab,
    /// by a reviewer that only reads, and printed. Nothing is checked out or run, and nothing is written there without
    /// --post. With --security and no --pr: the changes in this folder, reviewed for security faults and printed; that
    /// is a model's review of the changes, not a scan. Exits 0 when it was reviewed (and put up, when asked), 1 on an
    /// error, 4 past 20 minutes, 6 when it was reviewed and held back from being put up (see docs/review-requests.md).
    Review {
        /// The request's number.
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..), required_unless_present = "security")]
        pr: Option<u64>,
        /// Look for security faults alone: each with how it could be used and how sure the reviewer is. Of the changes
        /// not committed yet, of this branch over --base, or of the request --pr names.
        #[arg(long, conflicts_with = "post")]
        security: bool,
        /// With --security: what this branch adds since it left BRANCH, in place of what is not committed yet.
        #[arg(long, value_name = "BRANCH", requires = "security", conflicts_with = "pr")]
        base: Option<String>,
        /// Put it up as one review with its comments on the lines, or change the one put up before.
        #[arg(long)]
        post: bool,
        /// Print the result as one JSON object.
        #[arg(long)]
        json: bool,
        /// The git remote whose repository has the request (left out: origin's, or the one origin was forked from).
        #[arg(long, value_name = "NAME", requires = "pr")]
        remote: Option<String>,
        /// End the review once its requests have cost this much, by your prices (the setting models.prices). Refuses to
        /// start where a model it would use has no price. Exits 4 (limit), exit_reason "max_cost" with --json.
        #[arg(long = "max-cost", value_name = "N", value_parser = |s: &str| cost::amount(s, "--max-cost"))]
        most: Option<ca_llm::money::Money>,
    },
    /// Notices to you when a run waits for you, ends or fails (notify.push and notify.desktop in your settings.json):
    /// test (sends one, and says what came of it), token (keeps the server's token in the system's keyring).
    #[command(subcommand)]
    Notify(push::command::NotifyCommand),
    /// The folder's code index brought up to date (--rebuild: read again whole), and what it holds.
    Index {
        #[arg(long)]
        rebuild: bool,
    },
    /// The project's tests: --list them, --run one, or say which ones what the branch --changed reaches.
    Tests(tests_cli::Args),
    /// Which of the changed lines the tests do not run, by the project's own coverage tool or a report you give.
    Coverage(coverage_cli::Args),
    /// Runs one test many times to tell whether it is flaky, and keeps it for the project when it is.
    Flaky(flaky_cli::Args),
    /// Finds symbols and files in the folder's code index by words, a name or its initials.
    Search {
        #[arg(required = true, trailing_var_arg = true)]
        words: Vec<String>,
        /// How many symbols and files at most (20 when not given).
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Docs that mention what the changes took away: the lines of Markdown pages and doc comments that name something
    /// removed, renamed or given another signature, a flag or a settings key that went away. Exit code 1 when there
    /// are any, 0 when there are none, 2 when the changes could not be read.
    Docs {
        /// The changes not committed yet, or since --base.
        #[arg(long)]
        changed: bool,
        /// A branch, a tag or a commit: what changed since this one left it.
        #[arg(long, value_name = "REF", requires = "changed")]
        base: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// The commits since a tag that the changelog has no entry for, with a draft of one for each, made of the commit's
    /// own words. The file is changed only with --write.
    Changelog {
        #[arg(long, value_name = "TAG")]
        since: String,
        /// Puts the drafts in the changelog.
        #[arg(long)]
        write: bool,
        #[arg(long)]
        json: bool,
    },
    /// Where a command's time goes, by this project's functions, with a profiler that is installed (perf, py-spy or
    /// cProfile, node --cpu-prof, go's pprof): code-arena profile -- COMMAND. Or which of two is faster: --compare A B.
    Profile {
        /// Two commands, each in quotes, timed against each other.
        #[arg(long, num_args = 2, value_names = ["A", "B"])]
        compare: Vec<String>,
        /// How often each of the two is run (2 to 20).
        #[arg(long, default_value_t = 5, requires = "compare", value_parser = clap::value_parser!(u8).range(2..=20))]
        runs: u8,
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Your setup brought over from VS Code (Code, Code - OSS, VSCodium, Cursor) or ZCode on this computer: settings,
    /// theme, keybindings, snippets, prompt and instruction files, MCP servers and skills. Without --take it lists what
    /// each editor has and whether it will come across, and copies nothing. Never over what you have, never a secret
    /// (said which were left); MCP servers come switched off. The other editor's files are only read.
    ///
    /// `code-arena import legacy` brings the chats of the older .NET Code Arena over instead (see its help).
    #[command(args_conflicts_with_subcommands = true)]
    Import {
        /// The editor to copy from: code, code-oss, vscodium, cursor or zcode.
        #[arg(long)]
        from: Option<String>,
        /// The items to copy, by the ids the list shows (settings, theme, mcp:NAME…), or all for every one that
        /// will come across.
        #[arg(long, value_delimiter = ',')]
        take: Vec<String>,
        #[command(subcommand)]
        sub: Option<ImportSub>,
    },
    /// Asks for a newer Code Arena as the IDE's Check for Updates does (your Arena, GitHub, your Arena's mirror of the
    /// releases, as the update.* settings let) and puts it in place, with the IDE's launcher beside it; with --check,
    /// only says what it found.
    Update {
        /// Only say whether there is a newer Code Arena, and where from; change nothing.
        #[arg(long)]
        check: bool,
        /// What Code Arena starts by itself once a day (update.auto): no window, nothing said.
        #[arg(long, hide = true, conflicts_with = "check")]
        background: bool,
    },
    /// The version, the licence and the source.
    Version,
    /// Code Arena in the desktop, with its icon: its shortcuts (the desktop, the Start menu or applications menu) and
    /// "Open in Code Arena" on folders in the file manager (Explorer, GNOME Files, Dolphin, Nemo, Caja, Thunar), for
    /// you only. On macOS: Code Arena.app in your Applications folder.
    Install,
    /// Takes away what install added to the desktop.
    Uninstall,
    /// The PET (the IDE's small window of jobs and quick tasks) shown or hidden in the IDE open now: for a key of
    /// the desktop's to call.
    #[command(disable_help_subcommand = true)]
    Pet {
        #[command(subcommand)]
        what: Option<pet_cli::PetSub>,
    },
    /// Phones that connect to this computer with the Android app: on, off, add, list, remove NAME, status. Off until you switch it on
    Phone {
        #[command(subcommand)]
        what: phone_cli::PhoneSub,
    },
}

fn main() {
    own::remember();
    // This program run by ssh to ask something: its question is the argument, whatever it is.
    if let Some(code) = remote::ask::child() {
        std::process::exit(code);
    }
    // This program run again to draw one diagram (ide_media's own drawer): no command line, no runtime.
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|a| a == ide_media::native::CHILD) {
        std::process::exit(ide_media::native::child(&args[1..]));
    }
    // This program run again to check or draw the pictures of one of the PET's characters.
    if args.first().is_some_and(|a| a == ca_pets::CHILD) {
        std::process::exit(ca_pets::child(&args[1..]));
    }
    // This program run again inside a command's sandbox, as its way to the hosts the person listed.
    if args.first().is_some_and(|a| a == ca_tools::hosts::RELAY) {
        std::process::exit(ca_tools::hosts::relay(&args[1..]));
    }
    // This program run by the person's login shell on a host, to say the variables it has there.
    if let Some(code) = login_env::child(args.first().map(std::ffi::OsString::as_os_str)) {
        std::process::exit(code);
    }
    // `--version` also says how this Code Arena was installed (a package manager, the script, cargo ...).
    if args.len() == 1 && (args[0] == "--version" || args[0] == "-V") {
        print!("{}", installed::version_text());
        return;
    }
    let mut cli = Cli::parse();
    if let Err(e) = apply_job(&mut cli) {
        eprintln!("{}", format_error(&e));
        std::process::exit(2);
    }
    // The PET's own processes: a desktop's loop belongs on this thread, the program's first, before any runtime.
    if let Some(Command::Pet { what: Some(sub) }) = &cli.command
        && let Some(code) = pet_cli::first_thread(sub)
    {
        if cfg!(windows) {
            ide_update::auto::at_end(&app::paths());
        }
        std::process::exit(code);
    }
    // A window's driver on a host: with the variables a terminal of the person's has there.
    if let Some(Command::Ide { stdio: true, client: None, folders: false, .. }) = &cli.command {
        login_env::before_the_driver(cli.resume.as_deref());
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("code-arena could not start: {e}");
            std::process::exit(1);
        }
    };
    // `-p --output json|stream-json`: an error before the answer is the result object too.
    let printed = (cli.print.is_some() && cli.command.is_none()).then(|| run_output(cli.output));
    let code = runtime.block_on(async move {
        match go(cli).await {
            Ok(code) => code,
            Err(e) => {
                if let Some(output) = printed {
                    run::print_failure(output, &format_error(&e));
                }
                eprintln!("{}", format_error(&e));
                log::line(&format_error(&e));
                log::say_where();
                1
            }
        }
    });
    telemetry::finish();
    end_started();
    if cfg!(windows) {
        ide_update::auto::at_end(&app::paths());
    }
    std::process::exit(code);
}

/// What the agent started, ended before the process ends, wherever it does: a browser, the stdio MCP servers, the
/// provider apps, its language servers and a program under its debugger are each in a process group of their own, and
/// exit drops nothing.
pub(crate) fn end_started() {
    ca_tools::browser::kill_all();
    ca_mcp::kill_all();
    ca_agent::apps::kill_all();
    agent_servers::kill_all();
    agent_debugger::kill_all();
}

fn run_output(o: Output) -> run::OutputFormat {
    match o {
        Output::Text => run::OutputFormat::Text,
        Output::Json => run::OutputFormat::Json,
        Output::StreamJson => run::OutputFormat::StreamJson,
    }
}

fn format_error(e: &anyhow::Error) -> String {
    let mut parts: Vec<String> = vec![e.to_string()];
    for cause in e.chain().skip(1) {
        let c = cause.to_string();
        if !parts.iter().any(|p| p.contains(&c)) {
            parts.push(c);
        }
    }
    parts.join(": ")
}

/// What every way of running shares.
struct Common {
    print: Option<String>,
    prompt: Option<String>,
    continue_last: bool,
    resume: Option<String>,
    fork_session: bool,
    mode: Option<String>,
    model: Option<String>,
    thinking: Option<String>,
    output: Output,
    cwd: Option<PathBuf>,
    add_dir: Vec<PathBuf>,
    carry_plan: bool,
    web: Option<String>,
    goal: Option<String>,
    allow_once: Option<String>,
    only_tools: Option<Vec<String>>,
    max_turns: Option<usize>,
    max_seconds: Option<u64>,
    no_notice: bool,
    max_cost: Option<ca_llm::money::Money>,
    headless: headless::Headless,
}

/// The job file's keys, where the command line gave none of its own.
fn apply_job(cli: &mut Cli) -> anyhow::Result<()> {
    let Some(path) = cli.job_file.clone() else { return Ok(()) };
    let job = headless::Job::read(&path)?;
    if cli.print.as_deref().is_none_or(|p| p.trim().is_empty()) {
        cli.print = Some(job.prompt.clone().filter(|p| !p.trim().is_empty()).ok_or_else(|| {
            anyhow::anyhow!("the job file {} has no prompt, and none was given with -p", path.display())
        })?);
    }
    if let Some(id) = job.id.filter(|i| !i.trim().is_empty()) {
        // A job file with an id is a job: recorded under .code-arena/jobs, from its prompt.
        if let Some(clean) = ca_agent::job::clean_id(&id) {
            self::job::want(&clean, cli.print.as_deref());
        }
        headless::set_job_id(id);
    }
    cli.skills = cli.skills.take().or(job.skills);
    cli.max_tokens = cli.max_tokens.or(job.max_tokens);
    cli.max_seconds = cli.max_seconds.or(job.max_seconds);
    cli.max_turns = cli.max_turns.or(job.max_turns);
    if cli.max_cost.is_none()
        && let Some(c) = job.max_cost
    {
        cli.max_cost = Some(cost::amount(&c, "maxCost").map_err(anyhow::Error::msg)?);
    }
    cli.only_tools = cli.only_tools.take().or(job.only_tools);
    cli.model = cli.model.take().or(job.model);
    cli.mode = cli.mode.take().or(job.mode);
    Ok(())
}

fn cli_opts(c: &Common) -> session::Opts {
    session::Opts {
        cwd: c.cwd.clone(),
        add_dirs: c.add_dir.clone(),
        mode: c.mode.clone(),
        model: c.model.clone(),
        thinking: c.thinking.clone(),
        interactive: c.print.is_none(),
        carry_plan: c.carry_plan,
        modelless: false,
        kept_account: false,
    }
}

/// One of `/best`, `/upgrade` and `/test-strength` as a command of its own.
fn alone(c: &Common, work: aside::Work, line: String) -> aside::Alone {
    let output = run::OutputFormat::Text;
    aside::Alone {
        opts: cli_opts(c),
        work,
        line,
        unattended: false,
        output,
        only_tools: None,
        seconds: None,
        given: None,
    }
}

/// What kept `/test-strength` from beginning tells nothing of the tests, which exit code 1 would.
fn tests_not_tried(e: &anyhow::Error, output: run::OutputFormat) -> i32 {
    let why = format_error(e);
    if output != run::OutputFormat::Text {
        let none = Default::default();
        run::print_result(output, &why, false, None, None, none, None, &[], "unfinished", None, Some(&why), None);
    }
    eprintln!("{why}");
    log::line(&why);
    run::UNFINISHED
}

/// `/best`, `/upgrade` or `/test-strength` as the prompt of `-p`.
async fn ours(
    app: &mut app::App,
    c: &Common,
    keep_going: bool,
    (name, words): (&str, &str),
    (line, given): (&str, Option<schedules::given::Outside>),
) -> anyhow::Result<i32> {
    if let Some(why) = not_for_ours(c, keep_going, name) {
        anyhow::bail!(why);
    }
    let mut work = aside::read(name, words).map_err(anyhow::Error::msg)?;
    if let aside::Work::Best(best::Asked { most, .. }) | aside::Work::Upgrade(upgrade::Asked { most, .. }) = &mut work {
        *most = most.or(c.max_cost);
    }
    let a = aside::Alone {
        unattended: true,
        output: run_output(c.output),
        only_tools: c.only_tools.clone(),
        seconds: c.max_seconds,
        given,
        ..alone(c, work, line.trim().to_string())
    };
    aside::command(app, a).await
}

/// The options of `-p` that `/best`, `/upgrade` and `/test-strength` cannot hold to, when one of them was given: said,
/// rather than passed over.
fn not_for_ours(c: &Common, keep_going: bool, name: &str) -> Option<String> {
    let given = [
        (keep_going, "--keep-going"),
        (c.max_turns.is_some(), "--max-turns"),
        (c.goal.is_some(), "--goal"),
        (c.allow_once.is_some(), "--allow-once"),
        (c.resume.is_some(), "--resume"),
        (c.continue_last, "--continue"),
        (c.carry_plan, "--plan"),
    ];
    let (_, flag) = given.into_iter().find(|(is, _)| *is)?;
    Some(format!(
        "{flag} does not go with {name}, which is no single run of the model: nothing was started. --max-cost, --max-seconds and --only-tools hold there."
    ))
}

fn resume_of(c: &Common) -> session::Resume {
    let r = match (&c.resume, c.continue_last) {
        (Some(id), _) if !id.is_empty() => session::Resume::Id(id.clone()),
        (_, true) => session::Resume::Latest,
        _ => session::Resume::New,
    };
    // Chosen from the list (--resume alone): the choice is forked once made.
    let choosing = c.resume.as_deref() == Some("");
    match r {
        session::Resume::New if !choosing => r,
        r if c.fork_session => session::Resume::Fork(Box::new(r)),
        r => r,
    }
}

async fn chat(app: &mut app::App, opts: &session::Opts, first: Option<String>, c: &Common) -> anyhow::Result<i32> {
    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        anyhow::bail!("the conversation needs a terminal: with a pipe, use -p (git diff | code-arena -p -)");
    }
    end_on_hang_up();
    ca_session::live::set_face(overview::face::TERMINAL);
    let args = chat::ChatArgs {
        opts: session::Opts { interactive: true, ..opts.clone() },
        resume: resume_of(c),
        first,
        choose: c.resume.as_deref() == Some(""),
        web: c.web.clone(),
    };
    chat::run(app, args).await
}

/// The conversation ended by a closed terminal (a HUP), a TERM or an INT (Ctrl+C is its own key while the editor
/// reads; an INT comes only from outside it): the browser the agent opened, the stdio MCP servers and the provider
/// apps, each in a process group of its own, are ended with it, as the end of `main` would.
fn end_on_hang_up() {
    #[cfg(unix)]
    for kind in [
        tokio::signal::unix::SignalKind::hangup(),
        tokio::signal::unix::SignalKind::terminate(),
        tokio::signal::unix::SignalKind::interrupt(),
    ] {
        let Ok(mut heard) = tokio::signal::unix::signal(kind) else { continue };
        tokio::spawn(async move {
            if heard.recv().await.is_some() {
                end_started();
                session::let_go_all();
                std::process::exit(128 + kind.as_raw_value());
            }
        });
    }
}

async fn go(cli: Cli) -> anyhow::Result<i32> {
    let mut app = app::App::load(None)?;
    bench::set(cli.benchmark);
    // Before a kept run's own process goes its way below: that one takes the turns. Its parent has said why not.
    if let Err(why) = telemetry::start(&app.settings, app.ca())
        && cli.kept_run.is_none()
    {
        app.ui.say(&app.ui.yellow(&format!("No numbers are exported: {why}.")));
    }
    if let Some(dir) = cli.kept_run.as_deref().filter(|_| cli.command.is_none()) {
        return keep_going::child(&mut app, dir).await;
    }
    if let Some(dir) = cli.take_up.as_deref().filter(|_| cli.command.is_none()) {
        return keep_going::take_up(&app, dir).await;
    }
    let keep_going = cli.keep_going;
    let cli_common = Common {
        print: cli.print,
        prompt: cli.prompt,
        continue_last: cli.continue_last,
        resume: cli.resume,
        fork_session: cli.fork_session,
        mode: cli.mode,
        model: cli.model,
        thinking: cli.thinking,
        output: cli.output,
        cwd: cli.cwd,
        add_dir: cli.add_dir,
        carry_plan: cli.carry_plan,
        web: cli.web,
        goal: cli.goal,
        allow_once: cli.allow_once,
        only_tools: cli.only_tools,
        max_turns: cli.max_turns,
        max_seconds: cli.max_seconds,
        no_notice: cli.no_notice,
        max_cost: cli.max_cost,
        headless: headless::Headless {
            max_tokens: cli.max_tokens,
            result_file: cli.result_file,
            findings: Default::default(),
        },
    };
    if let Some(names) = cli.skills {
        ca_agent::library::only_skills(names);
    }
    let mut cli_common = cli_common;
    let mut command = cli.command;
    if let Some(Command::Job { args }) = &command {
        let terminal = std::io::IsTerminal::is_terminal(&std::io::stdin());
        match job::command(cli_common.cwd.as_deref(), args, terminal)? {
            job::Done::Code(c) => return Ok(c),
            // A terminal takes the job up in a conversation; without one it runs as -p does.
            job::Done::Resume(prompt) if terminal && cli_common.print.is_none() => {
                command = Some(Command::Chat { prompt: Some(prompt) });
            }
            job::Done::Resume(prompt) => {
                cli_common.print = Some(prompt);
                command = None;
            }
        }
    }
    match command {
        Some(Command::Login { provider, kind, url, user, gateway, ca }) => {
            account::login(&app, account::LoginArgs { provider, kind, url, user, gateway, ca }).await.map(|()| 0)
        }
        Some(Command::Logout { provider: Some(p) }) => account::logout_provider(&app, &p).map(|()| 0),
        Some(Command::Logout { provider: None }) => account::logout(&app).await.map(|()| 0),
        Some(Command::Models) => account::models(&app).await.map(|()| 0),
        Some(Command::Doctor) => account::doctor(&app, cli_common.cwd.as_deref()).await.map(|()| 0),
        Some(Command::Skill { args }) => tidy_cli::skill_words(&app, cli_common.cwd.as_deref(), &args).await,
        Some(Command::Memory { args }) => tidy_cli::memory_words(&app, cli_common.cwd.as_deref(), &args).await,
        Some(Command::Trust(args)) => {
            let cwd = cli_common.cwd.clone().map_or_else(std::env::current_dir, Ok)?;
            let typed = std::io::IsTerminal::is_terminal(&std::io::stdin());
            let (said, code) = ide_trust::command(&app.paths.data, &cwd, &args, typed)?;
            println!("{said}");
            Ok(code)
        }
        Some(Command::Stats { args }) => stats::command(&app, &args),
        Some(Command::Sessions { words, json, state, here, limit, open, stop }) => {
            let args = overview::Args { words, json, state, here, limit, open, stop, cwd: cli_common.cwd.clone() };
            overview::command(&app, &args)
        }
        Some(Command::Worktrees { args }) => worktrees::command(&app, &args),
        Some(Command::Best { tries, task, all, take_best, most }) => {
            let task = task.join(" ");
            let what = ca_agent::best::Asked::new(tries.into(), all, &task).map_err(anyhow::Error::msg)?;
            let line = format!("/best {tries} {task}");
            let work = aside::Work::Best(best::Asked { what, take_best, most: most.or(cli_common.max_cost) });
            aside::command(&mut app, alone(&cli_common, work, line)).await
        }
        Some(Command::Upgrade { package, list, most }) => {
            let line = format!("/upgrade {}", package.as_deref().unwrap_or_default()).trim_end().to_string();
            let work = aside::Work::Upgrade(upgrade::Asked { package, list, most: most.or(cli_common.max_cost) });
            aside::command(&mut app, alone(&cli_common, work, line)).await
        }
        Some(Command::TestStrength { base, mutants, minutes }) => {
            let work = aside::Work::Strength(test_strength::Asked { base, mutants, minutes });
            let done = aside::command(&mut app, alone(&cli_common, work, "/test-strength".into())).await;
            done.or_else(|e| Ok(tests_not_tried(&e, run::OutputFormat::Text)))
        }
        Some(Command::Backup { file, with_secrets, timed }) => {
            backup::backup_command(&app, file, with_secrets, &timed).map(|()| 0)
        }
        Some(Command::Restore { file }) => backup::restore_command(&app, &file).map(|()| 0),
        Some(Command::Trace { session, out, force }) => {
            export::trace::command(&app, cli_common.cwd.as_deref(), session, out, force)
        }
        Some(Command::Export { args }) => export::command(&app, cli_common.cwd.as_deref(), &args),
        Some(Command::Schedule { args }) => {
            let cwd = std::env::current_dir()?;
            // A timer of the system's goes in the system's own home, whatever CODE_ARENA_HOME says.
            schedules::command((&app.paths.config, &app.paths.data), dirs::home_dir().as_deref(), &cwd, &args)
        }
        Some(Command::Ide { browser, port, no_open, connect, ssh, open, stdio, folders, client }) => {
            let (opts, resume) = (cli_opts(&cli_common), resume_of(&cli_common));
            // Shared with Arena's Code Studio, or driven by a window on another computer: no provider app runs.
            if connect {
                ca_agent::apps::set_shared_use("this session is shared with Arena's Code Studio");
            }
            // With --stdio it is `remote_face`'s to say, once the other end's hello says what it is.
            if log::open(&app.paths.data).is_some() {
                log::on_panic();
                if let Some(k) = &app.connection.api_key {
                    log::hide(k.expose());
                }
                // Said once per start: the kept CA copy used, or a system variable left out.
                if let Some(note) = &app.connection.ca_note {
                    log::line(note);
                }
            }
            // The host's side of a window elsewhere: stdout is the protocol's from here on (`remote_face`).
            if stdio {
                return remote_face::run(&mut app, opts, resume, folders, client.as_deref()).await;
            }
            #[cfg(feature = "native")]
            if let Some(host) = ssh {
                return remote_window::window(&app, &host, &opts, resume).await;
            }
            #[cfg(not(feature = "native"))]
            let _ = &open;
            #[cfg(not(feature = "native"))]
            if ssh.is_some() {
                anyhow::bail!("This Code Arena was built without its native window, which --ssh opens.");
            }
            #[cfg(feature = "native")]
            if !browser && port.is_none() && !no_open && !connect {
                // The native window has the main thread (the system's windows want it); the session's driver runs on
                // the runtime's other threads, and their messages go between them in-process.
                let (to_driver, from_ui) = tokio::sync::mpsc::unbounded_channel();
                let (to_ui, _) = tokio::sync::broadcast::channel::<String>(4096);
                let recv = to_ui.subscribe();
                // The first native IDE holds the guard (`instance`): a new session on its folder shows it instead.
                let told = to_ui.clone();
                let heard = move |v: instance::Verb| {
                    if let Some(m) = v.message() {
                        let _ = told.send(m.to_string());
                    }
                };
                let folder = opts.cwd.clone().or_else(|| std::env::current_dir().ok());
                let folder = folder.and_then(|f| std::fs::canonicalize(f).ok()).unwrap_or_default();
                // A file to open wants a window of its own: the holder's can only be brought to the front.
                if let Some(file) = &open {
                    let file = std::fs::canonicalize(file).unwrap_or_else(|_| file.clone());
                    let inside = file.strip_prefix(&folder).unwrap_or(&file);
                    ca_native::open_at_start(inside.to_string_lossy().into_owned());
                }
                let show = resume == session::Resume::New && open.is_none();
                let claim = instance::claim(&app.paths.data, &folder, show, heard);
                let (guard, pet) = match claim {
                    instance::Claim::Shown => {
                        eprintln!("Code Arena is open on {} already: it was brought to the front.", folder.display());
                        return Ok(0);
                    }
                    instance::Claim::Held(g) => (Some(g), true),
                    instance::Claim::Elsewhere => (None, false),
                };
                // What is this computer's to do (the SSH hosts) is done beside the driver, not by it.
                let send = remote_window::local(remote_window::Ctx::of(&app), to_driver.clone(), to_ui.clone());
                // The PET is the process' that stays, where the settings want one: this window opens none itself then.
                let send = resident::join::local(folder.clone(), pet, send, &to_ui);
                // The Phones dialog speaks to the phone process, not to the driver.
                let send = phone_cli::window(send, &to_ui);
                let pet = pet && !resident::wanted(&app.settings);
                // The desktop's entry and icon, which give the window its icon, when `install` was never run.
                desktop::register_at_first_start(&app.paths.data);
                let args = ide::IdeArgs { opts, resume, face: ide::Face::Native { from_ui, to_ui } };
                let (ended, driver_ended) = std::sync::mpsc::channel::<()>();
                // The driver's stack is the one it has served to a browser, on the main thread (8 MiB), not a
                // spawned thread's 2 MiB: a turn with a sub-agent in it needs more than 1 MiB in a debug build.
                let driver = std::thread::Builder::new().name("ide-driver".into()).stack_size(8 * 1024 * 1024);
                let spawned = driver.spawn(move || {
                    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build();
                    match rt {
                        Ok(rt) => {
                            if let Err(e) = rt.block_on(ide::run(&mut app, args)) {
                                log::line(&format_error(&e));
                                eprintln!("{}", format_error(&e));
                            }
                            // Said before the runtime goes, which waits for its blocking work.
                            let _ = ended.send(());
                            rt.shutdown_background();
                        }
                        Err(e) => eprintln!("code-arena could not start the session: {e}"),
                    }
                });
                if let Err(e) = spawned {
                    anyhow::bail!("code-arena could not start the session: {e}");
                }
                let quit = to_driver;
                tokio::task::block_in_place(|| ca_native::launch(ca_native::Hub { send, recv, pet }));
                // No window is left to show: the next launch holds the guard itself (the driver let it go at Exit).
                drop(guard);
                // The window has gone, on the driver's `bye` or without it (it waited no longer, or was closed another
                // way): the driver is told the IDE ends (a second `quit` is not read) and what it started is let end
                // before this process does, for a while at most (an idle command it is still awaiting holds it).
                let _ = quit.send((0, serde_json::json!({"type": "quit"})));
                let _ = tokio::task::block_in_place(|| driver_ended.recv_timeout(std::time::Duration::from_secs(15)));
                return Ok(0);
            }
            #[cfg(not(feature = "native"))]
            if !browser && port.is_none() && !no_open && !connect {
                anyhow::bail!(
                    "This Code Arena was built without its native window. Run `code-arena ide --web` for the IDE in a \
                     browser, or install the package or archive that has the window."
                );
            }
            let args = ide::IdeArgs {
                opts,
                resume,
                face: ide::Face::Browser { port: port.unwrap_or(0), open: !no_open && !connect, connect },
            };
            ide::run(&mut app, args).await
        }
        Some(Command::Acp { print_config: true }) => {
            println!("{}", acp_serve::config()?);
            Ok(0)
        }
        Some(Command::Acp { print_config: false }) => {
            ca_session::live::set_face(overview::face::EDITOR);
            acp_serve::run(&app, cli_opts(&cli_common)).await
        }
        Some(Command::Agents { args }) => automation::agents_cli(&app, &args).await,
        Some(Command::Tasks { args }) => automation::tasks_cli(&app, &args).await,
        Some(Command::Plugin { args }) => {
            let cwd = std::env::current_dir().unwrap_or_default();
            let here = catalogue::command::Here::new(&app.paths, &app.settings, app.home.clone(), &cwd);
            let (said, code) = catalogue::command::run(&here, &args)?;
            if code == 0 {
                println!("{said}")
            } else {
                eprintln!("{said}")
            }
            Ok(code)
        }
        Some(Command::Mcp(mcp_auth::command::McpCommand::Serve)) => mcp_serve::run(&app, cli_opts(&cli_common)).await,
        Some(Command::Mcp(c)) => mcp_auth::command::command(&app, c).await,
        Some(Command::Review { pr, security, base, post, json, remote, most }) => {
            let opts = session::Opts { interactive: false, ..cli_opts(&cli_common) };
            let Some(number) = pr else {
                let args = pull_review::local::Args { base, json, max_cost: most, opts };
                return pull_review::local::command(&mut app, args).await;
            };
            let focus = ca_agent::review::Focus::named(security.then_some("security"));
            let args = pull_review::Args { number, post, json, remote, max_cost: most, focus, opts };
            pull_review::command(&mut app, args).await
        }
        Some(Command::Notify(c)) => push::command::command(&app, c).await,
        Some(Command::Index { rebuild }) => index_cli::index(&app, cli_common.cwd.as_deref(), rebuild),
        Some(Command::Tests(args)) => {
            run::until_stopped(tests_cli::command(&app, cli_common.cwd.as_deref(), args)).await
        }
        Some(Command::Coverage(args)) => {
            run::until_stopped(coverage_cli::command(&app, cli_common.cwd.as_deref(), args)).await
        }
        Some(Command::Flaky(args)) => {
            run::until_stopped(flaky_cli::command(&app, cli_common.cwd.as_deref(), args)).await
        }
        Some(Command::Search { words, limit }) => {
            index_cli::search(&app, cli_common.cwd.as_deref(), &words.join(" "), limit)
        }
        Some(Command::Docs { changed, base, json }) => {
            docs_cli::command(cli_common.cwd.as_deref(), changed, base.as_deref(), json).await
        }
        Some(Command::Changelog { since, write, json }) => {
            changelog_cli::command(cli_common.cwd.as_deref(), &since, write, json).await
        }
        Some(Command::Profile { compare, runs, command }) => {
            run::until_stopped(profile_cli::command(
                &app.paths.data,
                cli_common.cwd.as_deref(),
                &compare,
                usize::from(runs),
                &command,
            ))
            .await
        }
        Some(Command::Import { sub: Some(ImportSub::Legacy { from: path, dry_run }), .. }) => {
            let store = session::open_store(&app)?;
            let places = import_legacy::Places::from_env(&app.paths.data, app.home.as_deref());
            let (said, code) = import_legacy::command(&store, &places, path.as_deref(), dry_run);
            print!("{said}");
            Ok(code)
        }
        Some(Command::Import { from, take, sub: None }) => {
            let Some(home) = app.home.clone().or_else(dirs::home_dir) else {
                anyhow::bail!("there is no home folder to look for other editors in");
            };
            let to = import::Target { config: app.paths.config.clone(), data: app.paths.data.clone() };
            let (said, code) = import::command(&home, &import::config_base(&home), &to, from.as_deref(), &take);
            print!("{said}");
            Ok(code)
        }
        Some(Command::Pet { what: None }) => pet_cli::toggle(&app),
        Some(Command::Pet { what: Some(sub) }) => Ok(pet_cli::run(&app, &sub)),
        Some(Command::Phone { what }) => Ok(phone_cli::run(&what)),
        Some(Command::Update { background: true, .. }) => Ok(ide_update::auto::background(&app).await),
        Some(Command::Update { check, .. }) => ide_update::command(&app, check).await,
        Some(Command::Install) => {
            if !ca_core::inside::vscode() {
                pet_cli::back(&app.paths.data);
                phone_cli::back(&app.paths);
            }
            desktop::command(true)
        }
        Some(Command::Uninstall) => {
            if !ca_core::inside::vscode() {
                pet_cli::leave(&app.paths.data);
                phone_cli::leave(&app.paths.data);
            }
            desktop::command(false)
        }
        Some(Command::Version) => {
            let edition = match app.edition() {
                ca_settings::Edition::None => String::new(),
                e => format!(", {} edition", e.name()),
            };
            println!("{} {}{edition} (MIT licence) {}", ca_core::PRODUCT, ca_core::VERSION, ca_core::SOURCE);
            println!("{}", installed::current().describe());
            Ok(0)
        }
        // Answered above: a job command is a code or a prompt for the chat or -p.
        Some(Command::Job { .. }) => Ok(0),
        Some(Command::Chat { prompt }) => chat(&mut app, &cli_opts(&cli_common), prompt, &cli_common).await,
        None => match cli_common.print.clone() {
            Some(prompt) => {
                let prompt = run::read_prompt(&prompt)?;
                // `/best`, `/upgrade` and `/test-strength` ask as they go; here nobody answers, so they do only what
                // needs no answer. What a schedule was given is no word of theirs.
                let (theirs, given) = schedules::given::split(prompt.clone());
                if let Some((name, words)) = aside::is_ours(&theirs, &aside::sources(&app, cli_common.cwd.as_deref())) {
                    let done = ours(&mut app, &cli_common, keep_going, (name, words), (&theirs, given)).await;
                    return match done {
                        Err(e) if name == "/test-strength" => Ok(tests_not_tried(&e, run_output(cli_common.output))),
                        done => done,
                    };
                }
                let output = run_output(cli_common.output);
                let resume = resume_of(&cli_common);
                let o = cli_opts(&cli_common);
                let args = run::RunArgs {
                    prompt,
                    cwd: o.cwd,
                    add_dirs: o.add_dirs,
                    mode: o.mode,
                    model: o.model,
                    thinking: o.thinking,
                    output,
                    resume,
                    carry_plan: cli_common.carry_plan,
                    goal: cli_common.goal.clone(),
                    allow_once: cli_common.allow_once.clone(),
                    only_tools: cli_common.only_tools.clone(),
                    max_turns: cli_common.max_turns,
                    max_seconds: cli_common.max_seconds,
                    notice: !cli_common.no_notice,
                    max_cost: cli_common.max_cost,
                    headless: cli_common.headless.clone(),
                    kept: None,
                };
                if keep_going {
                    return keep_going::start(&app, args).await;
                }
                run::run_once(&mut app, args).await
            }
            None => {
                let first = cli_common.prompt.clone();
                chat(&mut app, &cli_opts(&cli_common), first, &cli_common).await
            }
        },
    }
}

//! Nothing in Code Arena reads the environment but `ca-settings`: every variable is in the schema (or the
//! connection's list), so the Settings editor and `doctor` can show it. This test fails when code reads one
//! anywhere else.

use std::path::{Path, PathBuf};

/// Reads that are not settings, each with why.
const ALLOWED: &[(&str, &str)] = &[
    // The one place the process's environment is read, into a snapshot.
    ("ca-settings/src/env.rs", "std::env::var("),
    // `${NAME}` in the person's own MCP servers' settings: a variable they name there.
    ("ca-settings/src/env.rs", "std::env::var(name).ok()"),
    // The system's proxies, as the HTTP client reads them itself: the fetch tool names the proxy's host so that it alone
    // is not held to the resolver's address rules.
    ("ca-net/src/fetch.rs", "std::env::var(v)"),
    // Finding a program on PATH is the system's business, not a setting.
    ("ca-tools/src/shell.rs", "std::env::var_os(\"PATH\")"),
    ("ca-tools/src/sandbox.rs", "std::env::var_os(\"PATH\")"),
    ("ca-cli/src/ide.rs", "std::env::var_os(\"PATH\")"),
    ("ca-agent/src/code_mode.rs", "std::env::var_os(\"PATH\")"),
    // Where a provider's app is found (on PATH, with Windows' endings), to be a chat's source or listed by doctor.
    ("ca-agent/src/apps/mod.rs", "std::env::var_os(\"PATH\")"),
    ("ca-agent/src/apps/others.rs", "std::env::var_os(\"PATH\")"),
    ("ca-agent/src/apps/mod.rs", "std::env::var(\"PATHEXT\")"),
    ("ca-cli/src/account.rs", "std::env::var_os(\"PATH\")"),
    // Which windows the system gives (Wayland's cannot be hidden), as the window library reads it itself.
    ("ca-native/src/pet.rs", "std::env::var_os(\"WAYLAND_DISPLAY\")"),
    // The same, for whether another program could press the PET's Allow.
    ("ca-native/src/pet/card/asks.rs", "std::env::var_os(\"WAYLAND_DISPLAY\")"),
    // Which windows the PET's have (X11's, and how large they are drawn there), as the window library reads it itself.
    ("ca-cli/src/resident/desk.rs", "std::env::var_os(\"WAYLAND_DISPLAY\")"),
    ("ca-cli/src/resident/desk.rs", "std::env::var_os(\"DISPLAY\")"),
    // Where Wayland's socket of that name lies, to see whether the desktop the PET was started on still answers.
    ("ca-cli/src/resident/desk.rs", "std::env::var_os(\"XDG_RUNTIME_DIR\")"),
    ("ca-cli/src/resident/desk.rs", "std::env::var_os(SCALE)"),
    // Tests only, in a debug build: the stand-ins for the PET's windows, and its waits made short.
    ("ca-cli/src/resident/desk.rs", "std::env::var_os(\"CODE_ARENA_PET_CARD\")"),
    ("ca-cli/src/resident/desk.rs", "std::env::var_os(\"CODE_ARENA_PET_QUESTION\")"),
    ("ca-cli/src/resident/stay.rs", "std::env::var_os(\"CODE_ARENA_PET_SOON\")"),
    // Which desktop the PET that stays was started on, so that one left behind by a logout makes room: the names of
    // its displays, of X11's key and of its bus, compared and never used.
    ("ca-cli/src/resident/guard.rs", "std::env::var_os(name)"),
    // An app's variables: every one goes through `scrubbed_env`, which keeps the system's and the locale's alone.
    ("ca-agent/src/apps/mod.rs", "scrubbed_env(std::env::vars_os()"),
    // A safe run's variables: every one goes through `safe_env`, which keeps the locale's and the system's alone.
    ("ca-agent/src/code_mode.rs", "safe_env(std::env::vars()"),
    // Whether a test writes the page's lists again, or only compares them.
    ("ca-native/src/page_lists.rs", "std::env::var_os(\"WRITE_PAGE_LISTS\")"),
    // The same for the lists in docs/phone-protocol.md, and the folder a test gives the program it starts anew (the
    // third is another such test's). Tests: the
    // app's engine itself is kept from the environment by crates/ca-phone/clippy.toml.
    ("ca-phone/tests/protocol.rs", "std::env::var_os(\"PHONE_DOC\")"),
    ("ca-phone/tests/engine.rs", "std::env::var_os(HERE)"),
    // The folder the desk's tests give the stand-in driver they start, which is this same test program.
    ("ca-cli/tests/phone_desk.rs", "std::env::var(\"CODE_ARENA_HOME\")"),
    ("ca-tools/tests/vm_screen.rs", "std::env::var_os(INSIDE)"),
    // Tests that put a stand-in of a program first on PATH.
    ("ca-cli/tests/screenshot.rs", "std::env::var(\"PATH\")"),
    ("ca-cli/tests/phone_session.rs", "std::env::var(\"PATH\")"),
    // The file that names a real Arena for the engine's test against one, which is run by hand alone.
    ("ca-phone/tests/live_arena.rs", "std::env::var(\"LIVE_ARENA\")"),
    // Whether the safe-run tests must run (the builder with bubblewrap), in a test.
    ("ca-agent/src/code_mode.rs", "std::env::var(\"SAFE_TESTS_REQUIRED\")"),
    ("ca-cli/tests/sandbox_hide.rs", "std::env::var(\"SAFE_TESTS_REQUIRED\")"),
    ("ca-cli/tests/sandbox_hosts.rs", "std::env::var(\"SAFE_TESTS_REQUIRED\")"),
    ("ca-cli/tests/sandbox_shut.rs", "std::env::var(\"SAFE_TESTS_REQUIRED\")"),
    // Whether a Mac's sandbox is tried (a step of CI of its own), in its tests.
    ("ca-cli/tests/sandbox_hosts.rs", "std::env::var(\"MAC_PROOF\")"),
    ("ca-cli/tests/sandbox_hosts_macos.rs", "std::env::var(\"MAC_PROOF\")"),
    ("ca-cli/src/ide_files.rs", "std::env::var_os(\"PATH\")"),
    ("ca-cli/src/ide_format.rs", "std::env::var_os(\"PATH\")"),
    // Where the older .NET Code Arena kept its chats: its own variables (XDG_DATA_HOME, LOCALAPPDATA, CODE_ARENA_HOME,
    // ARENA_CODE_HOME), read only to find those files, which are not a setting of this program.
    ("ca-cli/src/import_legacy.rs", "std::env::var_os(k)"),
    // Windows' own command shell, the last a terminal falls back to there.
    ("ca-cli/src/ide_files.rs", "std::env::var(\"COMSPEC\")"),
    // Windows' own folder, where Hyper-V's PowerShell module is looked for: the system's business, not a setting.
    ("ca-tools/src/vm/mod.rs", "std::env::var_os(\"SystemRoot\")"),
    // The same folder, where the PowerShell is that asks Scoop or winget for an update once Code Arena has ended.
    ("ca-cli/src/ide_update/managers.rs", "std::env::var_os(\"SystemRoot\")"),
    // The file that a stand-in for a Code Arena waits on, in the tests of that update on Windows: the same test program.
    ("ca-cli/src/ide_update/managers_windows_tests.rs", "std::env::var_os(\"STANDS_IN_UNTIL_GONE\")"),
    // Where a Chrome (or Chromium, Edge, Brave) is installed: on PATH, or where the system puts programs.
    ("ca-tools/src/browser/mod.rs", "std::env::var_os(\"PATH\")"),
    ("ca-tools/src/browser/mod.rs", "std::env::var_os(\"HOME\")"),
    // Benchmark mode: the runner of a benchmark sets it for one run (a mode of that run, not a person's setting); it is
    // read here, before any settings exist, because the mode must hold for everything the run does.
    ("ca-cli/src/bench.rs", "std::env::var(ENV)"),
    ("ca-cli/src/bench.rs", "std::env::var(SEED_ENV)"),
    ("ca-cli/src/bench.rs", "std::env::var(TEMPERATURE_ENV)"),
    ("ca-cli/src/bench.rs", "std::env::var_os(ENV)"),
    // How this program was installed: the folder the install script put it in (set by the script's own run, not a
    // setting), which tells a script install from a package manager's.
    ("ca-cli/src/installed.rs", "std::env::var(\"CODE_ARENA_INSTALL_DIR\")"),
    // A schedule's draft pull request looks for the person's own git hosting program on the search path they have.
    ("ca-cli/src/schedules/actions.rs", "std::env::var_os(\"PATH\")"),
    // A pull request opened from the chat looks for it there too, and goes through the ssh the person set up for git.
    ("ca-cli/src/pull_request.rs", "std::env::var_os(\"PATH\")"),
    ("ca-cli/src/pull_request.rs", "std::env::var(\"GIT_SSH_COMMAND\")"),
    ("ca-cli/src/pull_request.rs", "std::env::var_os(\"GIT_SSH\")"),
    // A catalogue over ssh is fetched through that same ssh of theirs.
    ("ca-cli/src/catalogue/fetch.rs", "std::env::var(\"GIT_SSH_COMMAND\")"),
    ("ca-cli/src/catalogue/fetch.rs", "std::env::var_os(\"GIT_SSH\")"),
    // A test's own: the stand-in for that program goes before the system's.
    ("ca-cli/tests/pull_request.rs", "std::env::var_os(\"PATH\")"),
    ("ca-cli/tests/pull_review.rs", "std::env::var_os(\"PATH\")"),
    ("ca-cli/tests/tests_and_coverage.rs", "std::env::var_os(\"PATH\")"),
    ("ca-cli/tests/schedules.rs", "std::env::var(\"PATH\")"),
    // Which of a review's words are a secret this process was given: compared with, never kept or said.
    ("ca-cli/src/pull_review/secrets.rs", "std::env::vars_os()"),
    // Tests only: how long a run that died waits before it is started again, which they do not wait for.
    ("ca-cli/src/keep_going.rs", "std::env::var(\"CODE_ARENA_KEEP_GOING_PAUSE_MS\")"),
    // Tests only: how long the end of the program waits for the last numbers, on a machine that is busy.
    ("ca-cli/src/telemetry.rs", "std::env::var(\"CODE_ARENA_TELEMETRY_LAST_MS\")"),
    // A test's own: the stand-in for the service manager goes before the system's.
    ("ca-cli/tests/keep_going.rs", "std::env::var(\"PATH\")"),
    // A test's own: the stand-in for a program goes before the system's.
    ("ca-cli/tests/cli.rs", "std::env::var(\"PATH\")"),
    // Whom a task of Windows' is for: the person's domain and name, whole only in the variables.
    ("ca-cli/src/schedules/timer.rs", "std::env::var(v).ok()"),
    // A schedule's idle condition asks the login manager about the session the person is in.
    ("ca-cli/src/schedules/conditions.rs", "std::env::var_os(\"XDG_SESSION_ID\")"),
    // Where the person's session bus is, which the desktop's tray is told of the icon by: the system's to say.
    ("ca-desk/src/bus.rs", "std::env::var(\"DBUS_SESSION_BUS_ADDRESS\")"),
    ("ca-desk/src/bus.rs", "std::env::var(\"XDG_RUNTIME_DIR\")"),
    // Whose screen a picture would be of (SSH's names), whether there is one (the displays', WSL's), and where the program
    // is that takes it: the names in that file's list, each the system's.
    ("ca-desk/src/screen.rs", "std::env::var_os(name)"),
    // A test's own: it runs itself as the program that starts a browser, told the folder to start it in.
    ("ca-tools/src/browser/launch.rs", "std::env::var_os(\"CA_BROWSER_PARENT\")"),
    // A test's own: it runs itself as a process with a limit on file sizes, told the folder to write in.
    ("ca-core/src/durable.rs", "std::env::var_os(CHILD)"),
    // Whether the tests that drive a real Chrome must run (CI where one is installed), in a test.
    ("ca-tools/src/browser/live.rs", "std::env::var(\"BROWSER_TESTS_REQUIRED\")"),
    // Whether a browser opened here would be seen: over SSH, or with no display, a sign-in's address is printed instead.
    ("ca-cli/src/browser_open.rs", "std::env::var_os(k)"),
    // Where mermaid-cli or a Chrome is found, to draw a diagram.
    ("ca-cli/src/ide_media.rs", "std::env::var_os(\"PATH\")"),
    // Where an installed profiler is found.
    ("ca-tools/src/profile.rs", "std::env::var_os(\"PATH\")"),
    // `${env:NAME}` in a tasks.json or launch.json: a variable the person names there (never a key).
    ("ca-cli/src/ide_vars.rs", "std::env::var(name).ok()"),
    // Which days a scene of the season keeps: the time zone and the languages of the person's own system.
    ("ca-native/src/scenes/system.rs", "std::env::var(\"TZ\")"),
    ("ca-native/src/scenes/system.rs", "languages_of(|name| std::env::var(name).ok())"),
    // A build script's own variables, set by Cargo while it builds: not the program's environment.
    ("ca-server/build.rs", "std::env::var(\"CARGO_MANIFEST_DIR\")"),
    ("ca-server/build.rs", "std::env::var(\"OUT_DIR\")"),
    ("ca-cli/build.rs", "std::env::var(name)"),
    // A test's own: it runs another as a process of its own, told where that one writes its usage log.
    ("ca-agent/tests/usage_labels.rs", "std::env::var_os(LOG)"),
    ("ca-cli/tests/first_request.rs", "std::env::var(\"PATH\")"),
    ("ca-cli/tests/worktree_commands.rs", "std::env::var_os(\"PATH\")"),
    ("ca-cli/tests/first_request.rs", "std::env::var(\"FIRST_REQUEST_OUT\")"),
    // This computer's name on Windows, for the names of its backups: the system's, not a setting.
    ("ca-cli/src/backup/timed.rs", "std::env::var(\"COMPUTERNAME\")"),
    // A test's own: where the outside tools are, which of them must be there, and where the toolchains lie.
    ("ca-cli/tests/real_tools.rs", "std::env::var_os(\"PATH\")"),
    ("ca-cli/tests/real_tools.rs", "std::env::var(\"REAL_TOOLS_REQUIRED\")"),
    ("ca-cli/tests/real_tools.rs", "std::env::var_os(\"HOME\")"),
    ("ca-cli/tests/real_tools.rs", "std::env::var_os(var)"),
    // What ssh says of a question it starts this program for, and whether there is a display it would ask on.
    ("ca-cli/src/remote/ask.rs", "std::env::var_os(\"SSH_ASKPASS_PROMPT\")"),
    ("ca-cli/src/remote.rs", "std::env::var_os(\"DISPLAY\")"),
    // The person's login shell on a host, asked there for the variables their terminal has.
    ("ca-cli/src/login_env.rs", "std::env::var_os(\"SHELL\")"),
];

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).expect("read dir").flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().is_some_and(|n| n != "target" && n != "templates") {
                sources(&p, out);
            }
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn only_the_settings_read_the_environment() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("crates");
    let mut files = Vec::new();
    sources(crates, &mut files);
    assert!(files.len() > 20, "found the sources");
    let mut offenders = Vec::new();
    for f in files {
        let rel = f.strip_prefix(crates).expect("in").to_string_lossy().replace('\\', "/");
        if rel.ends_with("tests/env_reads.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&f).expect("read");
        for (n, line) in text.lines().enumerate() {
            let reads = ["env::var(", "env::var_os(", "env::vars("].iter().any(|r| line.contains(r));
            if reads && !ALLOWED.iter().any(|(file, what)| rel == *file && line.contains(what)) {
                offenders.push(format!("{rel}:{}: {}", n + 1, line.trim()));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "read the environment through ca_settings::Env, and declare the variable:\n{}",
        offenders.join("\n")
    );
}

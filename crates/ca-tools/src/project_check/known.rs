//! Which command lines check a project: a test runner, a build, a linter or a type checker, by the program and the
//! word that says what it does. A program that only runs something (`python app.py`, `cargo run`) is told apart, since
//! it checks a change only when it runs what was changed.

/// What a command, given as its words, is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Known {
    /// A test, a build, a lint or a type check.
    Check,
    /// The project's own program, built and run (`cargo run`, `go run .`).
    Project,
    /// A program file is run: the file as the command names it.
    Program(String),
    /// Anything else.
    Other,
}

/// The program's name without its folder and Windows' endings, in lower case.
pub fn program(word: &str) -> String {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word).to_ascii_lowercase();
    for end in [".exe", ".cmd", ".bat"] {
        if let Some(n) = name.strip_suffix(end) {
            return n.to_string();
        }
    }
    name
}

/// `NAME=value` before a command.
fn assigns(word: &str) -> bool {
    word.split_once('=').is_some_and(|(n, _)| {
        n.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// The words after the options at the start of `words`; `valued`: the options that take the next word.
fn past_options<'a>(words: &'a [String], valued: &[&str]) -> &'a [String] {
    let mut i = 0;
    while let Some(w) = words.get(i).filter(|w| w.starts_with('-') && w.len() > 1) {
        i += if valued.contains(&w.as_str()) { 2 } else { 1 };
    }
    words.get(i..).unwrap_or(&[])
}

/// The command itself, without what goes before it: variables, `env`, `time`, `timeout 60`, `npx`, `uv run`…
pub fn bare(words: &[String]) -> &[String] {
    let mut w = words;
    for _ in 0..12 {
        let Some(first) = w.first() else { return w };
        if assigns(first) {
            w = &w[1..];
            continue;
        }
        let second = w.get(1).map(String::as_str).unwrap_or("");
        w = match (program(first).as_str(), second) {
            ("env", _) => past_options(&w[1..], &["-u", "-C", "--unset", "--chdir"]),
            ("time" | "command" | "exec" | "nohup" | "builtin" | "xvfb-run" | "sudo" | "caffeinate", _) => {
                past_options(&w[1..], &["-u", "-g", "-s", "-n", "-f", "-o"])
            }
            ("nice" | "ionice" | "stdbuf", _) => past_options(&w[1..], &["-n", "-c", "-i", "-o", "-e"]),
            ("timeout" | "gtimeout", _) => {
                past_options(&w[1..], &["-k", "-s", "--signal", "--kill-after"]).get(1..).unwrap_or(&[])
            }
            ("npx" | "bunx" | "pnpx", _) => past_options(&w[1..], &["-p", "--package"]),
            ("pnpm" | "yarn" | "npm" | "bundle", "exec" | "dlx" | "x") => past_options(&w[2..], &["-p", "--package"]),
            ("uv" | "poetry" | "pipenv" | "hatch" | "rye" | "pdm" | "pixi", "run") => {
                past_options(&w[2..], &["--with", "--extra", "--group", "-p", "--python", "-e", "--env"])
            }
            ("conda" | "mamba" | "micromamba", "run") => past_options(&w[2..], &["-n", "-p", "--name", "--prefix"]),
            _ => return w,
        };
    }
    w
}

/// Whether a script's name (`npm run NAME`, a make target) says that it checks.
fn checks(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.split(|c: char| !c.is_ascii_alphanumeric()).any(|p| {
        matches!(
            p,
            "all"
                | "build"
                | "check"
                | "checks"
                | "ci"
                | "clippy"
                | "compile"
                | "e2e"
                | "eslint"
                | "lint"
                | "mypy"
                | "pytest"
                | "spec"
                | "specs"
                | "test"
                | "tests"
                | "tsc"
                | "types"
                | "typecheck"
                | "typing"
                | "unit"
                | "validate"
                | "verify"
                | "vet"
        )
    }) || n.starts_with("test")
        || n.ends_with("test")
        || n.ends_with("tests")
}

/// Whether a command only says what there is, or how it is used: a test runner so asked runs no test.
fn only_tells(words: &[String]) -> bool {
    words.iter().skip(1).any(|w| {
        matches!(
            w.as_str(),
            "--help" | "--version" | "--collect-only" | "--co" | "--list" | "--listTests" | "--list-tests"
        )
    }) || matches!(words, [p, v, rest @ ..] if program(p) == "go" && v == "test" && rest.iter().any(|w| w.starts_with("-list")))
}

/// What `words` (a command with nothing before it, see [`bare`]) is.
pub fn known(words: &[String]) -> Known {
    match kind(words) {
        Known::Check if only_tells(words) => Known::Other,
        k => k,
    }
}

fn kind(words: &[String]) -> Known {
    let Some(first) = words.first() else { return Known::Other };
    let name = program(first);
    let rest = &words[1..];
    let has = |w: &str| rest.iter().any(|x| x == w);
    let check = |yes: bool| if yes { Known::Check } else { Known::Other };
    // The first word that is no option.
    let verb = |valued: &[&str]| past_options(rest, valued).first().map(String::as_str).unwrap_or("");
    match name.as_str() {
        "cargo" => {
            let rest = rest.iter().filter(|w| !w.starts_with('+')).cloned().collect::<Vec<_>>();
            let verb = past_options(&rest, &["--manifest-path", "--config", "--color", "-C", "-Z"]).first();
            match verb.map(String::as_str).unwrap_or("") {
                "test" | "t" | "nextest" | "check" | "c" | "build" | "b" | "clippy" | "bench" | "llvm-cov" | "miri"
                | "hack" | "tarpaulin" | "doc" => Known::Check,
                "fmt" => check(has("--check")),
                "run" | "r" => Known::Project,
                _ => Known::Other,
            }
        }
        "npm" | "pnpm" | "yarn" | "bun" => {
            let valued = ["-w", "--workspace", "--prefix", "-C", "--dir", "--filter", "-F", "--cwd"];
            let after = past_options(rest, &valued);
            match after.first().map(String::as_str).unwrap_or("") {
                "test" | "t" | "tst" => Known::Check,
                "run" | "run-script" | "workspace" => {
                    let after = past_options(&after[1..], &valued);
                    check(after.iter().take(3).any(|n| checks(n)))
                }
                n if name != "npm" => check(checks(n)),
                _ => Known::Other,
            }
        }
        "go" => match verb(&["-C"]) {
            "test" | "vet" | "build" => Known::Check,
            "run" => Known::Project,
            _ => Known::Other,
        },
        "python" | "python3" | "py" | "pypy" | "pypy3" => python(rest),
        n if n.starts_with("python3.") || n.starts_with("python2") => python(rest),
        "node" | "bun-node" | "deno" | "tsx" | "ts-node" => {
            if has("--test") || has("--check") {
                return Known::Check;
            }
            let after = past_options(rest, &["-r", "--require", "--import", "--loader", "-e", "--eval"]);
            match after.first().map(String::as_str) {
                Some("test" | "check" | "lint") if name == "deno" => Known::Check,
                Some("run") if name == "deno" => {
                    past_options(&after[1..], &[]).first().map_or(Known::Other, |f| Known::Program(f.clone()))
                }
                Some(f) => Known::Program(f.to_string()),
                None => Known::Other,
            }
        }
        "ruby" | "php" | "lua" | "perl" | "java" | "dart" | "swift" | "elixir" | "flutter" | "zig" | "mix" | "nim"
        | "crystal"
            if matches!(verb(&[]), "test" | "build" | "analyze" | "compile" | "check" | "spec") =>
        {
            Known::Check
        }
        "ruby" | "php" | "lua" | "perl" | "dart" | "elixir" | "julia" | "rscript" | "swift" | "java" => {
            match verb(&["-I", "-r", "-cp", "-classpath"]) {
                "" => Known::Other,
                f => Known::Program(f.to_string()),
            }
        }
        "sh" | "bash" | "zsh" | "dash" | "pwsh" | "powershell" => {
            if rest.first().is_some_and(|w| w == "-n") {
                return Known::Check;
            }
            match verb(&["-o", "-File", "-ExecutionPolicy"]) {
                "" => Known::Other,
                f => script(f),
            }
        }
        "dotnet" => match verb(&[]) {
            "test" | "build" | "publish" | "msbuild" | "vstest" => Known::Check,
            "format" => check(has("--verify-no-changes")),
            "run" => Known::Project,
            _ => Known::Other,
        },
        "mvn" | "mvnw" | "sbt" | "lein" | "stack" | "cabal" | "bazel" | "bazelisk" | "buck2" | "ant" | "pants" => {
            let goal = |w: &String| {
                let w = w.rsplit(':').next().unwrap_or(w);
                matches!(w, "test" | "verify" | "compile" | "package" | "install" | "test-compile" | "check" | "build")
            };
            check(rest.iter().any(goal))
        }
        "gradle" | "gradlew" => check(rest.iter().filter(|w| !w.starts_with('-')).any(|t| {
            let t = t.rsplit(':').next().unwrap_or(t);
            checks(t)
                || ["assemble", "classes", "testClasses"].contains(&t)
                || t.starts_with("compile")
                || t.ends_with("Test")
        })),
        "make" | "gmake" | "just" | "task" | "ninja" | "rake" | "nox" | "tox" | "invoke" | "inv" => {
            let mut targets = Vec::new();
            let mut left = rest;
            loop {
                left = past_options(left, &["-C", "-f", "-s", "-e", "--directory", "--file"]);
                let Some((t, more)) = left.split_first() else { break };
                if !assigns(t) {
                    targets.push(t.as_str());
                }
                left = more;
            }
            // With no target: the first of the file, a build as a rule; nothing is listed or asked by these.
            check(if targets.is_empty() { !has("-n") && !has("-l") } else { targets.iter().any(|t| checks(t)) })
        }
        "cmake" => check(has("--build")),
        "meson" => check(matches!(verb(&[]), "test" | "compile")),
        "ruff" => check(verb(&[]) == "check" || (verb(&[]) == "format" && (has("--check") || has("--diff")))),
        "black" | "isort" | "prettier" | "gofmt" | "rustfmt" | "clang-format" => check(
            ["--check", "-c", "--check-only", "--diff", "--list-different", "-l", "--dry-run"].iter().any(|o| has(o)),
        ),
        "biome" => check(matches!(verb(&[]), "check" | "lint" | "ci")),
        "playwright" => check(verb(&[]) == "test"),
        "cypress" => check(verb(&[]) == "run"),
        "golangci-lint" => check(verb(&[]) == "run"),
        "terraform" | "tofu" => check(verb(&[]) == "validate"),
        "composer" => check(checks(verb(&[]))),
        "turbo" | "nx" | "lerna" | "moon" => check(rest.iter().any(|w| checks(w))),
        "coverage" => check(verb(&[]) == "run"),
        "pytest" | "py.test" | "mypy" | "pyright" | "basedpyright" | "flake8" | "pylint" | "pyflakes" | "tsc"
        | "vue-tsc" | "svelte-check" | "eslint" | "oxlint" | "stylelint" | "jest" | "vitest" | "mocha" | "ava"
        | "tap" | "karma" | "ctest" | "rspec" | "rubocop" | "phpunit" | "pest" | "phpstan" | "psalm" | "shellcheck"
        | "bats" | "staticcheck" | "gotestsum" | "gcc" | "g++" | "cc" | "c++" | "clang" | "clang++" | "clang-tidy"
        | "cl" | "rustc" | "javac" | "kotlinc" | "swiftc" | "scalac" | "ghc" | "msbuild" | "xcodebuild"
        | "swiftlint" | "ktlint" | "hadolint" | "yamllint" | "actionlint" => check(!has("-V")),
        _ if first.contains('/') || first.contains('\\') => script(first),
        _ => Known::Other,
    }
}

/// A script of the project's: a check when its name says so, else a program that is run.
fn script(file: &str) -> Known {
    let stem = file.rsplit(['/', '\\']).next().unwrap_or(file).split('.').next().unwrap_or("");
    if checks(stem) { Known::Check } else { Known::Program(file.to_string()) }
}

fn python(rest: &[String]) -> Known {
    let after = past_options(rest, &["-m", "-c", "-W", "-X"]);
    if let Some(i) = rest.iter().take(rest.len() - after.len()).position(|w| w == "-m") {
        let Some(module) = rest.get(i + 1) else { return Known::Other };
        let mut words = vec![module.clone()];
        words.extend_from_slice(&rest[i + 2..]);
        return match module.as_str() {
            "unittest" | "py_compile" | "compileall" | "build" | "doctest" | "nose2" | "trial" => Known::Check,
            "pip" | "venv" | "http.server" | "json.tool" => Known::Other,
            _ => match kind(&words) {
                Known::Other => Known::Program(module.replace('.', "/") + ".py"),
                k => k,
            },
        };
    }
    match after.first() {
        Some(f) if f.ends_with("manage.py") => match after.get(1).map(String::as_str) {
            Some("test" | "check") => Known::Check,
            _ => Known::Other,
        },
        Some(f) => {
            let stem = f.rsplit(['/', '\\']).next().unwrap_or(f);
            // A test file run by itself is a test.
            if stem.starts_with("test_") || stem.ends_with("_test.py") || stem == "runtests.py" {
                Known::Check
            } else {
                Known::Program(f.clone())
            }
        }
        None => Known::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(line: &str) -> Known {
        let words: Vec<String> = line.split_whitespace().map(str::to_string).collect();
        known(bare(&words))
    }

    #[test]
    fn tests_builds_lints_and_type_checks_are_known() {
        for l in [
            "cargo test",
            "cargo +nightly test -p a",
            "cargo --color never clippy",
            "cargo fmt --check",
            "RUST_LOG=x cargo nextest run",
            "env -u A B=1 cargo check",
            "timeout -k 5 60 cargo build",
            "npm test --silent",
            "npm run lint",
            "npm run test:unit",
            "npm --prefix web run typecheck",
            "yarn build",
            "pnpm --filter a test",
            "npx --no-install tsc --noEmit",
            "go test ./...",
            "go vet .",
            "python3 -m pytest -q",
            "python -m unittest",
            "python3 -m unittest discover -s tests",
            "python3 -m mypy src",
            "uv run pytest -k a",
            "python manage.py test",
            "python3 tests/test_a.py",
            ".venv/bin/pytest",
            "ruff check .",
            "ruff format --check .",
            "node --test",
            "dotnet test",
            "./mvnw -q test",
            "mvn -q verify",
            "./gradlew :app:test",
            "gradlew.bat check",
            "make",
            "make -C sub test",
            "make -j4 ci",
            "./scripts/check.sh",
            "bash scripts/run-tests.sh",
            "gcc -o a a.c",
            "deno test",
            "tox",
        ] {
            assert_eq!(of(l), Known::Check, "{l}");
        }
    }

    #[test]
    fn what_checks_nothing_is_not_taken_for_a_check() {
        for l in [
            "ls",
            "ls tests",
            "cat test.py",
            "echo cargo test",
            "grep -r test .",
            "git status",
            "npm install",
            "npm ci",
            "npm run dev",
            "cargo add serde",
            "cargo fmt",
            "ruff format .",
            "black .",
            "pip install pytest",
            "python3 -m pip install pytest",
            "python3 -m http.server",
            "make clean",
            "pytest --version",
            "pytest --collect-only -q",
            "python3 -m pytest --co",
            "cargo test -- --list",
            "cargo build --help",
            "go test ./... -list .",
            "npx jest --listTests",
            "dotnet restore",
            "go mod tidy",
            "sed -i s/a/b/ test_a.py",
            "",
        ] {
            assert_eq!(of(l), Known::Other, "{l}");
        }
    }

    #[test]
    fn a_program_run_is_told_by_its_file() {
        assert_eq!(of("python3 app.py --x"), Known::Program("app.py".into()));
        assert_eq!(of("python3 -m pkg.main"), Known::Program("pkg/main.py".into()));
        assert_eq!(of("node src/a.js"), Known::Program("src/a.js".into()));
        assert_eq!(of("./tool.sh a"), Known::Program("./tool.sh".into()));
        assert_eq!(of("cargo run -- a"), Known::Project);
        assert_eq!(of("go run ."), Known::Project);
    }
}

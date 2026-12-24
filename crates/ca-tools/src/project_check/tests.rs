use super::*;

fn dir(files: &[(&str, &str)]) -> tempfile::TempDir {
    let d = tempfile::tempdir().expect("temp");
    for (name, body) in files {
        let p = d.path().join(name);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, body).expect("write");
    }
    d
}

fn narrow(files: &[(&str, &str)], tests: &[&str]) -> Option<String> {
    let d = dir(files);
    let p = nearest(d.path(), tests[0]).expect("a project");
    let tests: Vec<String> = tests.iter().map(|t| t.to_string()).collect();
    p.narrow(d.path(), &tests)
}

fn one(files: &[(&str, &str)], file: &str, name: &str) -> String {
    let d = dir(files);
    nearest(d.path(), file).expect("a project").one(d.path(), file, name).expect("a command")
}

const JEST: &str = r#"{"scripts":{"test":"jest --ci"}}"#;

#[test]
fn the_nearest_project_above_a_file_counts() {
    let d = dir(&[
        ("package.json", r#"{"scripts":{"build":"tsc"}}"#),
        ("web/package.json", JEST),
        ("web/src/package.json", r#"{"type":"module"}"#),
        ("web/src/a.ts", ""),
        ("svc/go.mod", "module x"),
        ("py/pyproject.toml", "[project]"),
        ("py/tests/test_a.py", "import unittest"),
        ("api/A.sln", ""),
        ("api/src/A.csproj", "<Project/>"),
        ("jvm/settings.gradle", ""),
        ("jvm/app/build.gradle", ""),
        ("mvn/pom.xml", ""),
    ]);
    let at = |f: &str| nearest(d.path(), f).map(|p| (p.dir, p.whole));
    let is = |a: &str, b: &str| Some((a.to_string(), b.to_string()));
    assert_eq!(at("web/src/a.ts"), is("web", "npm test --silent"), "one with no test script is passed over");
    assert_eq!(at("svc/x/a.go"), is("svc", "go test ./..."));
    assert_eq!(
        at("py/tests/test_a.py"),
        is("py", "python3 -m unittest discover -s tests"),
        "not the folder of the tests, which is no package"
    );
    std::fs::write(d.path().join("py/tests/__init__.py"), "").expect("write");
    assert_eq!(at("py/tests/test_a.py"), is("py", "python3 -m unittest"));
    assert_eq!(at("api/src/A.cs"), is("api", "dotnet test"), "a project that tests nothing is passed over");
    assert_eq!(at("jvm/app/src/A.java"), is("jvm", "gradle test"));
    assert_eq!(at("mvn/src/A.java"), is("mvn", "mvn -q test"));
    assert_eq!(at("a.ts"), None);
    assert_eq!(of_root(d.path()), None);
}

#[test]
fn a_crate_is_run_from_its_workspace() {
    let d = dir(&[
        ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\nexclude = [\n  \"fuzz\",\n]\n"),
        ("crates/a/Cargo.toml", "[package]\nversion = \"1\"\nname = \"ca-a\"\n[dependencies]\nname = \"x\""),
        ("fuzz/Cargo.toml", "[package]\nname = \"fz\""),
        ("both/Cargo.toml", "[workspace]\n[package]\nname = \"both\""),
        ("both/in/Cargo.toml", "[package]\nname = \"in\""),
    ]);
    let p = nearest(d.path(), "crates/a/src/x.rs").expect("found");
    assert_eq!((p.dir.as_str(), p.own.as_str(), p.package.as_deref()), ("", "crates/a", Some("ca-a")));
    assert_eq!(p.whole, "cargo test");
    let p = nearest(d.path(), "fuzz/src/x.rs").expect("found");
    assert_eq!((p.dir.as_str(), p.package.as_deref()), ("fuzz", Some("fz")), "left out of the workspace");
    let p = nearest(d.path(), "both/in/src/x.rs").expect("found");
    assert_eq!((p.dir.as_str(), p.whole.as_str()), ("both", "cargo test --workspace"));
}

#[test]
fn each_runner_is_given_the_files_in_its_own_way() {
    let ws = [("Cargo.toml", "[workspace]"), ("c/a/Cargo.toml", "[package]\nname = \"a\"")];
    let is = |a: &str| Some(a.to_string());
    assert_eq!(narrow(&ws, &["c/a/src/x/y.rs"]), is("cargo test -p a x::y::"));
    assert_eq!(narrow(&ws, &["c/a/src/x/mod.rs", "c/a/src/z.rs"]), is("cargo test -p a -- x:: z::"));
    assert_eq!(narrow(&ws, &["c/a/src/lib.rs", "c/a/src/z.rs"]), is("cargo test -p a"));
    assert_eq!(narrow(&ws, &["c/a/tests/it.rs", "c/a/tests/big/main.rs"]), is("cargo test -p a --test it --test big"));
    assert_eq!(
        narrow(&ws, &["c/a/src/z.rs", "c/a/tests/it.rs"]),
        is("cargo test -p a z:: && cargo test -p a --test it")
    );
    assert_eq!(narrow(&ws, &["c/a/tests/common/mod.rs"]), None, "no target of its own");
    // A test file that the one beside it takes in by its path is a module of that one.
    let beside = [
        ("Cargo.toml", "[package]\nname = \"a\""),
        ("src/x/y.rs", "#[cfg(test)]\n#[path = \"y_tests.rs\"]\nmod tests;\n"),
        ("src/lib.rs", "#[path = \"lib_tests.rs\"]\nmod checks;\n"),
    ];
    assert_eq!(narrow(&beside, &["src/x/y_tests.rs"]), is("cargo test -p a x::y::tests::"));
    assert_eq!(narrow(&beside, &["src/x/z_tests.rs"]), is("cargo test -p a x::z_tests::"));
    assert_eq!(one(&beside, "src/x/y_tests.rs", "adds"), "cargo test -p a -- --exact x::y::tests::adds");
    assert_eq!(one(&beside, "src/lib_tests.rs", "adds"), "cargo test -p a -- --exact checks::adds");
    let web = [("web/package.json", JEST)];
    assert_eq!(narrow(&web, &["web/src/a b.test.ts"]), is("npx --no-install jest \"src/a b.test.ts\""));
    let vite = [("package.json", r#"{"scripts":{"test":"vitest"}}"#)];
    assert_eq!(narrow(&vite, &["a.test.ts", "b.test.ts"]), is("npx --no-install vitest run a.test.ts b.test.ts"));
    let mocha = [("package.json", r#"{"scripts":{"test":"mocha"}}"#)];
    assert_eq!(narrow(&mocha, &["a.test.ts"]), None);
    assert_eq!(narrow(&[("go.mod", "")], &["p/a_test.go", "p/b_test.go", "c_test.go"]), is("go test . ./p"));
    let py = [("pytest.ini", "")];
    assert_eq!(narrow(&py, &["tests/test_a.py"]), is("python3 -m pytest -q tests/test_a.py"));
    let cases = [("test_a.py", "import unittest")];
    assert_eq!(narrow(&cases, &["test_a.py"]), is("python3 -m unittest test_a.py"));
    assert_eq!(
        narrow(&[("A.sln", "")], &["t/CarTests.cs", "t/BusTests.cs"]),
        is("dotnet test --filter \"FullyQualifiedName~CarTests|FullyQualifiedName~BusTests\"")
    );
    assert_eq!(narrow(&[("pom.xml", "")], &["src/test/java/ATest.java"]), is("mvn -q test -Dtest=ATest"));
    let g = [("settings.gradle", ""), ("a/b/build.gradle", "")];
    assert_eq!(narrow(&g, &["a/b/src/ATest.java"]), is("gradle :a:b:test --tests ATest"));
}

#[test]
fn one_test_is_run_by_its_name() {
    let ws = [("Cargo.toml", "[package]\nname = \"a\"")];
    assert_eq!(one(&ws, "src/x.rs", "tests::adds"), "cargo test -p a -- --exact x::tests::adds");
    assert_eq!(one(&ws, "src/lib.rs", "tests::adds"), "cargo test -p a -- --exact tests::adds");
    assert_eq!(one(&ws, "tests/it.rs", "adds"), "cargo test -p a --test it -- --exact adds");
    let py = [("pytest.ini", "")];
    assert_eq!(one(&py, "t/test_a.py", "TestX::test_y"), "python3 -m pytest -q t/test_a.py::TestX::test_y");
    let node = [("package.json", r#"{"scripts":{"test":"node --test"}}"#)];
    assert_eq!(
        one(&node, "sum.test.js", "adds (1)"),
        "node --test --test-name-pattern \"^adds \\\\(1\\\\)(?![^])\" sum.test.js",
        "no test whose name begins with it"
    );
    let cases = [("tests/test_a.py", "import unittest")];
    assert_eq!(one(&cases, "tests/test_a.py", "TestX::test_y"), "python3 -m unittest tests.test_a.TestX.test_y");
    assert_eq!(one(&[("go.mod", "")], "p/a_test.go", "TestX"), "go test ./p -v -count=1 -run '^TestX\\b'");
    assert_eq!(
        one(&[("package.json", JEST)], "a.test.ts", "adds (two)"),
        "npx --no-install jest a.test.ts -t \"adds \\\\(two\\\\)\""
    );
    assert_eq!(one(&[("pom.xml", "")], "ATest.java", "ATest::adds"), "mvn -q test -Dtest=\"ATest#adds\"");
    assert_eq!(
        one(&[("A.sln", "")], "t/A.cs", "N::ATests::adds"),
        "dotnet test --filter \"FullyQualifiedName~ATests.adds\""
    );
}

#[test]
fn a_command_goes_to_its_folder_from_where_it_is_run() {
    assert_eq!(in_folder("", "", "x"), "x");
    assert_eq!(in_folder("web", "", "x"), "cd web && x");
    assert_eq!(in_folder("", "a/b", "x"), "cd ../.. && x");
    assert_eq!(in_folder("a/c", "a/b", "x"), "cd ../c && x");
    assert_eq!(in_folder("a", "a/b", "x"), "cd .. && x");
    assert_eq!(in_folder("a/b/c", "a/b", "x"), "cd c && x");
    assert_eq!(in_folder("my web", "", "x"), "cd \"my web\" && x");
}

#[test]
fn a_word_a_shell_would_read_is_quoted() {
    assert_eq!(quoted("a/b-c.ts"), "a/b-c.ts");
    assert_eq!(quoted("a$b `c` \"d\""), "\"a\\$b \\`c\\` \\\"d\\\"\"");
    assert_eq!(quoted(""), "\"\"");
}

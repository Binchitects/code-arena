use std::sync::Arc;

use super::*;

fn files(all: &[(&str, &str)]) -> Files {
    all.iter().map(|(p, t)| (p.to_string(), Arc::new(Entry::of(p, t, t.len() as u64, 1)))).collect()
}

fn on_disk(all: &[(&str, &str)]) -> (tempfile::TempDir, Files) {
    let d = tempfile::tempdir().expect("temp");
    for (p, t) in all {
        let f = d.path().join(p);
        std::fs::create_dir_all(f.parent().expect("parent")).expect("mkdir");
        std::fs::write(f, t).expect("write");
    }
    (d, files(all))
}

fn given(a: &Affected) -> Vec<(&str, String)> {
    a.tests.iter().map(|(t, w)| (t.as_str(), w.words())).collect()
}

#[test]
fn tests_that_use_a_changed_name_come_before_imports_and_names() {
    let f = files(&[
        ("shop/cart.py", "def add_item(c):\n    return 1\n\ndef drop_item(c):\n    return 2\n"),
        ("tests/test_checkout.py", "from shop import checkout\ndef test_a():\n    add_item(1)\n"),
        ("tests/test_drop.py", "def test_b():\n    drop_item(1)\n"),
        ("tests/test_wide.py", "import shop.cart\ndef test_c():\n    pass\n"),
        ("tests/test_cart.py", "def test_d():\n    pass\n"),
        ("tests/test_other.py", "def test_e():\n    pass\n"),
    ]);
    let a = affected(&f, &[Changed { path: "shop/cart.py".into(), lines: Some(vec![(2, 2)]) }]);
    assert_eq!(
        given(&a),
        [
            ("tests/test_checkout.py", "uses add_item".to_string()),
            ("tests/test_wide.py", "imports shop/cart.py".to_string()),
            ("tests/test_cart.py", "named after shop/cart.py".to_string()),
        ],
        "only what changed: the other function's test is left out"
    );
    let whole = affected(&f, &[Changed::whole("shop/cart.py")]);
    assert_eq!(whole.tests.len(), 4);
}

#[test]
fn a_changed_test_and_a_rust_files_own_tests_come_first() {
    let f = files(&[
        ("src/a.rs", "pub fn parse_all() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n"),
        ("src/b.rs", "pub fn other() {}\n"),
        ("tests/it.rs", "#[test]\nfn works() { parse_all(); }\n"),
        ("tests/own.rs", "#[test]\nfn own() {}\n"),
    ]);
    let a = affected(&f, &[Changed::whole("src/a.rs"), Changed::whole("src/b.rs"), Changed::whole("tests/own.rs")]);
    assert_eq!(
        given(&a),
        [
            ("tests/own.rs", "it changed".to_string()),
            ("src/a.rs", "tests of its own".to_string()),
            ("tests/it.rs", "uses parse_all".to_string()),
        ]
    );
}

#[test]
fn ten_files_at_most_and_the_rest_counted() {
    let mut all = vec![("lib.py".to_string(), "def shared_thing():\n    pass\n".to_string())];
    all.extend((0..14).map(|i| (format!("tests/test_{i:02}.py"), "shared_thing()\n".to_string())));
    let all: Vec<(&str, &str)> = all.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let a = affected(&files(&all), &[Changed::whole("lib.py")]);
    assert_eq!((a.tests.len(), a.more), (MOST, 4));
}

#[test]
fn a_test_is_named_after_its_file_in_each_languages_way() {
    for (t, p) in [
        ("tests/test_foo.py", "a/foo.py"),
        ("a/foo_test.go", "a/foo.go"),
        ("a/foo.test.ts", "a/foo.ts"),
        ("a/__tests__/foo-bar.spec.tsx", "a/foo_bar.tsx"),
        ("t/FooTests.cs", "s/Foo.cs"),
        ("tests/test_pkg.py", "pkg/__init__.py"),
    ] {
        assert!(named_after(t, p), "{t} {p}");
    }
    assert!(!named_after("tests/test_food.py", "foo.py"));
    assert!(!named_after("tests/test.py", "foo.py"));
}

#[test]
fn imports_are_told_by_their_last_part_and_its_folder() {
    let e = |p: &str, t: &str| Entry::of(p, t, 1, 1);
    let py = e("t.py", "from shop.cart import x\n");
    assert!(imports(&py, "shop/cart.py"));
    assert!(!imports(&py, "bank/cart.py"));
    let ts = e("t.test.ts", "import { x } from \"../src/cart\";\n");
    assert!(imports(&ts, "web/src/cart.ts"));
    let go = e("t_test.go", "import (\n\t\"example.com/x/cart\"\n)\n");
    assert!(imports(&go, "cart/add.go"));
}

#[test]
fn a_change_in_two_projects_is_checked_in_both() {
    let (d, f) = on_disk(&[
        ("Cargo.toml", "[workspace]\n"),
        ("a/Cargo.toml", "[package]\nname = \"a\"\n"),
        ("a/src/x.rs", "pub fn parse_all() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn t() {}\n}\n"),
        ("web/package.json", r#"{"scripts":{"test":"vitest"}}"#),
        ("web/cart.ts", "export function addItem() {}\n"),
        ("web/cart.test.ts", "addItem();\n"),
    ]);
    let both = [Changed::whole("a/src/x.rs"), Changed::whole("web/cart.ts")];
    let c = checks(d.path(), "", &f, &both, None);
    assert_eq!(
        c.line().as_deref(),
        Some(
            "Run `cargo test -p a x:: && (cd web && npx --no-install vitest run cart.test.ts)` first, then `cargo test && (cd web && npm test --silent)`"
        )
    );
    let c = checks(d.path(), "web", &f, &both[1..], None);
    assert_eq!(
        c.line().as_deref(),
        Some("Run `npx --no-install vitest run cart.test.ts` first, then `npm test --silent`")
    );
    let c = checks(d.path(), "", &f, &both[1..], Some("make ci"));
    assert_eq!(c.then.as_deref(), Some("make ci"), "verify.command stands in the project's place");
    assert!(c.text().ends_with(BY_NAME));
    assert_eq!(c.json()["tests"][0]["file"], "web/cart.test.ts");
}

#[test]
fn nothing_to_run_is_said_so() {
    let (d, f) = on_disk(&[("a.py", "def go_far():\n    pass\n")]);
    let c = checks(d.path(), "", &f, &[Changed::whole("a.py")], None);
    assert_eq!(c.line(), None);
    assert!(c.text().contains("set verify.command"), "{}", c.text());
    assert_eq!(checks(d.path(), "", &f, &[], None).text(), "Nothing changed.");
    assert_eq!(checks(d.path(), "", &f, &[], Some("make ci")).text(), "Nothing changed. Run `make ci`.");
}

#[test]
fn the_tests_of_each_language_are_listed_with_their_lines() {
    let (d, f) = on_disk(&[
        (
            "src/a.rs",
            "fn no() {}\n#[cfg(test)]\nmod tests {\n    fn help() {}\n    #[test]\n    fn adds() {}\n    #[tokio::test]\n    async fn waits() {}\n}\n",
        ),
        (
            "tests/test_a.py",
            "def help():\n    pass\ndef test_one():\n    pass\nclass TestX:\n    def test_two(self):\n        pass\n",
        ),
        ("p/a_test.go", "func TestMain(m *testing.M) {}\nfunc TestAdd(t *testing.T) {}\nfunc Testify() {}\n"),
        ("a.test.ts", "describe('x', () => {\n  it('adds two', () => {});\n  test.only(\"isn't\", () => {});\n});\n"),
        (
            "CartTest.java",
            "class CartTest {\n  @Test\n  void adds() {\n  }\n  @Test\n  @Tag(\"x\")\n  public void drops() {\n  }\n  void help() {\n  }\n}\n",
        ),
    ]);
    let all: Vec<(String, usize)> = list(d.path(), &f).into_iter().map(|t| (t.id, t.line)).collect();
    let all: Vec<(&str, usize)> = all.iter().map(|(a, b)| (a.as_str(), *b)).collect();
    assert_eq!(
        all,
        [
            ("CartTest.java::CartTest::adds", 3),
            ("CartTest.java::CartTest::drops", 7),
            ("a.test.ts::adds two", 2),
            ("a.test.ts::isn't", 3),
            ("p/a_test.go::TestAdd", 2),
            ("src/a.rs::tests::adds", 6),
            ("src/a.rs::tests::waits", 8),
            ("tests/test_a.py::test_one", 3),
            ("tests/test_a.py::TestX::test_two", 6),
        ]
    );
    let at = |id: &str| find(d.path(), &f, id);
    assert_eq!(at("tests::adds"), Ok(("src/a.rs".into(), "tests::adds".into())));
    assert_eq!(at("tests/test_a.py::TestX::test_two"), Ok(("tests/test_a.py".into(), "TestX::test_two".into())));
    let text = "import unittest\nfrom django import test\n\nclass Sums(unittest.TestCase):\n    def test_a(self): pass\n\nclass More(\n    Sums,\n):\n    def test_b(self): pass\n\nclass Pages(test.SimpleTestCase):\n    def test_c(self): pass\n\nclass Helper(object):\n    def test_d(self): pass\n\nclass Loop(Loop):\n    def test_e(self): pass\n";
    let (d, f) = on_disk(&[("tests/test_sums.py", text)]);
    let names: Vec<String> = list(d.path(), &f).into_iter().map(|t| t.name).collect();
    assert_eq!(names, ["Sums::test_a", "More::test_b", "Pages::test_c"], "by what a class is made from");
    assert!(at("nope").is_err_and(|e| e.contains("tests --list")));
}

//! The Java shell's own files held against the protocol and against the rules it is built by, by reading them: Java is
//! compiled in CI alone, and this runs wherever the program is built.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use ca_phone::wire::names::{Way, all, find};

fn main_folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../android/app/src/main")
}

fn read(name: &str) -> String {
    std::fs::read_to_string(main_folder().join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// Every Java file of the shell: its name and its text without comments.
fn java() -> Vec<(String, String)> {
    let mut files: Vec<_> = std::fs::read_dir(main_folder().join("java/codearena/shell"))
        .unwrap()
        .map(|f| f.unwrap().path())
        .map(|p| {
            let text = std::fs::read_to_string(&p).unwrap();
            let code: Vec<&str> = text.lines().filter(|l| !l.trim_start().starts_with(['*', '/'])).collect();
            (p.file_name().unwrap().to_string_lossy().into_owned(), code.join("\n"))
        })
        .collect();
    files.sort();
    files
}

/// The words of `text` between `before` and the next quotation mark.
fn quoted<'a>(text: &'a str, before: &str) -> Vec<&'a str> {
    text.split(before).skip(1).filter_map(|t| t.split('"').next()).collect()
}

#[test]
fn the_shell_says_and_hears_what_is_on_the_protocols_lists() {
    let mut said = BTreeSet::new();
    let mut heard = BTreeSet::new();
    for (_, text) in java() {
        said.extend(quoted(&text, "Line.of(\"").into_iter().map(str::to_string));
        said.extend(quoted(&text, " of(\"").into_iter().map(str::to_string));
        heard.extend(quoted(&text, "case \"show_").into_iter().map(|n| format!("show_{n}")));
    }
    assert!(said.contains("shell_keys") && said.contains("shell_sheet"), "{said:?}");
    for name in &said {
        assert!(find(Way::ShellToEngine, name).is_some(), "the engine knows no {name}");
    }
    assert!(heard.contains("show_sheet") && heard.contains("show_pairing"), "{heard:?}");
    let told: BTreeSet<String> = all(Way::EngineToShell).map(str::to_string).collect();
    assert!(heard.is_subset(&told), "{heard:?} {told:?}");
}

/// What another app, a page or a backup could come in by, and what the app asks of the phone.
#[test]
fn the_manifest_opens_one_screen_and_asks_for_what_is_used() {
    let text = read("AndroidManifest.xml");
    let asked: Vec<&str> = quoted(&text, "<uses-permission android:name=\"android.permission.");
    assert_eq!(asked, ["INTERNET", "CAMERA", "USE_BIOMETRIC", "POST_NOTIFICATIONS"]);
    assert_eq!(text.matches("<activity").count(), 1);
    assert_eq!(text.matches("android:exported=\"true\"").count(), 1);
    for other in ["<service", "<receiver", "<provider", "android:debuggable", "networkSecurityConfig"] {
        assert!(!text.contains(other), "{other}");
    }
    assert!(text.contains("android:usesCleartextTraffic=\"false\""));
    assert!(text.contains("android:allowBackup=\"false\""));
    // Moved from phone to phone it would be of no use either: the keys stay in the old one's keystore.
    assert!(text.contains("android:dataExtractionRules=\"@xml/kept_here\""));
    let rules = read("res/xml/kept_here.xml");
    for part in ["cloud-backup", "device-transfer"] {
        let inside = rules.split(&format!("<{part}>")).nth(1).unwrap().split(&format!("</{part}>")).next().unwrap();
        for domain in ["root", "file", "database", "sharedpref", "external"] {
            assert!(inside.contains(&format!("<exclude domain=\"{domain}\"")), "{part}: {domain}");
        }
        assert!(!inside.contains("<include"));
    }
}

/// The web view has the app's own page and nothing else: no files of the phone's, no object of Java's in the page, no
/// address but the page's, and no look at the app from outside.
#[test]
fn the_web_view_has_no_way_but_the_channel() {
    let files = java();
    let main = &files.iter().find(|(n, _)| n == "Main.java").unwrap().1;
    for must in
        ["setAllowFileAccess(false)", "setAllowContentAccess(false)", "Files.POLICY", "web.loadUrl(Files.START)"]
    {
        assert!(main.contains(must), "{must}");
    }
    assert_eq!(main.matches("loadUrl(").count(), 1);
    for (name, text) in &files {
        for never in [
            "addJavascriptInterface",
            "evaluateJavascript",
            "setWebContentsDebuggingEnabled",
            "loadData",
            "AllowFileAccessFromFileURLs",
            "AllowUniversalAccessFromFileURLs",
            "proceed()",
        ] {
            assert!(!text.contains(never), "{name}: {never}");
        }
    }
}

/// The key "yes" is asked of the person at one place, and only after the rule was asked (`Shown.take`).
#[test]
fn the_fingerprint_is_asked_for_behind_the_rule_alone() {
    let files = java();
    let uses = |word: &str| -> Vec<&str> {
        files.iter().flat_map(|(n, t)| std::iter::repeat_n(n.as_str(), t.matches(word).count())).collect()
    };
    assert_eq!(uses(".authenticate("), ["Keys.java"]);
    assert_eq!(uses("keys.yes("), ["App.java"]);
    let app = &files.iter().find(|(n, _)| n == "App.java").unwrap().1;
    let sign = app.split("public void sign(").nth(1).unwrap().split("@Override").next().unwrap();
    let (rule, asked) = (sign.find("shown.take(sheet)").unwrap(), sign.find("keys.yes(").unwrap());
    assert!(rule < asked, "{sign}");
}

/// What a person reads is in one file, and none of it sends them to a terminal, which a phone has not.
#[test]
fn no_sentence_names_a_command() {
    let text = read("res/values/strings.xml");
    let words: Vec<&str> =
        text.split("<string name=").skip(1).filter_map(|t| t.split('>').nth(1)?.split('<').next()).collect();
    assert!(words.len() > 10, "{words:?}");
    for w in words {
        assert!(!w.contains("code-arena") && !w.contains('`') && !w.contains("--"), "{w}");
    }
}

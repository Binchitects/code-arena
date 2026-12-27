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

/// The brackets of a Java file that are code: what stands in its strings, its signs and its comments is left out, and
/// each has the number of its line.
fn brackets(text: &str) -> Vec<(usize, char)> {
    let (mut all, mut line, mut signs) = (Vec::new(), 1, text.chars().peekable());
    while let Some(c) = signs.next() {
        match c {
            '\n' => line += 1,
            '"' | '\'' => {
                while let Some(s) = signs.next().filter(|s| *s != c) {
                    assert!(s != '\n', "line {line}: a string ends in its own line");
                    if s == '\\' {
                        signs.next();
                    }
                }
            }
            '/' if signs.peek() == Some(&'/') => while signs.next_if(|s| *s != '\n').is_some() {},
            '/' if signs.next_if_eq(&'*').is_some() => {
                let mut before = ' ';
                for s in signs.by_ref() {
                    line += usize::from(s == '\n');
                    if (before, s) == ('*', '/') {
                        break;
                    }
                    before = s;
                }
            }
            '(' | ')' | '[' | ']' | '{' | '}' => all.push((line, c)),
            _ => {}
        }
    }
    all
}

/// Every bracket of the shell's Java, its tests' too, is closed by its own kind, and a file's class by the file's last
/// one: a bracket too many or too few would be found only where Java is compiled.
#[test]
fn every_bracket_of_the_java_is_closed_and_the_class_by_the_last_one() {
    let sets = main_folder().join("..");
    let mut files = 0;
    for folder in ["main/java/codearena/shell", "test/java/codearena/shell"] {
        for file in std::fs::read_dir(sets.join(folder)).unwrap().map(|f| f.unwrap().path()) {
            let (name, text) = (file.display(), std::fs::read_to_string(&file).unwrap());
            let (mut open, mut classes) = (Vec::new(), 0);
            for (line, c) in brackets(&text) {
                match c {
                    '(' | '[' | '{' => {
                        classes += usize::from(open.is_empty() && c == '{');
                        open.push((line, c));
                    }
                    _ => {
                        let begun = open.pop().unwrap_or_else(|| panic!("{name}:{line}: {c} closes nothing"));
                        assert!(
                            ["()", "[]", "{}"].contains(&format!("{}{c}", begun.1).as_str()),
                            "{name}:{line}: {begun:?}"
                        );
                    }
                }
            }
            assert!(open.is_empty(), "{name}: not closed: {open:?}");
            assert_eq!(classes, 1, "{name}: its class is closed before its end");
            files += 1;
        }
    }
    assert!(files > 40, "{files}");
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
    for name in &said {
        assert!(find(Way::ShellToEngine, name).is_some(), "the engine knows no {name}");
    }
    // All of them, both ways: a message nobody says or answers is a screen that does nothing.
    let names = |way| -> BTreeSet<String> { all(way).map(str::to_string).collect() };
    assert_eq!(said, names(Way::ShellToEngine));
    assert_eq!(heard, names(Way::EngineToShell));
}

/// What another app, a page or a backup could come in by, and what the app asks of the phone.
#[test]
fn the_manifest_opens_one_screen_and_asks_for_what_is_used() {
    let text = read("AndroidManifest.xml");
    let asked: Vec<&str> = quoted(&text, "<uses-permission android:name=\"android.permission.");
    assert_eq!(
        asked,
        [
            "INTERNET",
            "CAMERA",
            "USE_BIOMETRIC",
            "POST_NOTIFICATIONS",
            "ACCESS_NETWORK_STATE",
            "FOREGROUND_SERVICE",
            "FOREGROUND_SERVICE_DATA_SYNC",
            "WAKE_LOCK",
            "HIDE_OVERLAY_WINDOWS",
        ]
    );
    assert_eq!(text.matches("<activity").count(), 1);
    assert_eq!(text.matches("android:exported=\"true\"").count(), 1);
    // The one service keeps the app running while a run is watched. No other app can speak to it.
    let service = text.split("<service").nth(1).unwrap().split('>').next().unwrap();
    assert_eq!(text.matches("<service").count(), 1);
    assert!(service.contains("android:name=\".Stay\"") && service.contains("android:exported=\"false\""), "{service}");
    for other in ["<receiver", "<provider", "android:debuggable", "networkSecurityConfig"] {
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

/// The text of a method of Java's, from its name to the end of its body: a brace alone at four blanks.
fn method<'a>(text: &'a str, name: &str) -> &'a str {
    text.split(name).nth(1).unwrap_or_else(|| panic!("no {name}")).split("\n    }\n").next().unwrap()
}

/// The key "yes" is asked of the person at one place, and only after the rule was asked (`Shown.take`). The other
/// question for the person opens the locked app, and has no key in its hand.
#[test]
fn the_fingerprint_is_asked_for_behind_the_rule_alone() {
    let files = java();
    let text = |name: &str| -> &str { &files.iter().find(|(n, _)| n == name).unwrap().1 };
    let uses = |word: &str| -> Vec<&str> {
        files.iter().flat_map(|(n, t)| std::iter::repeat_n(n.as_str(), t.matches(word).count())).collect()
    };
    let keys = text("Keys.java");
    assert_eq!(uses(".authenticate("), ["Keys.java", "Keys.java"]);
    assert_eq!(uses("new BiometricPrompt.CryptoObject("), ["Keys.java"]);
    let yes = method(keys, "void yes(");
    assert!(yes.contains(".authenticate(new BiometricPrompt.CryptoObject(signature)"), "{yes}");
    let person = method(keys, "void person(");
    assert!(person.contains(".authenticate("), "{person}");
    for never in ["Signature", "Crypto", "signature(", "given"] {
        assert!(!person.contains(never), "{never}: {person}");
    }
    assert_eq!(uses("keys.yes("), ["App.java"]);
    assert_eq!(uses("keys.person("), ["App.java"]);
    let sign = method(text("App.java"), "public void sign(");
    let (rule, asked) = (sign.find("shown.take(sheet)").unwrap(), sign.find("keys.yes(").unwrap());
    assert!(rule < asked, "{sign}");
    // Nor while the app is locked.
    assert!(sign.find("away.locked()").unwrap() < asked, "{sign}");
}

/// A press on Allow counts for the sheet as the person read it: its title and its warning too, not its rows alone. And
/// the buttons that say yes to something take no touch that came through another app's window.
#[test]
fn a_yes_is_for_what_was_read_and_is_pressed_under_no_other_window() {
    let files = java();
    let text = |name: &str| -> &str { &files.iter().find(|(n, _)| n == name).unwrap().1 };
    let sheet = method(text("App.java"), "private void sheet(");
    assert!(sheet.contains("shown.sheet(m.optLong(\"sheet\"), question, Sheet.words(m), at.over)"), "{sheet}");
    let words = method(text("Sheet.java"), "static String words(JSONObject m)");
    for part in ["\"title\"", "\"warning\"", "\"rows\""] {
        assert!(words.contains(part), "{part}: {words}");
    }
    let covered = method(text("Parts.java"), "final void uncovered(");
    for flag in ["FLAG_WINDOW_IS_OBSCURED", "FLAG_WINDOW_IS_PARTIALLY_OBSCURED"] {
        assert!(covered.contains(flag), "{flag}");
    }
    for (name, button) in [
        ("Sheet.java", "uncovered(allow, foot)"),
        ("Front.java", "uncovered(allow, foot)"),
        ("Forms.java", "uncovered(yes, foot)"),
        ("Certs.java", "uncovered(yes, foot)"),
    ] {
        assert!(text(name).contains(button), "{name}: {button}");
    }
    assert!(method(text("Main.java"), "private void guard(").contains("setHideOverlayWindows(alone)"));
}

/// Allow wakes a moment after the drawing that has it, and the prompt for the finger goes with the state it was asked in.
#[test]
fn allow_sleeps_for_a_moment_and_the_prompt_ends_with_its_question() {
    let files = java();
    let text = |name: &str| -> &str { &files.iter().find(|(n, _)| n == name).unwrap().1 };
    let buttons = method(text("Sheet.java"), "private void buttons(");
    assert!(buttons.contains("boolean ready = may && at.allow && read && left == 0;"), "{buttons}");
    assert!(buttons.contains("allow.setEnabled(ready);"), "{buttons}");
    assert_eq!(text("Sheet.java").matches("allow.setEnabled(").count(), 1);
    let app = text("App.java");
    let sheet = method(app, "private void sheet(");
    assert!(sheet.contains("asked != null && at != Answer.SIGNING"), "{sheet}");
    assert!(method(app, "private void draw(").contains("shown.open() != askedFor || away.locked()"));
    // Behind another app nobody sees the sheet: the moment is counted in front alone, and begins anew there.
    assert!(buttons.contains("&& app.isFront()") && buttons.contains("moment.drawn(seen, now)"), "{buttons}");
    assert!(method(app, "void front(").contains("shown.isQuestion()) draw()"));
    // One the person closed changes nothing that stands there: no sign-in and no pairing is given up for it.
    assert!(sheet.find("shown.isClosed(").unwrap() < sheet.find(" leaves();").unwrap(), "{sheet}");
}

/// What the engine's parts begin with: the keys, then that the app is locked, before anything can be opened. And the
/// keys go when everything that needed them is gone.
#[test]
fn a_start_says_the_lock_and_the_keys_go_last() {
    let files = java();
    let app = &files.iter().find(|(n, _)| n == "App.java").unwrap().1;
    for name in ["public void onCreate(", "private void begun("] {
        let begins = method(app, name);
        assert!(begins.find("out.begin(keys::line)").unwrap() < begins.find("tellLock()").unwrap(), "{begins}");
    }
    assert!(!method(app, "void forget(").contains("keys"));
    let done = method(app, "private void forgotten(");
    assert!(done.find("keys::forget").unwrap() < done.find("out.begin(keys::line)").unwrap(), "{done}");
    assert_eq!(app.matches("keys::forget").count(), 1);
}

/// Pairing's and sign-in's screens are in no picture; the notice a locked screen may show has words of its own alone;
/// and where a password goes through nothing is written down.
#[test]
fn what_is_secret_is_in_no_picture_no_notice_and_no_log() {
    let files = java();
    let text = |name: &str| -> &str { &files.iter().find(|(n, _)| n == name).unwrap().1 };
    let main = text("Main.java");
    assert!(method(main, "private void guard(").contains("FLAG_SECURE"));
    let draw = method(main, "private void draw(boolean anew)");
    assert!(draw.contains("boolean secret = !app.locked() && app.shown.isSecret();"), "{draw}");
    assert!(draw.contains("guard(secret, asks || secret);"), "{draw}");
    // A certificate's number is compared, and a private key may be pasted by mistake.
    let secret = method(text("Shown.java"), "synchronized boolean isSecret()");
    let secret = secret.split("return true;").next().unwrap();
    for screen in ["FORM", "CAMERA", "DIGITS", "ARENA", "PASTE", "CERT"] {
        assert!(secret.contains(&format!("case {screen}:")), "{screen}");
    }
    let notices = text("Notices.java");
    assert!(notices.contains("static Notification lasting(Context app)"), "it is given no words");
    for (_, said) in notices.match_indices("setContent").map(|(i, m)| (m, &notices[i..])) {
        let said = said.lines().next().unwrap();
        assert!(said.contains("(app.getString(R.string.") || said.contains("setContentIntent("), "{said}");
    }
    assert_eq!(files.iter().filter(|(_, t)| t.contains("Notification.Builder(")).count(), 1);
    for name in [
        "Forms.java",
        "Certs.java",
        "Connect.java",
        "Way.java",
        "Cert.java",
        "Secret.java",
        "SignIn.java",
        "Out.java",
        "Line.java",
    ] {
        assert!(!text(name).contains("Log."), "{name}");
    }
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

/// What a build's own file says of picturing a screen with a secret (`res/values/bools.xml` of a source set).
fn pictures(set: &str) -> String {
    let text = read(&format!("../{set}/res/values/bools.xml"));
    text.split("<bool name=\"pictures\">").nth(1).unwrap().split('<').next().unwrap().to_string()
}

/// A screen with a secret is in a picture in one build alone: the try-out's, which is never given out, in Android's
/// emulator, started with the word for it. The build that is given out has no file that says yes, and no way to one.
#[test]
fn only_the_try_out_build_in_the_emulator_lets_a_secret_be_pictured() {
    assert_eq!((pictures("main").as_str(), pictures("debug").as_str()), ("false", "true"));
    // No other kind of build has a file that says anything of it, and the build's own words turn nothing round.
    let sets = main_folder().join("..");
    for set in std::fs::read_dir(&sets).unwrap() {
        let set = set.unwrap();
        let name = set.file_name().to_string_lossy().into_owned();
        let mut left = vec![set.path().join("res")];
        while let Some(folder) = left.pop().filter(|_| name != "main" && name != "debug") {
            for file in std::fs::read_dir(&folder).into_iter().flatten().map(|f| f.unwrap().path()) {
                if file.is_dir() {
                    left.push(file);
                } else {
                    let text = std::fs::read_to_string(&file).unwrap_or_default();
                    assert!(!text.contains("\"pictures\""), "{}", file.display());
                }
            }
        }
    }
    let build = std::fs::read_to_string(sets.join("../build.gradle")).unwrap();
    for never in ["pictures", "resValue", "sourceSets", "buildConfig", "debuggable", "initWith"] {
        assert!(!build.contains(never), "{never}");
    }
    let files = java();
    let uses = |word: &str| -> Vec<&str> {
        files.iter().flat_map(|(n, t)| std::iter::repeat_n(n.as_str(), t.matches(word).count())).collect()
    };
    let main = &files.iter().find(|(n, _)| n == "Main.java").unwrap().1;
    // The flag is set at one place, and what takes it off is said once, by the build first and by the emulator next.
    assert_eq!(uses("FLAG_SECURE"), ["Main.java"]);
    assert_eq!(uses("R.bool.pictures"), ["Main.java"]);
    assert!(method(main, "private void guard(").contains("setFlags(secret && !pictured ? flag : 0, flag)"));
    assert_eq!(main.matches("pictured = ").count(), 1);
    assert!(
        main.contains(
            "pictured = getResources().getBoolean(R.bool.pictures) && EMULATOR.equals(Build.HARDWARE) && asksForPictures();"
        ),
        "the build says it first"
    );
    assert!(main.contains("String EMULATOR = \"ranchu\";"));
    // The camera's own picture is in none, whoever asks.
    assert!(files.iter().find(|(n, _)| n == "Scan.java").unwrap().1.contains("picture.setSecure(true);"));
}

/// The sign-in's form is kept as it stands while a certificate is looked at over it, with the password in it. What the
/// computer says of its Arena meanwhile, which it may take a quarter of a minute to say, is in the form that is gone
/// back to: no address is signed in to that the person does not see.
#[test]
fn the_form_under_a_certificate_is_drawn_anew_when_its_words_changed() {
    let files = java();
    let text = |name: &str| -> &str { &files.iter().find(|(n, _)| n == name).unwrap().1 };
    let heard = method(text("App.java"), "private void signin(JSONObject m)");
    let there = heard.find("if (shown.what() == Shown.What.ARENA) {").unwrap();
    let stales = heard.find("if (shown.isIn(Shown.What.ARENA) && screen != null) screen.stales();").unwrap();
    assert!(there < stales && stales < heard.find("tell(").unwrap(), "{heard}");
    let draw = method(text("Main.java"), "private void draw(boolean anew)");
    assert!(draw.contains("what == keptOf && !stale"), "{draw}");
    assert!(draw.contains("if (!locked && kept != null && what == keptOf) typed = kept;"), "{draw}");
    assert!(method(text("Main.java"), "void stales(").contains("stale = true;"));
}

/// Nothing that was typed as a secret is behind the lock, not even in the form that is kept under a certificate: the
/// fields are emptied before the lock is drawn. The form that is there again says why it is empty, and nothing but that
/// it is so is remembered.
#[test]
fn the_lock_takes_what_was_typed_as_a_secret_and_the_form_says_so() {
    let files = java();
    let text = |name: &str| -> &str { &files.iter().find(|(n, _)| n == name).unwrap().1 };
    let main = text("Main.java");
    let draw = method(main, "private void draw(boolean anew)");
    let empties =
        draw.find("if (locked && (empties(front) | empties(kept))) app.signin.emptied = true;").expect("emptied");
    assert!(draw.find("locked = app.locked();").unwrap() < empties, "{draw}");
    assert!(empties < draw.find("kept = front;").unwrap());
    let how = method(main, "private static boolean empties(View from)");
    assert!(how.contains("for (int id : TYPED)") && how.contains("field.getText().clear();"), "{how}");
    // Every field that is no other one's to hold is on that list.
    let typed = main.split("int[] TYPED = {").nth(1).unwrap().split('}').next().unwrap();
    for name in ["Forms.java", "Certs.java", "Front.java"] {
        for call in ["secret(in, R.id.", "area(in, R.id."] {
            for id in text(name).split(call).skip(1).map(|t| t.split(',').next().unwrap()) {
                assert!(typed.contains(&format!("R.id.{id}")), "{name}: {id}");
            }
        }
    }
    let form = method(text("Forms.java"), "private View form()");
    for (field, gone) in [("arena_password", "arena_password_gone"), ("arena_key", "arena_key_gone")] {
        let field = form.find(&format!("secret(in, R.id.{field}, ")).unwrap();
        let said = form.find(&format!("if (at.emptied) speaks(note(in, say(R.string.{gone})));")).unwrap();
        assert!(field < said, "{form}");
    }
}

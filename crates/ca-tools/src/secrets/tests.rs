use super::*;

/// Letters and digits as a token has them: made here, so that no text of this repository looks like a real one.
fn made(n: usize, alphabet: &[u8], seed: u64) -> String {
    let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            char::from(alphabet[(x >> 33) as usize % alphabet.len()])
        })
        .collect()
}

const ANY: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
const HEX: &[u8] = b"0123456789abcdef";
const CAPITALS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const BASE64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const ADDRESS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn key(lines: usize, seed: u64) -> Vec<String> {
    let mut v = vec![format!("-----BEGIN {} PRIVATE KEY-----", "RSA")];
    v.extend((0..lines as u64).map(|i| made(64, BASE64, seed * 100 + i)));
    v.push(format!("{}==", made(22, BASE64, seed)));
    v.push(format!("-----END {} PRIVATE KEY-----", "RSA"));
    v
}

fn signed_token(seed: u64) -> String {
    format!("eyJ{}.eyJ{}.{}", made(33, ANY, seed), made(120, ADDRESS, seed + 1), made(43, ADDRESS, seed + 2))
}

/// A secret of each shape, with its kind.
fn every_shape(seed: u64) -> Vec<(&'static str, String)> {
    let a = |n: usize| made(n, ANY, seed);
    let d = |n: usize| made(n, ADDRESS, seed);
    let h = |n: usize| made(n, HEX, seed);
    vec![
        (GITHUB, format!("ghp_{}", a(36))),
        (GITHUB, format!("ghs_{}", a(36))),
        (GITHUB, format!("github_pat_{}_{}", a(22), made(59, ANY, seed + 1))),
        (GITLAB, format!("glpat-{}", d(20))),
        (SLACK, format!("xoxb-{}-{}-{}", "123456789012", "2109876543210", a(24))),
        (SLACK, format!("xoxp-1234567890-1234567890-1234567890-{}", h(32))),
        (AWS, format!("AKIA{}", made(16, CAPITALS, seed))),
        (GOOGLE, format!("AIza{}", d(35))),
        (API_KEY, format!("sk-{}", a(48))),
        (API_KEY, format!("sk-proj-{}", d(120))),
        (API_KEY, format!("sk-proj-{}", d(48))),
        (API_KEY, format!("sk-or-v1-{}", h(64))),
        (API_KEY, format!("whsec_{}", made(32, BASE64, seed))),
        (API_KEY, format!("sk_live_{}", a(24))),
        (ACCESS, format!("npm_{}", a(36))),
        (ACCESS, format!("hf_{}", a(34))),
        (ACCESS, format!("dop_v1_{}", h(64))),
        (ACCESS, format!("dckr_pat_{}", d(27))),
        (ACCESS, format!("hvs.{}", d(90))),
        (SIGNED, signed_token(seed)),
    ]
}

#[test]
fn a_token_of_each_known_shape_is_replaced_by_its_kind_and_the_text_around_it_stays() {
    let mut missed = vec![];
    for seed in 1..200 {
        for (shape, (kind, token)) in every_shape(seed).into_iter().enumerate() {
            for (before, after) in [
                ("", ""),
                ("key: ", "\n"),
                ("a \"", "\", b"),
                ("é=", " ü"),
                ("x\\n", "\\n"),
                ("(", ")."),
                ("\x1b[31m", "\x1b[0m"),
                ("https://h.io/?t=", "&b=1"),
            ] {
                let text = format!("{before}{token}{after}");
                if hide(&text) != format!("{before}{}{after}", marker(kind)) {
                    missed.push((shape, kind, seed));
                }
            }
        }
    }
    // A token made at random may read as a name, by chance: hardly ever, whatever its shape is.
    missed.sort_unstable();
    missed.dedup();
    for shape in 0..every_shape(1).len() {
        let of: Vec<_> = missed.iter().filter(|m| m.0 == shape).collect();
        assert!(of.len() <= 6, "{} of 199: {of:?}", of.len());
    }
}

#[test]
fn a_headers_an_addresses_and_a_named_value_are_hidden_and_their_names_stay() {
    let t = made(40, ANY, 7);
    let basic = base64::engine::general_purpose::STANDARD.encode(format!("ada:{}", made(9, ANY, 3)));
    for (text, want) in [
        (format!("Authorization: Bearer {t}\n"), "Authorization: Bearer [secret hidden: access token]\n".to_string()),
        (
            format!("authorization: bearer {}", signed_token(4)),
            "authorization: bearer [secret hidden: signed token]".into(),
        ),
        (format!("> Authorization: Basic {basic}\n"), "> Authorization: Basic [secret hidden: password]\n".into()),
        (
            format!("postgres://ada:{}@db.internal:5432/x", made(14, ANY, 5)),
            "postgres://ada:[secret hidden: password]@db.internal:5432/x".into(),
        ),
        (format!("AWS_SECRET_ACCESS_KEY={t}\n"), "AWS_SECRET_ACCESS_KEY=[secret hidden: secret value]\n".into()),
        (
            format!("{{\"client_secret\": \"{t}\", \"id\": 4}}"),
            "{\"client_secret\": \"[secret hidden: secret value]\", \"id\": 4}".into(),
        ),
        (format!("api-key: '{t}'"), "api-key: '[secret hidden: secret value]'".into()),
        (format!("GITHUB_TOKEN=ghp_{}", made(36, ANY, 9)), "GITHUB_TOKEN=[secret hidden: GitHub token]".into()),
    ] {
        assert_eq!(hide(&text), want);
        assert_eq!(hide(&want), want, "hidden again, it is the same");
    }
}

#[test]
fn a_clouds_secret_key_and_a_bearers_token_are_hidden_wherever_their_own_signs_fall() {
    let mut shown = [0, 0];
    for seed in 1..400 {
        let texts = [
            format!("aws_secret_access_key = {}\n", made(40, BASE64, seed)),
            format!("Authorization: Bearer {}\n", made(43, ADDRESS, seed)),
        ];
        for (n, t) in texts.iter().enumerate() {
            shown[n] += usize::from(!hide(t).ends_with("]\n"));
        }
    }
    assert!(shown.iter().all(|n| *n <= 4), "{shown:?} of 399");
}

#[test]
fn a_key_with_headers_of_its_own_is_hidden_where_a_search_leads_each_line_with_a_long_path() {
    let mut lines = key(8, 9);
    let headers =
        ["Proc-Type: 4,ENCRYPTED".to_string(), format!("DEK-Info: AES-128-CBC,{}", made(32, HEX, 4)), "".into()];
    lines.splice(1..1, headers);
    let lead = "/home/ada/projects/the-service/config/environments/production/certificates/server.pem";
    let text: String = lines.iter().enumerate().map(|(i, l)| format!("{lead}-{i}-{l}\n")).collect();
    let hid = hide(&text);
    assert!(!lines[4..].iter().any(|l| hid.contains(l.as_str())), "{hid}");
}

#[test]
fn a_private_key_goes_whole_however_its_lines_are_led_or_joined() {
    let lines = key(25, 3);
    let want = "before\n[secret hidden: private key]\nafter\n";
    let led = |f: &dyn Fn(usize, &str) -> String| {
        lines.iter().enumerate().map(|(i, l)| f(i, l)).collect::<Vec<_>>().join("\n")
    };
    assert_eq!(hide(&format!("before\n{}\nafter\n", lines.join("\n"))), want);
    assert_eq!(hide(&format!("before\n{}\nafter\n", lines.join("\r\n"))), want);
    assert_eq!(hide(&format!("{{\"k\":\"{}\"}}", lines.join("\\n"))), "{\"k\":\"[secret hidden: private key]\"}");
    for text in [
        led(&|i, l| format!("{:>6}\t{l}", i + 1)),
        led(&|i, l| format!("certs/server.pem-{i}-{l}")),
        led(&|_, l| format!("+{l}")),
        led(&|_, l| format!("    \"{l}\\n\" +")),
    ] {
        let hid = hide(&text).into_owned();
        assert!(hid.contains("[secret hidden: private key]"), "{hid}");
        assert!(!lines[1..lines.len() - 1].iter().any(|l| hid.contains(l.as_str())), "{hid}");
    }
    // One with no last line (a `head -5`) goes to the end of its body, and what follows stays.
    let hid = hide(&format!("{}\n\nThat was the start of it, and here is more.\n", lines[..5].join("\n"))).into_owned();
    assert_eq!(hid, "[secret hidden: private key]\n\nThat was the start of it, and here is more.\n");
}

#[test]
fn what_only_looks_like_a_secret_is_left_as_it_is() {
    let hex40 = made(40, HEX, 1);
    let hex64 = made(64, HEX, 2);
    let blob = made(4000, BASE64, 3);
    for text in [
        // Hashes, ids, lock files.
        format!("commit {hex40}"),
        format!("checksum = \"{hex64}\""),
        format!("token: {hex40}"),
        "550e8400-e29b-41d4-a716-446655440000".into(),
        "request_token=550e8400-e29b-41d4-a716-446655440000".into(),
        format!("\"integrity\": \"sha512-{}==\"", made(86, BASE64, 4)),
        format!("image@sha256:{hex64}"),
        format!("docker://registry.io/a:1@sha256:{hex64}"),
        // Pictures and other base64, in one line and in many.
        format!("data:image/png;base64,{blob}"),
        format!("src=\"data:font/woff2;base64,{}/sk-{}\"", &blob[..200], blob[200..260].replace(['+', '/'], "a")),
        format!("-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----", made(64, BASE64, 5)),
        format!("-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----", made(64, BASE64, 6)),
        format!("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI{} ada@host", made(43, BASE64, 7)),
        // Made-up keys, as fixtures and documents have them.
        "ghp_abcdefghijklmnopqrstuvwxyz0123456789".into(),
        format!("ghp_{}", "x".repeat(36)),
        "sk-1234567890abcdef1234567890abcdef".into(),
        "sk-your-api-key-goes-here-please-1".into(),
        "AKIAIOSFODNN7EXAMPLE and wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(),
        "aws_secret_access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(),
        "xoxb-your-token-here-1234567890".into(),
        "glpat-this-is-my-token-2024x".into(),
        "glpat-My-Token-For-CI-2024-B".into(),
        "sk-My-Button-With-Icon-2-And-Label-3-In-The-Toolbar-4".into(),
        "glpat-xxxxxxxxxxxxxxxxxxxx".into(),
        "Authorization: Bearer <token>, Authorization: Bearer $TOKEN, Bearer ${process.env.TOKEN1}".into(),
        "-----BEGIN RSA PRIVATE KEY-----\nnot-a-real-one\n-----END RSA PRIVATE KEY-----".into(),
        "if text.contains(\"-----BEGIN PRIVATE KEY-----\") { return Err(Error::PrivateKeyInTheTextOfThisMessage); }"
            .into(),
        // Names and code.
        "task-queue-worker-2024-abcdef1234567890abcd disk-usage".into(),
        "class=\"sk-circle-fade-dot-12 sk-folding-cube\"".into(),
        "npm_config_registry npm_package_dependencies_typescript2".into(),
        "let token = generateRandomSecretForTests2048(seed);".into(),
        "token: SomeVeryLongTypeName2WithGenerics<T>".into(),
        "password = os.environ[\"DATABASE_PASSWORD_2\"]".into(),
        "secret = config.production.databasePassword1".into(),
        "nextPageToken: \"CAUQAAdkL3mZ9pQ2xV7bN4tR8\"".into(),
        "token == otherToken1 && secret => Value2".into(),
        // Addresses.
        "https://github.com/a/b/blob/3f2a9c/src/Main.java#L10 git@github.com:a/b.git".into(),
        "postgres://postgres:postgres1@localhost:5432/dev redis://user:Pa55word9@127.0.0.1".into(),
        "https://user:p4sswordOne@ci.example.com/ https://{user}:{pass}@host/".into(),
        "http://localhost:5173/ and http://10.0.0.1:80/a@b".into(),
        "eyJhbGciOiJIUzI1NiJ9 alone, and eyJjb2xvcnMiOiB7fX0=".into(),
        "[secret hidden: GitHub token]".into(),
    ] {
        assert_eq!(hide(&text), text);
        let mut s = Secrets::default().stream();
        let mut out = s.push(text.as_bytes());
        out.extend(s.finish(false));
        assert_eq!(String::from_utf8_lossy(&out), text);
    }
}

/// Private keys that are in the repository on purpose, each a file of one key: of certificates for names that resolve
/// nowhere (`arena.invalid`), by themselves or by a CA nobody trusts, used by a stand-in server in tests
/// (crates/ca-net/tests/certs/make.sh).
const TEST_KEYS: [&str; 13] = [
    "crates/ca-net/tests/certs/arena.key",
    "crates/ca-net/tests/certs/by-arena.key",
    "crates/ca-net/tests/certs/named-ca-arena.key",
    "crates/ca-net/tests/certs/old-ca-arena.key",
    "crates/ca-net/tests/certs/other-ca-arena.key",
    "crates/ca-net/tests/certs/other-name.key",
    "crates/ca-net/tests/certs/own-bare.key",
    "crates/ca-net/tests/certs/own-default.key",
    "crates/ca-net/tests/certs/own-early.key",
    "crates/ca-net/tests/certs/own-expired.key",
    "crates/ca-net/tests/certs/own-one-name.key",
    "crates/ca-net/tests/certs/own-other.key",
    "crates/ca-net/tests/certs/own.key",
];

#[test]
fn no_file_of_this_repository_holds_what_would_be_hidden() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let (mut read, mut hit, mut keys) = (0, vec![], 0);
    // As git has them: what is built or installed beside them is not this repository's.
    for e in ignore::WalkBuilder::new(&root)
        .hidden(false)
        .filter_entry(|e| !matches!(e.file_name().to_str(), Some(".git" | "target" | "node_modules" | ".cargo-home")))
        .build()
        .flatten()
    {
        if e.file_type().is_some_and(|t| t.is_file())
            && let Ok(bytes) = std::fs::read(e.path())
        {
            read += 1;
            let hits = scan(&bytes, 0, End::Whole).hits;
            let at = e.path().strip_prefix(&root).expect("under the root");
            if TEST_KEYS.iter().any(|k| at == std::path::Path::new(k))
                && hits.len() == 1
                && hits[0].kind == "private key"
            {
                keys += 1;
                continue;
            }
            for h in hits {
                let line = bytes[..h.start].iter().filter(|b| **b == b'\n').count() + 1;
                hit.push(format!("{}:{line} {}", e.path().display(), h.kind));
            }
        }
    }
    assert!(read > 500, "{read} files read");
    assert!(hit.is_empty(), "{hit:#?}");
    assert_eq!(keys, TEST_KEYS.len(), "one that is gone is taken off the list");
}

fn in_pieces(text: &str, sizes: impl IntoIterator<Item = usize>) -> String {
    let (mut s, mut out, mut at) = (Secrets::default().stream(), vec![], 0);
    for n in sizes {
        let to = (at + n).min(text.len());
        out.extend(s.push(&text.as_bytes()[at..to]));
        at = to;
    }
    out.extend(s.push(&text.as_bytes()[at..]));
    out.extend(s.finish(false));
    String::from_utf8(out).expect("utf-8")
}

#[test]
fn a_secret_cut_in_two_or_in_many_pieces_is_hidden_as_when_it_comes_whole() {
    let mut text = String::from("start é\n");
    for (_, t) in every_shape(11) {
        text.push_str(&format!("a={t} and \"{t}\"\n"));
    }
    text.push_str(&format!("Authorization: Bearer {}\n{}\n", made(40, ANY, 7), key(12, 5).join("\n")));
    text.push_str(&format!("API_KEY={}\nmysql://ada:{}@db.internal/x\n", made(40, ANY, 8), made(14, ANY, 5)));
    text.push_str("-----BEGIN PRIVATE KEY----- in words only, then sk- and the end: gh");
    let want = hide(&text).into_owned();
    assert_eq!(want.matches(OPEN).count(), 2 * every_shape(11).len() + 4);
    for at in 0..=text.len() {
        assert_eq!(in_pieces(&text, [at]), want, "cut at {at}");
    }
    for n in [1, 2, 3, 7, 64, 100] {
        assert_eq!(in_pieces(&text, std::iter::repeat_n(n, text.len() / n)), want, "pieces of {n}");
    }
}

#[test]
fn nothing_of_a_token_is_given_before_it_is_known_and_an_output_cut_within_one_hides_its_part() {
    let token = format!("ghp_{}", made(36, ANY, 21));
    let mut s = Secrets::default().stream();
    assert_eq!(s.push(b"token is "), b"token is ");
    assert_eq!(s.push(&token.as_bytes()[..20]), b"");
    assert_eq!(s.finish(true), b"[secret hidden: GitHub token]");
    assert_eq!(hide_cut(&format!("x {}", &token[..20])), "x [secret hidden: GitHub token]");
    assert_eq!(hide_cut(&format!("a {}", key(4, 2)[..3].join("\n"))), "a [secret hidden: private key]");
    for names in ["the task-queue, sk-", "class=sk-fading-circle-2", "ghp_ and sk-loading-1"] {
        assert_eq!(hide_cut(names), names);
    }
    // A line with no end that begins no secret is shown as it comes.
    let mut s = Secrets::default().stream();
    assert_eq!(s.push(b"Listening on port 80"), b"Listening on port 80");
}

#[test]
fn a_token_longer_than_what_is_held_back_is_hidden_to_its_end() {
    let long = format!("eyJ{}.eyJ{}.{}", made(30, ANY, 1), made(40_000, ADDRESS, 2), made(43, ANY, 3));
    let text = format!("t {long} after");
    assert_eq!(hide(&text), "t [secret hidden: signed token] after");
    for n in [100, 4096, 8192] {
        assert_eq!(in_pieces(&text, std::iter::repeat_n(n, text.len() / n)), "t [secret hidden: signed token] after");
    }
}

#[test]
fn a_dash_where_a_long_tokens_part_ends_does_not_let_the_rest_of_it_out() {
    let start = format!("eyJ{}.eyJ{}", made(30, ANY, 1), made(HOLD, ANY, 2));
    for sign in ["-", "--", ".", "-."] {
        let (first, rest) = (format!("t {start}{sign}"), format!("{} after", made(900, ANY, 3)));
        let mut s = Secrets::default().stream();
        let mut out = s.push(first.as_bytes());
        out.extend(s.push(rest.as_bytes()));
        out.extend(s.finish(false));
        assert_eq!(String::from_utf8_lossy(&out), "t [secret hidden: signed token] after", "{sign}");
    }
}

#[test]
fn megabytes_of_hostile_text_take_time_in_step_with_their_length() {
    let of = |s: &str, n: usize| s.repeat(n / s.len() + 1);
    let head = "-----BEGIN PRIVATE KEY-----";
    let line = made(64, BASE64, 1);
    for piece in [
        "sk-",
        "eyJ-",
        "eyJaaaaaaaa.",
        "eyJaaaaaaa.eyJaaaaaaa-",
        "eyJaaaaaaa.eyJaaaaaaa.aaaaaaaaaaaaaaaaaa.",
        "ghp_",
        "token=",
        "token=a-",
        "Bearer ",
        "a://",
        "a://b:c",
        "-----",
        "-",
        "=",
        ":",
        head,
        "-----BEGIN PRIVATE KEY-----\n-----END ",
        "/sk-",
        "g",
        "\\n",
        &format!("{head}\n{line}\n"),
        &format!("{line}\n"),
    ] {
        // Were the time to grow with the square of the length, one of these would take hours.
        let text = of(piece, 2 << 20);
        let began = std::time::Instant::now();
        let whole = hide(&text).len();
        let mut s = Secrets::default().stream();
        let mut n: usize = text.as_bytes().chunks(8192).map(|c| s.push(c).len()).sum();
        n += s.finish(false).len();
        assert!(n > 0 && whole > 0);
        let took = began.elapsed();
        assert!(took.as_secs() < 60, "{:?}: {took:?}", &piece[..piece.len().min(40)]);
    }
    let head_then_one_line = format!("{head}\n{line}\n{}", "a".repeat(4 << 20));
    assert!(hide(&head_then_one_line).starts_with(OPEN));
}

#[test]
fn turned_off_nothing_is_hidden() {
    let token = format!("ghp_{}", made(36, ANY, 21));
    let s = Secrets::default();
    assert_ne!(s.hide(token.clone()), token);
    s.set(false);
    assert_eq!(s.hide(token.clone()), token);
    assert_eq!(s.stream().push(token.as_bytes()), token.as_bytes());
}

#[tokio::test]
async fn an_edit_that_would_write_a_marker_is_refused_and_the_file_stays() {
    use crate::{EditFile, ReadFile, Tool, WriteFile};
    let (d, ctx) = crate::testing::context();
    let file = d.path().join("env.txt");
    std::fs::write(&file, "KEY=abc\nmode=1\n").expect("write");
    let _ = ReadFile.run(serde_json::json!({"path": "env.txt"}), &ctx).await;
    for (tool, args) in [
        (
            &EditFile as &dyn Tool,
            serde_json::json!({"path": "env.txt", "old_string": "KEY=abc", "new_string": "KEY=[secret hidden: API key]"}),
        ),
        (
            &EditFile,
            serde_json::json!({"path": "env.txt", "edits": [{"old_string": "mode=1", "new_string": "mode=2"}, {"old_string": "KEY=abc", "new_string": "[secret hidden: password]"}]}),
        ),
        (&WriteFile, serde_json::json!({"path": "env.txt", "content": "KEY=[secret hidden: API key]\n"})),
        (
            &WriteFile,
            serde_json::json!({"path": "env.txt", "append": true, "content": "K=[secret hidden: private key]\n"}),
        ),
        (&WriteFile, serde_json::json!({"path": "new.txt", "content": "K=[secret hidden: GitHub token]\n"})),
    ] {
        let o = tool.run(args, &ctx).await;
        assert!(o.is_error && o.text.contains("[secret hidden: ") && o.text.contains("hid a secret"), "{}", o.text);
    }
    assert_eq!(std::fs::read_to_string(&file).expect("read"), "KEY=abc\nmode=1\n");
    assert!(!d.path().join("new.txt").exists());
    // A text about the markers, which holds one already, is still edited; and words that are none of ours are written.
    std::fs::write(&file, "It says [secret hidden: API key] there.\n").expect("write");
    let edit = serde_json::json!({"path": "env.txt", "old_string": "It says [secret hidden: API key] there", "new_string": "It shows [secret hidden: API key] here"});
    assert!(!EditFile.run(edit, &ctx).await.is_error);
    let plain = serde_json::json!({"path": "b.txt", "content": "[secret hidden: something] else\n"});
    assert!(!WriteFile.run(plain, &ctx).await.is_error);
}

#[cfg(unix)]
#[tokio::test]
async fn a_marker_written_to_a_pipe_nobody_feeds_is_refused_and_does_not_wait_for_ever() {
    let (d, ctx) = crate::testing::context();
    let made = std::process::Command::new("mkfifo").arg(d.path().join("pipe")).status().expect("mkfifo");
    assert!(made.success());
    let args = serde_json::json!({"path": "pipe", "content": "K=[secret hidden: API key]\n"});
    // On a thread of its own: were it to wait, the test would say so rather than wait too.
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || tell.send(edit_refused("write_file", &args, &ctx)));
    let why = told.recv_timeout(std::time::Duration::from_secs(20)).expect("it does not wait");
    assert!(why.is_some());
}

#[test]
fn a_file_in_another_encoding_that_holds_the_markers_words_keeps_them() {
    let (d, ctx) = crate::testing::context();
    let words = "It says [secret hidden: API key] there.\n";
    let bytes: Vec<u8> = [0xff, 0xfe].into_iter().chain(words.encode_utf16().flat_map(u16::to_le_bytes)).collect();
    std::fs::write(d.path().join("w.txt"), bytes).expect("write");
    let args = serde_json::json!({"path": "w.txt", "content": words});
    assert_eq!(edit_refused("write_file", &args, &ctx), None);
}

#[test]
fn a_key_in_a_diff_leaves_every_line_its_number_and_the_next_file_its_heading() {
    let k = key(3, 5);
    let added: String = k.iter().map(|l| format!("+{l}\n")).collect();
    let whole = format!("diff --git a/k.pem b/k.pem\n@@ -0,0 +1,7 @@\n{added}+let x = 1;\n");
    let hid = hide_in_diff(&whole);
    assert_eq!(hid.lines().count(), whole.lines().count(), "{hid}");
    assert!(hid.contains("+[secret hidden: private key]\n+…\n") && hid.ends_with("\n+…\n+let x = 1;\n"), "{hid}");
    assert!(k.iter().all(|l| !hid.contains(l.as_str())));
    // A key the hunk shows only the start of, and a long path right after it that could pass for a line of it.
    let path = format!("src/main/java/{}/Foo", made(30, ANY, 9));
    for head in [format!("diff --git a/{path} b/{path}"), format!("=== {path} (added)")] {
        let cut: String = k[..3].iter().map(|l| format!("+{l}\n")).collect();
        let hid = hide_in_diff(&format!("diff --git a/k.pem b/k.pem\n@@ -0,0 +1,3 @@\n{cut}{head}\n+y\n"));
        assert!(hid.contains(&format!("\n{head}\n+y\n")) && !hid.contains(&k[1]) && !hid.contains(&k[2]), "{hid}");
    }
    // Within one key a hunk's line stays, without the line of the file git writes after its numbers.
    let two = format!("+{}\n+{}\n@@ -9,2 +9,2 @@ {}\n+{}\n+{}\n", k[0], k[1], k[2], k[3], k[5]);
    let hid = hide_in_diff(&two);
    assert_eq!(hid, "+[secret hidden: private key]\n+…\n@@ -9,2 +9,2 @@\n+…\n+…\n");
    assert_eq!(hide_in_diff("no secret\n=== a\n"), "no secret\n=== a\n");
}

#[test]
fn a_keys_last_lines_shown_beside_a_change_are_hidden_too() {
    let k = key(4, 6);
    let tail = |lead: &str| k[3..].iter().map(|l| format!("{lead}{l}\n")).collect::<String>();
    // As git shows them, and with each line's number before it, as a request's changes are given.
    for (lead, was, is) in [(" ", "-a=1\n", "+a=2\n"), ("   12  ", "      -a=1\n", "   16 +a=2\n")] {
        let diff = format!("diff --git a/c b/c\n@@ -3,5 +3,5 @@\n{}{was}{is}", tail(lead));
        let hid = hide_in_diff(&diff);
        assert!(k[3..k.len() - 1].iter().all(|l| !hid.contains(l.as_str())), "{hid}");
        assert!(hid.contains("[secret hidden: private key]") && hid.ends_with(&format!("{was}{is}")), "{hid}");
        assert_eq!(hid.lines().count(), diff.lines().count(), "{hid}");
        assert_eq!(hide_in_diff(&hid), hid, "hidden once is hidden");
    }
    // What stands before the end of a certificate, or a line of words before a key's end, is no key.
    let cert = format!(" {}\n -----END CERTIFICATE-----\n", k[2]);
    assert_eq!(hide_in_diff(&cert), cert);
    let words = format!(" some words here\n {}\n", k[k.len() - 1]);
    assert_eq!(hide_in_diff(&words), words);
}

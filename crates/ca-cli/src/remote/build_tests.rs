//! Where a host's build is found, and the release it is fetched from: a server on this computer.

use sha2::{Digest, Sha256};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::super::tests::write_program;
use super::*;
use crate::ide_update::signed::Signing;

const RID: &str = "linux-arm64-static";
const BYTES: &[u8] = b"a made-up archive";

fn v() -> &'static str {
    ca_core::VERSION
}

/// Releases that have this version's build for [`RID`], listed with `sum`.
async fn releases(sum: &str) -> (MockServer, Releases) {
    let server = MockServer::start().await;
    let name = asset(v(), RID);
    for (file, body) in [("SHA256SUMS", format!("{sum}  {name}\n").into_bytes()), (name.as_str(), BYTES.to_vec())] {
        Mock::given(method("GET"))
            .and(path(format!("/releases/download/v{}/{file}", v())))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(&server)
            .await;
    }
    let of = Releases::local(&server.uri()).expect("local").with_signing(Signing::Absent);
    (server, of)
}

fn sum_of(b: &[u8]) -> String {
    Sha256::digest(b).iter().map(|b| format!("{b:02x}")).collect()
}

async fn asked(server: &MockServer) -> usize {
    server.received_requests().await.expect("kept").len()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_build_is_looked_for_here_before_a_release_is_asked_and_fetched_once() {
    let dir = tempfile::tempdir().expect("dir");
    let (data, own) = (dir.path().join("data"), dir.path().join("code-arena"));
    std::fs::create_dir_all(data.join("remote")).expect("dirs");
    std::fs::write(data.join("remote/mine"), "the person's").expect("file");
    write_program(&own, "this program");
    let (server, release) = releases(&sum_of(BYTES)).await;
    let source = Source { from: vec![release], barred: String::new() };
    let dirs = [data.join("remote")];
    let places = |own| Places { data: &data, dirs: &dirs, source: &source, own };
    // This program itself, when it is the very build; never for another system.
    let Ok(Build::Here(p)) = find(&places(Some((&own, RID))), RID).await else { panic!("not here") };
    assert_eq!((p, asked(&server).await), (own.clone(), 0));
    let found = find(&places(Some((&own, "linux-x64"))), RID).await.expect("there");
    let Build::There { release, size } = &found else { panic!("{found:?}") };
    assert_eq!(*size, Some(BYTES.len() as u64));
    // Looking wrote nothing: that waits for the person's yes.
    assert!(!data.join("remote-builds").exists());
    let mut last = 0;
    let file = fetch(release, &data, RID, |p| last = p).await.expect("fetched");
    assert_eq!((std::fs::read(&file).expect("file").as_slice(), last), (BYTES, 100));
    assert_eq!(file, data.join("remote-builds").join(v()).join(RID).join(asset(v(), RID)));
    assert_eq!(checked(&file), Ok(sum_of(BYTES)));
    // The next time it is here, and nobody is asked.
    let before = asked(&server).await;
    assert!(matches!(find(&places(None), RID).await, Ok(Build::Here(p)) if p == file));
    assert_eq!(asked(&server).await, before);
    // One that is not whole any more is fetched again, never sent.
    std::fs::write(&file, "half").expect("cut");
    assert!(checked(&file).is_err());
    assert!(matches!(find(&places(None), RID).await, Ok(Build::There { .. })));
    // The person's own comes first, and of theirs nothing was touched.
    let theirs = data.join("remote").join(asset(v(), RID));
    std::fs::write(&theirs, "theirs").expect("theirs");
    assert!(matches!(find(&places(Some((&own, RID))), RID).await, Ok(Build::Here(p)) if p == theirs));
    // Another version's goes, and nothing beside them that is no version.
    let old = data.join("remote-builds/1.0.0");
    let other = data.join("remote-builds/notes");
    std::fs::create_dir_all(&old).expect("old");
    std::fs::create_dir_all(&other).expect("other");
    forget_older(&data);
    assert!(!old.exists() && other.exists() && file.exists());
    assert_eq!(std::fs::read_to_string(data.join("remote/mine")).expect("file"), "the person's");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_build_that_is_not_the_one_listed_is_not_kept_and_why_none_is_had_is_said() {
    let dir = tempfile::tempdir().expect("dir");
    let (_server, release) = releases(&"0".repeat(64)).await;
    let e = fetch(&release, dir.path(), RID, |_| {}).await.expect_err("another file");
    assert!(e.contains(&asset(v(), RID)), "{e}");
    assert!(!dir.path().join("remote-builds").join(v()).join(RID).join(asset(v(), RID)).exists());
    // Nobody may be asked: it says why, and asks nobody.
    let barred = Source { from: vec![], barred: "GitHub is not asked: update.github is off.".into() };
    let places = Places { data: dir.path(), dirs: &[], source: &barred, own: None };
    assert_eq!(find(&places, RID).await.err().as_deref(), Some("GitHub is not asked: update.github is off."));
    // A release without a build for the host's system.
    let none = MockServer::start().await;
    let source = Source { from: vec![Releases::local(&none.uri()).expect("local")], barred: String::new() };
    let places = Places { source: &source, ..places };
    let e = find(&places, "osx-x64").await.expect_err("none");
    assert_eq!(e, format!("GitHub has no {}.", asset(v(), "osx-x64")));
}

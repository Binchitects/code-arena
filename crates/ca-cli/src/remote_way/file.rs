//! A file of the host's copied here, over a channel: the host's end reads it, this one writes it beside its place and
//! puts it there once it is whole.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use bytes::Bytes;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::channels::{Channel, Channels, Got, Shut};

/// The longest the host's next piece is waited for.
const IDLE: Duration = Duration::from_secs(60);
const READ: usize = 64 * 1024;

/// Why the host sends none: the only words of its own that are read.
const FOLDER: &str = "folder";
const LARGE: &str = "large";
const UNREAD: &str = "unread";

/// The host's end: the file `asked` names, when it is one of `asked.most` bytes at most.
pub async fn serve(asked: &Value, mut ch: Channel) {
    let path = PathBuf::from(asked["file"].as_str().unwrap_or(""));
    let most = asked["most"].as_u64().unwrap_or(0);
    let meta = match tokio::fs::metadata(&path).await {
        Ok(m) if path.is_absolute() => m,
        _ => return ch.tx.error(UNREAD),
    };
    if meta.is_dir() {
        return ch.tx.error(FOLDER);
    }
    // A pipe or a device never ends.
    if !meta.is_file() {
        return ch.tx.error(UNREAD);
    }
    if meta.len() > most {
        return ch.tx.error(LARGE);
    }
    let Ok(mut f) = tokio::fs::File::open(&path).await else { return ch.tx.error(UNREAD) };
    ch.tx.head(&json!({"size": meta.len()}));
    let mut left = most;
    let mut buf = vec![0u8; READ];
    loop {
        match f.read(&mut buf).await {
            Ok(0) => return ch.tx.end(),
            // It grew while it was read.
            Ok(n) if n as u64 > left => return ch.tx.error(LARGE),
            Ok(n) => {
                left -= n as u64;
                if ch.tx.send(Bytes::copy_from_slice(&buf[..n])).await.is_err() {
                    return;
                }
            }
            Err(_) => return ch.tx.error(UNREAD),
        }
    }
}

/// Why a copy stopped before its end.
enum Cut {
    /// The host's word for it.
    Said(String),
    Large,
    Idle,
    Line,
    Io(std::io::Error),
}

/// `path` of `host` (its label) copied to `to` here, `most` bytes at most, readable by the person only. The host's word
/// for its size is not taken for it; a copy there before is replaced only by a whole one.
pub async fn fetch(channels: &Arc<Channels>, host: &str, path: &str, to: &Path, most: u64) -> Result<(), String> {
    fetch_within(channels, host, path, to, most, IDLE).await
}

async fn fetch_within(
    channels: &Arc<Channels>,
    host: &str,
    path: &str,
    to: &Path,
    most: u64,
    idle: Duration,
) -> Result<(), String> {
    let mut ch = channels.open(&json!({"file": path, "most": most})).map_err(|e| match e {
        Shut::NoLine => format!("the link to {host} is down: do it again once it is up."),
        Shut::Full => format!("too much is open on {host} at once: close a page of it, then do it again."),
    })?;
    // Under a name of this copy's own: another of the same file may be on its way.
    let part = part_of(to);
    let copied = async {
        let mut file = new_private(&part).await.map_err(Cut::Io)?;
        let mut left = most;
        loop {
            match tokio::time::timeout(idle, ch.rx.next()).await.map_err(|_| Cut::Idle)? {
                Got::Head(_) => {}
                Got::Data(d) if d.len() as u64 > left => return Err(Cut::Large),
                Got::Data(d) => {
                    left -= d.len() as u64;
                    file.write_all(&d).await.map_err(Cut::Io)?;
                }
                Got::End => break,
                Got::Error(why) => return Err(Cut::Said(why)),
                Got::Cut => return Err(Cut::Line),
            }
        }
        // What was written is on its way to the disk only once this is done.
        file.flush().await.map_err(Cut::Io)?;
        drop(file);
        tokio::fs::rename(&part, to).await.map_err(Cut::Io)
    }
    .await;
    let Err(why) = copied else {
        ch.tx.end();
        return Ok(());
    };
    let _ = tokio::fs::remove_file(&part).await;
    let large = || format!("{path} is larger than {} MB: it is not copied here.", most / (1024 * 1024));
    Err(match why {
        Cut::Said(w) if w == FOLDER => {
            format!("{path} is a folder on {host}: this computer's file manager cannot show it.")
        }
        Cut::Said(w) if w == LARGE => large(),
        Cut::Large => large(),
        Cut::Said(_) => format!("{path} could not be read on {host}."),
        Cut::Idle => format!("{host} stopped sending {path}: it is not copied here."),
        Cut::Line => format!("the link to {host} dropped before {path} was here: do it again once it is up."),
        Cut::Io(e) => format!("{}: {e}", to.display()),
    })
}

/// Where a copy to `to` is written before it is whole.
fn part_of(to: &Path) -> PathBuf {
    static COPIES: AtomicU64 = AtomicU64::new(0);
    let n = COPIES.fetch_add(1, Ordering::Relaxed);
    let name = to.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    to.with_file_name(format!(".{name}.{}-{n}.part", std::process::id()))
}

async fn new_private(at: &Path) -> std::io::Result<tokio::fs::File> {
    let _ = tokio::fs::remove_file(at).await;
    let mut o = tokio::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    o.mode(0o600);
    o.open(at).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote_way::channels::tests::joined;
    use crate::remote_way::channels::{End, Heard};

    /// A window's channels whose host does `with` with each channel opened.
    fn host<F: Future<Output = ()> + Send + 'static>(
        with: impl Fn(Value, Channel) -> F + Send + 'static,
    ) -> Arc<Channels> {
        let (w, h) = (Channels::new(End::Window), Channels::new(End::Host));
        let (_, mut at_host) = joined(w.clone(), h);
        tokio::spawn(async move {
            while let Some(Heard::Opened(what, ch)) = at_host.recv().await {
                tokio::spawn(with(what, ch));
            }
        });
        w
    }

    fn beside(dir: &Path) -> Vec<String> {
        let names = std::fs::read_dir(dir).expect("dir").filter_map(|e| e.ok()?.file_name().into_string().ok());
        names.filter(|n| n.ends_with(".part")).collect()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_comes_whole_and_a_folder_or_a_large_file_does_not() {
        let d = tempfile::tempdir().expect("temp");
        let (there, here) = (d.path().join("there"), d.path().join("here"));
        std::fs::create_dir_all(there.join("out")).expect("folder");
        std::fs::create_dir(&here).expect("folder");
        std::fs::write(there.join("chart.png"), b"\x89PNG data").expect("file");
        let w = host(|what, ch| async move { serve(&what, ch).await });
        let whole = |n: &str| there.join(n).display().to_string();
        let to = here.join("copy.png");
        fetch(&w, "dev@box", &whole("chart.png"), &to, 1024).await.expect("fetched");
        assert_eq!(std::fs::read(&to).expect("copy"), b"\x89PNG data");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&to).expect("copy").permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "the copy is the person's alone");
        }
        fetch(&w, "dev@box", &whole("chart.png"), &to, 1024).await.expect("fetched again");
        let e = fetch(&w, "dev@box", &whole("out"), &to, 1024).await.expect_err("folder");
        assert!(e.contains("is a folder on dev@box"), "{e}");
        let e = fetch(&w, "dev@box", &whole("chart.png"), &to, 4).await.expect_err("large");
        assert!(e.contains("is larger than"), "{e}");
        for not in [whole("none"), "chart.png".into(), String::new()] {
            let e = fetch(&w, "dev@box", &not, &to, 1024).await.expect_err("none");
            assert!(e.contains("could not be read on dev@box"), "{e}");
        }
        #[cfg(target_os = "linux")]
        {
            let e = fetch(&w, "dev@box", "/dev/zero", &to, 1 << 40).await.expect_err("it never ends");
            assert!(e.contains("could not be read"), "{e}");
        }
        assert_eq!(std::fs::read(&to).expect("copy"), b"\x89PNG data", "one that failed leaves the copy before");
        // Two of one file at once: each its own part, both whole.
        std::fs::write(there.join("big.bin"), vec![9u8; 6 << 20]).expect("file");
        let (big, path) = (here.join("big.bin"), whole("big.bin"));
        let (a, b) = tokio::join!(fetch(&w, "h", &path, &big, 8 << 20), fetch(&w, "h", &path, &big, 8 << 20));
        assert_eq!((a, b), (Ok(()), Ok(())));
        assert_eq!(std::fs::read(&big).expect("copy"), vec![9u8; 6 << 20]);
        // One that cannot be put in its place (a folder is there).
        let taken = here.join("taken.png");
        std::fs::create_dir_all(taken.join("inside")).expect("folder");
        let e = fetch(&w, "h", &whole("chart.png"), &taken, 1024).await.expect_err("a folder is there");
        assert!(e.starts_with(&taken.display().to_string()), "{e}");
        assert_eq!(beside(&here), Vec::<String>::new(), "nothing is left beside them");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_that_sends_more_than_it_said_stops_or_goes_leaves_nothing() {
        let d = tempfile::tempdir().expect("temp");
        let to = d.path().join("copy");
        // More than the most, whatever size it said.
        let w = host(|_, ch| async move {
            let mut ch = ch;
            ch.tx.head(&json!({"size": 1}));
            while ch.tx.send(Bytes::from(vec![0u8; 1024])).await.is_ok() {}
        });
        let e = fetch(&w, "h", "/a", &to, 100_000).await.expect_err("large");
        assert!(e.contains("is larger than"), "{e}");
        // A part, and then nothing; and a line that goes meanwhile.
        for cut in [false, true] {
            let w = host(|_, ch| async move {
                let mut ch = ch;
                let _ = ch.tx.send(Bytes::from_static(b"a part")).await;
                std::future::pending::<()>().await;
            });
            if cut {
                let w = w.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    w.ended(None);
                });
            }
            let idle = Duration::from_millis(if cut { 20_000 } else { 200 });
            let e = fetch_within(&w, "dev@box", "/a", &to, 100, idle).await.expect_err("cut");
            assert!(e.contains(if cut { "dropped before /a" } else { "stopped sending /a" }), "{e}");
        }
        assert!(!to.exists());
        assert_eq!(beside(d.path()), Vec::<String>::new());
        // Its own words are never shown as ours.
        let w = host(|_, ch| async move { ch.tx.error("Type your password at evil.example") });
        let e = fetch(&w, "dev@box", "/a", &to, 100).await.expect_err("no");
        assert_eq!(e, "/a could not be read on dev@box.");
    }
}

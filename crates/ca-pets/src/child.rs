//! This program run again to read a stranger's pack ([`crate::CHILD`]): whatever its files do to a reader or a drawer,
//! they do it there, where time and memory have an end, and the window goes on.
//!
//! It is started in a folder of its own with `asked.json` there, and writes `said.json` beside it: what was asked, or
//! `faults`; a picture as `out.png`, a pack brought in as the folder `pack`. What holds it: ten seconds, and 512 MB (the
//! system's limit on Linux, a Job Object on Windows; macOS does not hold a program to its memory). It has no rule of the
//! system's against files or the network: the drawer in it opens neither (`draw.rs`), and `svg.rs` refuses what names
//! one.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::pack::{self, Files, fault};
use crate::{Fault, builtin};

/// How long it may take.
pub const TIMEOUT: Duration = Duration::from_secs(10);
/// The memory it may use.
pub const MOST_MEMORY: u64 = 512 * 1024 * 1024;
/// The largest picture taken back from it.
const MOST_PNG: u64 = 32 * 1024 * 1024;

/// A folder the child works in, gone when dropped.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new_in(work: &Path) -> std::io::Result<Scratch> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if n == 0 {
            sweep(work);
        }
        let dir = work.join(format!("{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        Ok(Scratch(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The folders a program that was ended left there, gone once they are an hour old.
fn sweep(work: &Path) {
    for e in std::fs::read_dir(work).into_iter().flatten().flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if old.is_some_and(|t| t > Duration::from_secs(3600)) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Has `program` (this one) do what is asked, in a folder under `work`: what it said and the folder it did it in, or the
/// faults it found. It is ended after `limit`.
pub fn ask(program: &Path, work: &Path, asked: &Value, limit: Duration) -> Result<(Value, Scratch), Vec<Fault>> {
    let what = || asked["path"].as_str().or(asked["id"].as_str()).unwrap_or_default().to_string();
    let cannot = |e: std::io::Error| vec![fault(what(), format!("It could not be looked at: {e}."))];
    let dir = Scratch::new_in(work).map_err(cannot)?;
    std::fs::write(dir.0.join("asked.json"), asked.to_string()).map_err(cannot)?;
    let mut cmd = std::process::Command::new(program);
    cmd.arg(crate::CHILD).arg(limit.as_secs().max(1).to_string()).current_dir(&dir.0);
    let null = std::process::Stdio::null;
    let mut child = cmd.stdin(null()).stdout(null()).stderr(null()).spawn().map_err(cannot)?;
    #[cfg(windows)]
    let _job = held(&child);
    let start = Instant::now();
    // A second over its own limit: it ends itself first.
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() > limit + Duration::from_secs(1) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(vec![too_long(&what(), limit)]);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => return Err(cannot(e)),
        }
    };
    if status.code() == Some(OUT_OF_TIME) {
        return Err(vec![too_long(&what(), limit)]);
    }
    let said = std::fs::read(dir.0.join("said.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    let Some(said) = said else {
        return Err(vec![fault(what(), "It could not be drawn: the program that draws it ended.")]);
    };
    if let Some(faults) = said["faults"].as_array() {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        return Err(faults.iter().map(|f| fault(text(&f["file"]), text(&f["why"]))).collect());
    }
    Ok((said, dir))
}

fn too_long(what: &str, limit: Duration) -> Fault {
    fault(what, format!("It took longer than {} seconds to draw.", limit.as_secs()))
}

/// The child's limits on Windows: its job, which ends it when dropped.
#[cfg(windows)]
fn held(child: &std::process::Child) -> Option<ca_pty::contain::Job> {
    let limits = ca_pty::contain::Limits {
        memory: MOST_MEMORY,
        cpu_seconds: TIMEOUT.as_secs() + 2,
        processes: 1,
        ..Default::default()
    };
    let job = ca_pty::contain::Job::new(&limits).ok()?;
    job.assign(child.id()).ok()?;
    Some(job)
}

/// The picture it drew: as large as it said, by the picture's own head.
pub fn picture(dir: &Scratch, size: (u32, u32)) -> Option<Vec<u8>> {
    let file = dir.0.join("out.png");
    if std::fs::metadata(&file).ok()?.len() > MOST_PNG {
        return None;
    }
    let png = std::fs::read(file).ok()?;
    (png_size(&png) == Some(size)).then_some(png)
}

/// A PNG's width and height, by its head.
pub fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    let side = |at: usize| Some(u32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?));
    (png.starts_with(b"\x89PNG\r\n\x1a\n") && png.get(12..16)? == b"IHDR").then_some(())?;
    side(16).zip(side(20))
}

/// Its exit code when its time was over.
const OUT_OF_TIME: i32 = 124;

/// This program run again as [`crate::CHILD`]: its exit code.
pub fn run(args: &[std::ffi::OsString]) -> i32 {
    let seconds = args.first().and_then(|a| a.to_str()).and_then(|s| s.parse::<u64>().ok()).unwrap_or(10).clamp(1, 60);
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(seconds));
        std::process::exit(OUT_OF_TIME);
    });
    #[cfg(unix)]
    {
        use nix::sys::resource::{Resource, setrlimit};
        let _ = setrlimit(Resource::RLIMIT_CPU, seconds + 2, seconds + 3);
        let _ = setrlimit(Resource::RLIMIT_AS, MOST_MEMORY, MOST_MEMORY);
        let _ = setrlimit(Resource::RLIMIT_FSIZE, MOST_PNG * 2, MOST_PNG * 2);
        let _ = setrlimit(Resource::RLIMIT_CORE, 0, 0);
    }
    let Some(asked) = std::fs::read("asked.json").ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else {
        eprintln!("This is how Code Arena draws the PET's characters; there is nothing asked here.");
        return 2;
    };
    let said = answer(&asked).unwrap_or_else(
        |faults| json!({"faults": faults.iter().map(|f| json!({"file": f.file, "why": f.why})).collect::<Vec<_>>()}),
    );
    match std::fs::write("said.json", said.to_string()) {
        Ok(()) => 0,
        Err(_) => 2,
    }
}

fn answer(asked: &Value) -> Result<Value, Vec<Fault>> {
    let (files, ours) = match asked["builtin"].as_str() {
        Some(id) => (builtin::files(id).ok_or_else(|| vec![fault(id, "There is no such character.")])?, true),
        None => (pack::read(Path::new(asked["path"].as_str().unwrap_or_default()))?, false),
    };
    match asked["do"].as_str().unwrap_or_default() {
        "look" => look(&files),
        "install" => install(&files, asked["sha256"].as_str().unwrap_or_default()),
        _ => strip(&files, ours, asked),
    }
}

/// The page shown before a pack is brought in, and its idle picture.
fn look(files: &Files) -> Result<Value, Vec<Fault>> {
    let report = crate::checked(files)?;
    let preview = preview(files)?;
    let mut said = json!({"report": report});
    for (key, value) in preview {
        said[key] = value;
    }
    Ok(said)
}

#[cfg(feature = "draw")]
fn preview(files: &Files) -> Result<Vec<(&'static str, Value)>, Vec<Fault>> {
    let pack = pack::whole(files, crate::is_ours(files))?;
    let state = crate::state::State::Idle;
    let drawn = crate::draw::strip(&pack, files, state, 144, &Default::default(), None).map_err(|f| vec![f])?;
    write("out.png", &drawn.png)?;
    let (w, h) = drawn.cell;
    let size = json!([w * drawn.ms.len() as u32, h]);
    Ok(vec![("size", size), ("cell", json!([w, h])), ("still", json!(drawn.still))])
}

#[cfg(not(feature = "draw"))]
fn preview(_files: &Files) -> Result<Vec<(&'static str, Value)>, Vec<Fault>> {
    Ok(Vec::new())
}

/// The pack written out as a folder, once it is the one that was shown.
fn install(files: &Files, sha256: &str) -> Result<Value, Vec<Fault>> {
    let pack = pack::whole(files, false)?;
    if pack::hash(files) != sha256 {
        return Err(vec![fault(pack.id, "It is not what was shown any more: look at it again.")]);
    }
    for (path, content) in files {
        let to = path.split('/').fold(PathBuf::from("pack"), |p, part| p.join(part));
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir).map_err(|e| vec![fault(path, format!("It cannot be written: {e}."))])?;
        }
        write(&to, content)?;
    }
    Ok(json!({"id": pack.id, "version": pack.version}))
}

fn write(to: impl AsRef<Path>, content: &[u8]) -> Result<(), Vec<Fault>> {
    let to = to.as_ref();
    std::fs::write(to, content)
        .map_err(|e| vec![fault(to.display().to_string(), format!("It cannot be written: {e}."))])
}

#[cfg(feature = "draw")]
fn strip(files: &Files, ours: bool, asked: &Value) -> Result<Value, Vec<Fault>> {
    use crate::state::State;
    let pack = pack::whole(files, ours)?;
    let state = pack.shows(asked["state"].as_str().and_then(State::parse).unwrap_or(State::Idle));
    let px = crate::height(asked["px"].as_u64().unwrap_or(0) as u32);
    let outline = asked["outline"].as_str().and_then(crate::names::rgb);
    let drawn =
        crate::draw::strip(&pack, files, state, px, &pack.colors(&asked["colors"]), outline).map_err(|f| vec![f])?;
    write("out.png", &drawn.png)?;
    Ok(json!({"shown": state.name(), "hash": drawn.hash, "cell": [drawn.cell.0, drawn.cell.1], "ms": drawn.ms,
        "play": drawn.play.name(), "still": drawn.still}))
}

#[cfg(not(feature = "draw"))]
fn strip(_files: &Files, _ours: bool, _asked: &Value) -> Result<Value, Vec<Fault>> {
    Err(vec![fault("", crate::NO_DRAWER)])
}

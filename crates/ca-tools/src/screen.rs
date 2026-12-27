//! `screenshot`: a picture of the person's screen, shown to the model and kept in `.code-arena/media`; and the same
//! picture for a person who asks for it themself (`/screenshot`). A screen can show anything, so the person is asked
//! each time the model wants one (`ca_agent::policy`); taking it is `ca_desk::screen`'s. It runs outside the commands'
//! sandbox and gives that nothing.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ca_desk::screen::{Ask, Taken};
pub use ca_desk::screen::{Here, What};
use ca_llm::ToolDef;
use ca_workspace::Workspace;
use serde_json::{Value, json};

use crate::media::{made_dir, media_file, shown_path};
use crate::{Context, Kind, Output, Tool};

pub const NAME: &str = "screenshot";

/// The longest wait before it is taken.
pub const MOST_DELAY: u64 = 10;

/// What is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub what: What,
    /// Seconds before it is taken, so that a menu can be opened or another window brought up.
    pub delay: u64,
    pub full: bool,
}

impl Wanted {
    /// The call's arguments; else what is wrong with them.
    fn read(args: &Value) -> Result<Wanted, String> {
        let what = match args["what"].as_str().unwrap_or("").trim() {
            "" | "screen" | "full" | "desktop" => What::Screen,
            "window" | "active" | "active window" => What::Window,
            other => return Err(format!("`what` is screen or window, not {other:?}.")),
        };
        let number = |v: &Value| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok());
        let delay = number(&args["delay"]).filter(|d| d.is_finite()).unwrap_or(0.0);
        let full = args["full"].as_bool().unwrap_or(args["full"] == "true");
        Ok(Wanted { what, delay: (delay.ceil().max(0.0) as u64).min(MOST_DELAY), full })
    }

    /// In words, as the person is asked about it: "the whole screen, in 5 s".
    pub fn words(&self) -> String {
        let what = match self.what {
            What::Screen => "the whole screen",
            What::Window => "one window",
        };
        match self.delay {
            0 => what.into(),
            s => format!("{what}, in {s} s"),
        }
    }
}

/// The picture that was taken, kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shot {
    pub file: PathBuf,
    /// Where it is and what it shows, in words.
    pub text: String,
}

/// Ends the taking when nobody waits for it: the turn was stopped.
struct Stops(Arc<AtomicBool>);

impl Drop for Stops {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Takes a picture and keeps it in the project's media folder. `say` is told what happens as it goes.
pub async fn take(here: &Here, ws: &Workspace, wanted: Wanted, say: &(dyn Fn(&str) + Sync)) -> Result<Shot, String> {
    here.screen()?;
    let what = match wanted.what {
        What::Screen => "the screen",
        What::Window => "one window",
    };
    for left in (1..=wanted.delay).rev() {
        say(&format!("Taking a picture of {what} in {left} s"));
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    say(&format!("Taking a picture of {what}"));
    let stop = Arc::new(AtomicBool::new(false));
    let stops = Stops(stop.clone());
    let (here, project, folder) = (here.clone(), ws.root().to_path_buf(), made_dir(ws)?);
    let taken = tokio::task::spawn_blocking(move || {
        here.take(&Ask { what: wanted.what, full: wanted.full, folder: &folder, project: &project, stop: &stop })
    });
    let taken = taken.await.map_err(|e| format!("No picture was taken: {e}"))??;
    drop(stops);
    kept(ws, taken).map_err(|e| format!("The picture was taken and could not be kept: {e}"))
}

fn kept(ws: &Workspace, taken: Taken) -> Result<Shot, String> {
    let file = media_file(ws, "screen", "png")?;
    write(&file, &taken.png).map_err(|e| format!("{}: {e}", file.display()))?;
    let ((w, h), was) = (taken.size, taken.was);
    let mut text = format!("A picture of {} is in {}, {w}×{h}", taken.shows, shown_path(&file, ws));
    if was != taken.size {
        text.push_str(&format!(" (brought down from {}×{}; full: true gives it whole)", was.0, was.1));
    }
    text.push('.');
    if let Some(left) = &taken.left {
        text.push_str(&format!(" The desktop keeps one of its own in {}.", left.display()));
    }
    if let Some(doubt) = taken.doubt {
        text.push_str(&format!(" {doubt}"));
    }
    Ok(Shot { file, text })
}

/// Written for the person alone to read: a screen may show what others on this computer should not.
fn write(file: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    open.open(file)?.write_all(bytes)
}

/// The tool, for where the person has a screen.
#[derive(Debug)]
pub struct Screenshot {
    here: Here,
}

impl Screenshot {
    /// None where there is no screen of the person's: the model is not offered what cannot be done.
    pub fn offered(here: Here) -> Option<Screenshot> {
        here.screen().is_ok().then_some(Screenshot { here })
    }
}

#[async_trait::async_trait]
impl Tool for Screenshot {
    fn def(&self) -> ToolDef {
        ToolDef {
            name: NAME.into(),
            description: "Takes a picture of the person's screen and shows it to you: \"take a screenshot\", \"look at my screen\". They are asked first. For a page you opened: browser_screenshot.".into(),
            parameters: json!({"type": "object", "properties": {
                "what": {"type": "string", "enum": ["screen", "window"], "description": "screen (default), or one window: the one they pick, or the active one."},
                "delay": {"type": "integer", "description": "Seconds to wait first, up to 10."},
                "full": {"type": "boolean", "description": "In full size, for small text."}}}),
        }
    }
    fn kind(&self) -> Kind {
        Kind::Shell
    }
    fn subject(&self, args: &Value) -> String {
        Wanted::read(args).map(|w| w.words()).unwrap_or_default()
    }
    /// A screen shows pages, mails and chats: text of strangers, as a page's picture does.
    fn outside(&self) -> bool {
        true
    }
    fn placed(&self, args: Value, _ctx: &Context) -> Result<Value, String> {
        Wanted::read(&args).map(|_| args)
    }
    async fn run(&self, args: Value, ctx: &Context) -> Output {
        let wanted = match Wanted::read(&args) {
            Ok(w) => w,
            Err(why) => return Output::error(why),
        };
        let say = |words: &str| {
            if let (Some(show), Some(call)) = (&ctx.progress, &ctx.call) {
                (show.0)(call, 0.0, None, words);
            }
        };
        match take(&self.here, &ctx.workspace, wanted, &say).await {
            Ok(shot) => {
                let mut o = Output::ok(shot.text);
                o.wrote.push(shot.file.clone());
                o.pictures.push(shot.file);
                o
            }
            Err(why) => Output::error(why),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::context;

    fn read(args: Value) -> Wanted {
        Wanted::read(&args).expect("read")
    }

    #[test]
    fn what_is_asked_for_is_read_and_said_in_words() {
        let tool = Screenshot { here: Here::with(&[("DISPLAY", ":0")]) };
        assert_eq!(read(json!({})), Wanted { what: What::Screen, delay: 0, full: false });
        assert_eq!(
            read(json!({"what": "window", "delay": "3", "full": true})),
            Wanted { what: What::Window, delay: 3, full: true }
        );
        for (delay, waits) in [(json!(99), 10), (json!(-1), 0), (json!(0.2), 1), (json!("soon"), 0), (json!(null), 0)] {
            assert_eq!(read(json!({"delay": delay})).delay, waits, "{delay}");
        }
        assert_eq!(tool.subject(&json!({})), "the whole screen");
        assert_eq!(tool.subject(&json!({"what": "window", "delay": 5})), "one window, in 5 s");
        // What it cannot take is said before the person is asked.
        let (_d, ctx) = context();
        assert!(tool.placed(json!({"what": "browser"}), &ctx).expect_err("no").contains("screen or window"));
        assert!(tool.placed(json!({"what": "screen"}), &ctx).is_ok());
    }

    #[test]
    fn it_is_offered_only_where_the_person_has_a_screen() {
        assert!(Screenshot::offered(Here::with(&[("DISPLAY", ":0"), ("SSH_TTY", "/dev/pts/1")])).is_none());
        if cfg!(target_os = "linux") {
            assert!(Screenshot::offered(Here::with(&[])).is_none());
        }
        let tool = Screenshot::offered(Here::with(&[("DISPLAY", ":0")])).expect("offered");
        let def = tool.def();
        // The words a person says, and where a page's picture is had instead.
        for words in ["take a screenshot", "look at my screen", "browser_screenshot"] {
            assert!(def.description.contains(words), "{}", def.description);
        }
        let size = serde_json::to_vec(&def.to_wire()).expect("json").len();
        assert!(size <= 620, "{size} B: it is sent with every request where there is a screen");
        assert!(tool.outside() && tool.kind() == Kind::Shell);
    }

    /// A stand-in's program. A process of its own writes it: one this program had open could be held by a process another
    /// test is starting, and running it then fails with "Text file busy".
    #[cfg(target_os = "linux")]
    fn program(path: &std::path::Path, text: &str) {
        let ok = std::process::Command::new("sh")
            .args(["-c", "printf %s \"$1\" > \"$2\" && chmod 755 \"$2\"", "sh", text])
            .arg(path)
            .status()
            .expect("sh");
        assert!(ok.success());
    }

    /// A desktop whose only program is a stand-in for grim, which gives this.
    #[cfg(target_os = "linux")]
    fn desk(does: &str) -> (tempfile::TempDir, Here) {
        let d = tempfile::tempdir().expect("temp");
        let mut png = Vec::new();
        // 2 × 1 pixels, one black and one white.
        base64::Engine::decode_vec(
            &base64::engine::general_purpose::STANDARD,
            "iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAAAAADRSSBWAAAAC0lEQVR4nGNg+A8AAQIBAEK+vGgAAAAASUVORK5CYII=",
            &mut png,
        )
        .expect("base64");
        std::fs::write(d.path().join("made.png"), png).expect("written");
        let text = format!("#!/bin/sh\nPATH=/usr/bin:/bin\ncd '{}'\n{does}\n", d.path().display());
        program(&d.path().join("grim"), &text);
        let here = Here::with(&[("WAYLAND_DISPLAY", "x"), ("PATH", &d.path().to_string_lossy())]);
        (d, here)
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn the_picture_is_kept_where_git_does_not_see_it_and_shown() {
        use std::os::unix::fs::PermissionsExt;
        let (_d, here) = desk("cp made.png \"$1\"");
        let (folder, mut ctx) = context();
        let said = Arc::new(std::sync::Mutex::new(Vec::new()));
        let heard = said.clone();
        ctx.call = Some("c1".into());
        ctx.progress = Some(crate::Reporter(Arc::new(move |call: &str, _, _, words: &str| {
            heard.lock().expect("heard").push(format!("{call}: {words}"));
        })));
        let o = Screenshot { here }.run(json!({"delay": 1}), &ctx).await;
        assert!(!o.is_error, "{}", o.text);
        assert_eq!((&o.wrote, o.pictures.len()), (&o.pictures, 1));
        let file = &o.pictures[0];
        let media = folder.path().canonicalize().expect("real").join(".code-arena").join("media");
        assert_eq!(file.canonicalize().expect("real").parent(), Some(media.as_path()));
        assert_eq!(std::fs::read_to_string(media.join(".gitignore")).expect("there"), "*\n");
        assert_eq!(std::fs::metadata(file).expect("there").permissions().mode() & 0o777, 0o600, "the person's alone");
        assert_eq!(std::fs::read_dir(&media).expect("read").count(), 2, "nothing else is left there");
        assert!(o.text.starts_with("A picture of the whole screen is in .code-arena/media/screen-"), "{}", o.text);
        assert!(o.text.ends_with(".png, 2×1."), "{}", o.text);
        let said = said.lock().expect("said").clone();
        assert_eq!(said, ["c1: Taking a picture of the screen in 1 s", "c1: Taking a picture of the screen"]);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_stopped_turn_takes_no_picture_afterwards() {
        let (d, here) = desk("echo $$ > pid; mv pid runs; exec sleep 600");
        let (_folder, ctx) = context();
        let tool = Screenshot { here };
        let runs = d.path().join("runs");
        {
            let call = tool.run(json!({}), &ctx);
            tokio::pin!(call);
            let began = async {
                while !runs.exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            };
            tokio::select! { _ = &mut call => panic!("it ended by itself"), () = began => {} }
        }
        let pid = std::fs::read_to_string(&runs).expect("a pid");
        let there = std::path::Path::new("/proc").join(pid.trim());
        let gone = async {
            while there.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(60), gone).await.expect("its program is ended");
    }

    #[tokio::test]
    async fn where_there_is_no_screen_it_says_why() {
        let (folder, ctx) = context();
        let o = Screenshot { here: Here::with(&[("SSH_CONNECTION", "x")]) }.run(json!({}), &ctx).await;
        assert!(o.is_error && o.text.contains("over SSH") && o.pictures.is_empty(), "{}", o.text);
        assert!(!folder.path().join(".code-arena").exists());
    }
}

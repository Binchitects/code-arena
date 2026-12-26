//! The person's screen, as a session has it: whether the one in front of them is this computer's, the tool that shows
//! it to the model, and `/screenshot`, with which they add a picture of it to their next message themself.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use ca_tools::Tool;
use ca_tools::screen::{Here, MOST_DELAY, Screenshot, Shot, Wanted, What};
use ca_workspace::Workspace;

use crate::ide_ext::{Sent, Shared, say};

/// Whether this folder is open in Arena's Code Studio too (`ide --connect`): set before the session is made.
static IN_STUDIO: AtomicBool = AtomicBool::new(false);

/// The folder is opened in Code Studio: whoever looks at it there may sit at another computer.
pub fn in_studio() {
    IN_STUDIO.store(true, Ordering::Relaxed);
}

/// Whose screen it would be where the person may not sit at this computer.
fn elsewhere(phone: bool, window: bool, studio: bool) -> Option<&'static str> {
    if phone {
        return Some(
            "This session is spoken to from a phone: the screen would be the computer's, not the one in front of \
                     you, so no picture is taken.",
        );
    }
    if window {
        return Some(
            "This window works on another computer: the screen would be that computer's, not the one in front of \
                     you, so no picture is taken.",
        );
    }
    studio.then_some(
        "This folder is open in Arena's Code Studio too, where you may sit at another computer: no picture is taken of \
         this one's screen.",
    )
}

/// Where the person sits at this computer: its screen. Else whose screen it would be, in words.
pub fn here() -> Result<Here, &'static str> {
    use crate::remote_face::{editor, phone, quiet, serving};
    let window = serving() && !editor() && !quiet() && !phone();
    if let Some(why) = elsewhere(phone(), window, IN_STUDIO.load(Ordering::Relaxed)) {
        return Err(why);
    }
    let here = Here::own();
    here.screen().map(|()| here)
}

/// The tool that shows the model the screen; none where the person has none here, and in a benchmark.
pub fn tool() -> Option<Arc<dyn Tool>> {
    let here = here().ok().filter(|_| !crate::bench::on())?;
    Some(Arc::new(Screenshot::offered(here)?))
}

/// What `/screenshot` is followed by; else how it is written.
pub fn wanted(rest: &str) -> Result<Wanted, String> {
    let mut wanted = Wanted { what: What::Screen, delay: 0, full: false };
    for word in rest.split_whitespace() {
        match word {
            "screen" => wanted.what = What::Screen,
            "window" => wanted.what = What::Window,
            "full" => wanted.full = true,
            _ => match word.trim_end_matches('s').parse::<u64>() {
                Ok(s) if s <= MOST_DELAY => wanted.delay = s,
                _ => {
                    return Err(format!(
                        "/screenshot [window] [SECONDS, up to {MOST_DELAY}] [full]: a picture of your screen, or of one \
                         window, for your next message. full keeps its size."
                    ));
                }
            },
        }
    }
    Ok(wanted)
}

/// Whether a line is `/screenshot` of the chat's own, and what follows it: a command or a skill of that name goes on
/// being theirs.
pub fn is_ours<'a>(line: &'a str, sources: &[ca_agent::library::Source]) -> Option<&'a str> {
    let rest = line.trim().strip_prefix("/screenshot")?;
    let whole = rest.is_empty() || rest.starts_with(char::is_whitespace);
    (whole && ca_agent::library::load(sources).slash("/screenshot").is_none()).then_some(rest.trim())
}

/// The first of what is said while a picture is taken: how long until then, not each second of it.
fn first(tell: impl Fn(&str) + Sync) -> impl Fn(&str) + Sync {
    let said = AtomicBool::new(false);
    move |words: &str| {
        if !said.swap(true, Ordering::Relaxed) {
            tell(&format!("{words}."));
        }
    }
}

/// `/screenshot` in the terminal, beside the keys: Esc or Ctrl+C stops it. The picture, to wait for the next message.
pub async fn in_terminal(
    rest: &str,
    ws: &Workspace,
    ui: crate::ui::Ui,
    keys: &mut tokio::sync::mpsc::UnboundedReceiver<crossterm::event::Event>,
) -> Result<Shot, String> {
    let wanted = wanted(rest)?;
    let here = here()?;
    let tell = first(|words: &str| ui.say(&ui.dim(&format!("{words} Esc stops it."))));
    let mut taken = std::pin::pin!(ca_tools::screen::take(&here, ws, wanted, &tell));
    loop {
        tokio::select! {
            shot = &mut taken => return shot,
            Some(ev) = keys.recv() => if crate::coverage_cli::stops(&ev) {
                return Err("Stopped: no picture was taken.".into());
            }
        }
    }
}

/// The pictures `/screenshot` took in the window or the page, which go with the next message: their ids, as the files
/// attached have them; and whether one is being taken.
#[derive(Default)]
pub struct Waits {
    ids: Mutex<Vec<String>>,
    taking: AtomicBool,
}

impl Waits {
    fn ids(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.ids.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// None is being taken any more, however it ended.
struct Taking(Arc<Waits>);

impl Drop for Taking {
    fn drop(&mut self) {
        self.0.taking.store(false, Ordering::SeqCst);
    }
}

/// `/screenshot` in the window, the page and the editor's extension: at once, whether a turn runs or not.
pub fn in_driver(sh: &Shared, rest: &str) {
    let waits = sh.kept.of::<Waits>();
    if rest == "clear" {
        waits.ids().clear();
        return say(&sh.out, "No picture of the screen goes with your next message.");
    }
    let (wanted, here) = match wanted(rest).and_then(|w| Ok((w, here()?))) {
        Ok(both) => both,
        Err(why) => return say(&sh.out, &why),
    };
    if waits.taking.swap(true, Ordering::SeqCst) {
        return say(&sh.out, "A picture is being taken already.");
    }
    let (sh, taking) = (sh.clone(), Taking(waits.clone()));
    tokio::spawn(async move {
        let _taking = taking;
        let out = sh.out.clone();
        let tell = first(move |words: &str| say(&out, words));
        let kept = match ca_tools::screen::take(&here, &sh.workspace, wanted, &tell).await {
            Ok(shot) => crate::ide_attach::taken(&sh, &shot.file).await.map(|id| (id, shot.text)),
            Err(why) => Err(why),
        };
        match kept {
            Ok((id, text)) => {
                waits.ids().push(id);
                say(&sh.out, &format!("{text} It goes with your next message; /screenshot clear lets it go."));
            }
            Err(why) => say(&sh.out, &why),
        }
    });
}

/// The pictures that wait go with a message the person sends here, beside those it has already. One that is a command
/// of the chat's own is no message, and a phone's is written away from this screen.
pub fn shape(sh: &Shared, sent: &mut Sent) {
    let waits = sh.kept.of::<Waits>();
    let from_phone = !sent.msg[crate::ide_phone::PHONE].is_null();
    if waits.ids().is_empty() || from_phone || sent.msg["type"] != "send" || !is_message(&sent.model) {
        return;
    }
    // The running turn reads only words: it waits for its own, and the pictures with it.
    if sent.meanwhile {
        sent.later = true;
        return;
    }
    let ids = std::mem::take(&mut *waits.ids());
    let mut all = sent.msg["attachments"].as_array().cloned().unwrap_or_default();
    all.extend(ids.into_iter().map(serde_json::Value::from));
    sent.msg["attachments"] = all.into();
}

/// Whether a line is words for the model, or a command or skill of the library's with some.
fn is_message(line: &str) -> bool {
    let first = line.split_whitespace().next().unwrap_or("");
    !line.starts_with('!') && !crate::ide_chat::builtins::BUILTINS.iter().any(|b| b.name == first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_is_read_as_it_is_written() {
        let read = |rest| wanted(rest).map(|w| (w.what, w.delay, w.full));
        assert_eq!(read(""), Ok((What::Screen, 0, false)));
        assert_eq!(read(" window 5"), Ok((What::Window, 5, false)));
        assert_eq!(read("full 3s"), Ok((What::Screen, 3, true)));
        for wrong in ["now", "11", "-1", "window soon"] {
            assert!(read(wrong).expect_err("no").starts_with("/screenshot [window]"), "{wrong}");
        }
        assert_eq!(is_ours("/screenshot window", &[]), Some("window"));
        assert_eq!((is_ours("/screenshots", &[]), is_ours("take a /screenshot", &[])), (None, None));
    }

    #[test]
    fn no_picture_is_taken_for_somebody_who_may_sit_elsewhere() {
        assert_eq!(elsewhere(false, false, false), None);
        assert!(elsewhere(true, false, false).is_some_and(|w| w.contains("from a phone")));
        assert!(elsewhere(false, true, false).is_some_and(|w| w.contains("that computer's")));
        assert!(elsewhere(false, false, true).is_some_and(|w| w.contains("Code Studio")));
    }

    #[test]
    fn a_picture_waits_for_words_and_not_for_a_command() {
        assert!(is_message("What is wrong here?") && is_message("/fix-tests like this"));
        for line in ["/model qwen", "/screenshot", "!ls"] {
            assert!(!is_message(line), "{line}");
        }
    }

    #[test]
    fn it_is_told_once_that_one_is_taken() {
        let heard = Mutex::new(Vec::new());
        let tell = first(|words: &str| heard.lock().expect("heard").push(words.to_string()));
        for words in ["Taking a picture of the screen in 2 s", "Taking a picture of the screen in 1 s"] {
            tell(words);
        }
        assert_eq!(*heard.lock().expect("heard"), ["Taking a picture of the screen in 2 s."]);
    }
}

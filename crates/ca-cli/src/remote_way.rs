//! What a window's one line to its host carries beside the session: `way` lines, each a piece of a channel. The host
//! asks this computer's Arena and its gateway through them, and the window opens the host's ports and reads its files.
//!
//! - `way{ch, open: {…}}`, `way{ch, data: base64}`, `way{ch, took: N}`, `way{ch, end}`, `way{ch, error}`. A host may
//!   open `arena` and nothing else, a window `port` and `file`.
//! - They go only where both hellos said `way: true`. The window's hello also says `door{…}` (what the host may ask
//!   through it), or lends the key (`arena`, with `ca` and `project`). The host's says `own_login`: it is signed in by
//!   itself. The hello's number (`remote_face::PROTOCOL`) is the same with and without them.
//! - `way` lines never come to the window's face or to the session's messages: they are taken out on each side before
//!   those, and written after the session's own lines, never before one that waits.
//!
//! Neither side says `way` yet. The window side is [`Here`] (this computer), the host's [`way_to`].

use std::path::PathBuf;

use ca_core::Secret;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::remote::Target;

pub mod channels;
pub mod file;
pub mod ports;

/// This computer's sign-in, for the hosts its windows are on.
#[derive(Clone, Default)]
pub struct Own {
    /// Arena's address, the key and the gateway's address, as the hello has them.
    pub arena: Option<(String, String, Option<String>)>,
    /// The hosts the person lets the key go to (`remote.sendKey`), as typed.
    pub send_key: Vec<String>,
}

impl Own {
    pub fn of(app: &crate::app::App) -> Own {
        let c = &app.connection;
        let arena = match (&c.url, &c.api_key) {
            (Some(u), Some(k)) => Some((u.clone(), k.expose().to_string(), c.gateway.clone())),
            _ => None,
        };
        Own { arena, send_key: app.settings.strings(&ca_settings::schema::REMOTE_SEND_KEY) }
    }
}

/// This computer's end, one for each window on a host. It is there from the window's start to its end, over all the
/// links between them; what a link carried ends with it.
pub struct Here {
    own: Own,
    host: Target,
    /// Where what is remembered of the host is (`remote::known`). Not looked at yet.
    #[allow(dead_code)]
    data: PathBuf,
    /// The window's face. Nothing is said to it yet.
    #[allow(dead_code)]
    to_ui: broadcast::Sender<String>,
}

impl Here {
    pub fn new(own: Own, host: Target, data: PathBuf, to_ui: broadcast::Sender<String>) -> Here {
        Here { own, host, data, to_ui }
    }

    /// What this window's hello says of all this, once the host's hello (`theirs`) is known to be of this version: the
    /// fields to put into it. The key is in it only when the person lets it go to that host.
    pub fn hello(&self, _theirs: &Value) -> Value {
        // As the person names the host, whole: `sara@box` is not `box`, which another user's link may name.
        let allowed = self.own.send_key.iter().any(|h| Target::parse(h).is_ok_and(|h| h == self.host));
        match &self.own.arena {
            Some((url, key, gateway)) if allowed => json!({"arena": {"url": url, "key": key, "gateway": gateway}}),
            _ => json!({}),
        }
    }

    /// A link is up, its hellos said: what is to be written to it beside the session's lines.
    pub fn begin(&self, _theirs: &Value) -> Pieces {
        Pieces {}
    }

    /// A `way` line of the host's. `Err`: the host broke the rules, and the link ends for that reason.
    pub fn heard(&self, _line: &str) -> Result<(), String> {
        Ok(())
    }

    /// The link is no more: every channel ends.
    pub fn ended(&self) {}

    /// The window is no more.
    pub fn gone(&self) {}
}

/// The `way` lines to be written to one link, in order.
pub struct Pieces {}

impl Pieces {
    /// The next line, without its end. The link's writer asks for it only when no line of the session's waits, and may
    /// drop the question for one that comes: what was not returned is not lost.
    pub async fn next(&mut self) -> String {
        std::future::pending().await
    }
}

/// What a session asks that a window may answer from its own computer.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)] // The models' and Arena's own clients do not ask yet.
pub enum To {
    Gateway,
    Arena,
    ArenaTools,
    CoreIntelTools,
    /// A provider of the person's own, by its name.
    Provider(String),
}

/// How it is asked.
#[allow(dead_code)] // There is no door yet.
pub enum Way {
    /// At its own address, with this computer's key: everywhere but in a driver whose window asks for it.
    Straight,
    /// Through the window's computer.
    Door(Through),
    /// The window's computer does not let this host ask it.
    Shut,
}

/// The driver's door to the window's computer, as an HTTP client asks through it.
#[derive(Clone)]
pub struct Through {
    /// It speaks to the door whatever an address says.
    pub client: reqwest::Client,
    /// The address asked in place of the true one, which stays the name things are kept by.
    pub url: String,
    /// The door's own key, made for this run: no key of Arena's.
    pub key: Secret,
}

/// How this process asks `to`: looked at each time a client is made.
pub fn way_to(_to: To) -> Way {
    Way::Straight
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote_face::{PROTOCOL, check, hello};

    #[test]
    fn a_hello_with_and_without_the_new_fields_is_taken_by_both_sides() {
        let version = ca_core::VERSION;
        let window = json!({"holds": true, "way": true, "door": {"tools": false}, "project": "p", "ca": "PEM"});
        let host = json!({"home": "/home/sara", "holds": true, "way": true, "own_login": true});
        for (said, more) in [("window", window), ("host", host)] {
            for more in [more, json!({})] {
                let v = hello(PROTOCOL, version, more);
                assert_eq!(check(&v, PROTOCOL, version, "host", said), Ok(()), "{v}");
                assert_eq!(crate::remote_face::Client::Window.check(&v), Ok(()), "{v}");
            }
        }
        // A window and a host of 2.13 say 2, and so does the editor's extension: the number is not to change for `way`.
        assert_eq!(PROTOCOL, 2);
    }
}

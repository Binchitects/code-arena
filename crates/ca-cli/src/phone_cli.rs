//! `code-arena phone ...`: phones on the command line. The commands are here and say that none of it is there yet; they
//! change nothing.

use clap::Subcommand;

use crate::phone;

#[derive(Subcommand, Debug)]
pub enum PhoneSub {
    /// Lets paired phones connect to this computer.
    On,
    /// Ends it: no phone can connect, and nothing listens.
    Off,
    /// Shows a code for the Android app to read, and asks you before a phone is let in.
    Add {
        /// Only this computer's present addresses, for a phone that is paired already.
        #[arg(long)]
        again: bool,
    },
    /// The paired phones and what each may do.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Takes a phone away: it cannot connect any more.
    #[command(arg_required_else_help = true)]
    Remove {
        name: Option<String>,
        /// Every phone, with a new key for this computer: no old code or pairing holds any more.
        #[arg(long, conflicts_with = "name")]
        all: bool,
    },
    /// Whether phones can connect, where this computer listens for them, and which are connected.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// The process phones are answered by (started by the IDE, or at login).
    #[command(hide = true)]
    Serve,
}

/// Its exit code.
pub fn run(sub: &PhoneSub) -> i32 {
    match sub {
        PhoneSub::Serve => phone::serve::run(),
        PhoneSub::On
        | PhoneSub::Off
        | PhoneSub::Add { .. }
        | PhoneSub::List { .. }
        | PhoneSub::Remove { .. }
        | PhoneSub::Status { .. } => {
            eprintln!("{}", phone::NOT_YET);
            1
        }
    }
}

/// The native window's messages, those of its Phones dialog taken out of them: the words of
/// `ca_phone::wire::names::LOCAL_TO_COMPUTER`, which go to the phone process over `guard::PHONE` and never to the
/// session's driver, so that no page and no extension can say them. What the process answers is put on `to_ui`, and a
/// `phone_code` gains the code's squares there (`size` and `dark`, a text of `size` times `size` signs `0` and `1`,
/// from `phone::qr`), as the window cannot reach this crate. Nothing is begun before the dialog's first word, and
/// nothing while `phone::on` is false.
///
/// Not there yet: every message goes on to the driver as it came, and nothing runs.
#[cfg(feature = "native")]
pub fn window(
    to_driver: tokio::sync::mpsc::UnboundedSender<(u64, serde_json::Value)>,
    _to_ui: &tokio::sync::broadcast::Sender<String>,
) -> tokio::sync::mpsc::UnboundedSender<(u64, serde_json::Value)> {
    to_driver
}

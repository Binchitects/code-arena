//! Where the turn (and a program's calls) keep secrets out: what a tool gave is hidden before it is shown, given to the
//! hooks, kept aside, recorded or sent; what read_file read is not altered, and the person is told once that it holds
//! one; and a change that would write one of our markers is refused before anyone is asked about it.

use ca_tools::{Context, Kind, Output, Tool, secrets};
use serde_json::Value;

use crate::turn::{Agent, Call, Events};

/// The group of the tools that are Code Arena's own ([`Tool::group`]).
const OWN: &str = "Code Arena's own";

/// Why a call that changes something may not run: it holds a marker of ours where it would be written.
pub(crate) fn refused(tool: &dyn Tool, name: &str, args: &Value, ctx: &Context) -> Option<String> {
    match name {
        "edit_file" | "write_file" => secrets::edit_refused(name, args, ctx),
        // Any of its text may end in a file: a command's, a program's, a server's that changes something.
        "run_shell" | crate::code_mode::RUN_CODE => secrets::marker_in_arguments(args),
        _ if tool.kind() != Kind::Read && tool.group() != OWN => secrets::marker_in_arguments(args),
        _ => None,
    }
}

impl Agent {
    /// What a call gave, its secrets hidden.
    pub(crate) fn hide_secrets(&self, call: &Call<'_>, mut o: Output, events: &mut dyn Events) -> Output {
        let hides = &self.ctx.secrets;
        if !hides.on() {
            return o;
        }
        if call.name == "read_file" {
            // The model writes back what it reads: a marker here would end in the file.
            if let Some(kind) = secrets::found(&o.text)
                && hides.tell_of(call.subject)
            {
                events.notice(&format!(
                    "{} holds what looks like a secret ({kind}). The model reads a file as it is, so it has it now.",
                    call.subject
                ));
            }
            return o;
        }
        o.text = hides.hide(o.text);
        o.whole = o.whole.map(|w| hides.hide(w));
        o
    }
}

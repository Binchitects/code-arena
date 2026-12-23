//! Where the turn (and a program's calls) keep secrets out: what a tool gave is hidden before it is shown, given to the
//! hooks, kept aside, recorded or sent; what read_file read is not altered, and the person is told once that it holds
//! one; and a change that would write one of our markers is refused before anyone is asked about it.

use ca_tools::{Context, Kind, Output, Tool, secrets};
use serde_json::Value;

use crate::turn::{Agent, Call, Events};

/// Why a call that changes something may not run: it holds a marker of ours where it would be written.
pub(crate) fn refused(tool: &dyn Tool, name: &str, args: &Value, ctx: &Context) -> Option<String> {
    match name {
        "edit_file" | "write_file" => secrets::edit_refused(name, args, ctx),
        // Any of its text may end in a file: a command's (a virtual machine's too), a program's, a server's that
        // changes something, a memory's or a skill's.
        "run_shell" | "vm_run" | "vm_test" | crate::code_mode::RUN_CODE => secrets::marker_in_arguments(args),
        _ if tool.kind() == Kind::Edit => secrets::marker_in_arguments(args),
        _ if tool.kind() != Kind::Read && tool.group() != crate::code_mode::OWN => secrets::marker_in_arguments(args),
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Own(&'static str, Kind);

    #[async_trait::async_trait]
    impl Tool for Own {
        fn def(&self) -> ca_llm::ToolDef {
            ca_llm::ToolDef { name: self.0.into(), description: "d".into(), parameters: json!({"type": "object"}) }
        }
        fn kind(&self) -> Kind {
            self.1
        }
        fn subject(&self, _args: &Value) -> String {
            String::new()
        }
        async fn run(&self, _args: Value, _ctx: &Context) -> Output {
            Output::ok("")
        }
    }

    #[test]
    fn a_marker_is_kept_out_of_a_skill_a_memory_and_a_virtual_machine_and_not_out_of_a_search_or_a_task() {
        let d = tempfile::tempdir().expect("temp");
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("workspace");
        let ctx = Context::new(std::sync::Arc::new(ws), None, std::time::Duration::from_secs(5));
        let args = json!({"text": "key=[secret hidden: API key]"});
        let why = |name, kind| refused(&Own(name, kind), name, &args, &ctx);
        for (name, kind) in [("skill_save", Kind::Edit), ("memory_edit", Kind::Edit), ("vm_run", Kind::Shell)] {
            assert!(why(name, kind).is_some_and(|w| w.contains("hid a secret")), "{name}");
        }
        assert_eq!(why("grep", Kind::Read), None);
        assert_eq!(why("task", Kind::Shell), None);
    }
}

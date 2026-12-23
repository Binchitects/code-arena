//! What each resident tool costs every request: its definition as sent (compact JSON), within a byte budget of its
//! own and a total. A tool's definition that grows past its budget fails here; raise the budget on purpose, or say
//! it in fewer words. The budgets are the sizes when they were set, plus 5%. read_file and grep were raised in 1.8
//! for big files (tail, around and outline; shapes and invert), in place of new tools.

use std::sync::Arc;

use ca_tools::Tool;

/// Each tool's budget in bytes, by name.
const BUDGETS: &[(&str, usize)] = &[
    ("read_file", 1002),
    ("write_file", 713),
    ("edit_file", 860),
    ("list_dir", 315),
    ("glob", 479),
    ("grep", 1031),
    ("run_shell", 987),
    ("command_output", 348),
    ("stop_command", 290),
    ("git", 431),
    ("plan", 1696),
    ("backlog", 963),
    ("code_search", 627),
    ("code_symbol", 482),
    ("code_outline", 454),
    ("vm_list", 330),
    ("vm_power", 658),
    ("vm_snapshot", 720),
    ("vm_screenshot", 539),
    ("vm_run", 937),
    ("vm_copy", 1003),
    ("vm_test", 1545),
];

/// All of them together (the VM tools are sent only where a hypervisor is installed).
const TOTAL: usize = 15_809;

/// Every tool of this crate's a session may send: the built-in ones as a session takes them, and the VM tools
/// whether or not a hypervisor is here. A tool added to them has no budget until it is given one, and fails here.
fn resident() -> Vec<Arc<dyn Tool>> {
    let mut all = ca_tools::builtin();
    for t in ca_tools::vm::all() {
        if !all.iter().any(|a| a.def().name == t.def().name) {
            all.push(t);
        }
    }
    all
}

/// What edit_file by line number (`tools.editFormat`) may cost over its text form, in bytes.
const LINES_OVER_TEXT: usize = 250;

#[test]
fn edit_file_by_line_stays_within_its_own_ceiling() {
    let size = |t: &dyn Tool| serde_json::to_vec(&t.def().to_wire()).expect("json").len();
    let (text, lines) = (size(&ca_tools::EditFile), size(&ca_tools::LineEdit));
    println!("edit_file: by text {text} B, by line {lines} B");
    assert!(lines <= text + LINES_OVER_TEXT, "{lines} B, over {text} + {LINES_OVER_TEXT}");
}

#[test]
fn each_resident_tool_stays_within_its_budget() {
    let sizes: Vec<(String, usize)> = resident()
        .iter()
        .map(|t| {
            let d = t.def();
            let bytes = serde_json::to_vec(&d.to_wire()).expect("json").len();
            (d.name, bytes)
        })
        .collect();
    println!("{}", sizes.iter().map(|(n, b)| format!("{n} {b}")).collect::<Vec<_>>().join("\n"));
    println!("total {}", sizes.iter().map(|(_, b)| b).sum::<usize>());
    let said = || sizes.iter().map(|(n, b)| format!("{n} {b}")).collect::<Vec<_>>().join(", ");
    let mut over = Vec::new();
    for (name, bytes) in &sizes {
        match BUDGETS.iter().find(|(n, _)| n == name) {
            Some((_, budget)) if bytes > budget => over.push(format!("{name}: {bytes} B, its budget {budget}")),
            Some(_) => {}
            None => over.push(format!("{name}: {bytes} B, and no budget: give it one")),
        }
    }
    assert!(over.is_empty(), "{}\n(all: {})", over.join("\n"), said());
    let total: usize = sizes.iter().map(|(_, b)| b).sum();
    assert!(total <= TOTAL, "together {total} B, the budget {TOTAL} (all: {})", said());
    assert_eq!(BUDGETS.len(), sizes.len(), "a budget for a tool that is no more: take it out");
}

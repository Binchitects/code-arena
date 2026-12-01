//! What each resident tool costs every request: its definition as sent (compact JSON), within a byte budget of its
//! own and a total. A tool's definition that grows past its budget fails here; raise the budget on purpose, or say
//! it in fewer words. The budgets are the sizes when they were set, plus 5%.

use std::sync::Arc;

use ca_tools::Tool;

/// Each tool's budget in bytes, by name.
const BUDGETS: &[(&str, usize)] = &[
    ("read_file", 637),
    ("write_file", 760),
    ("edit_file", 753),
    ("list_dir", 362),
    ("glob", 479),
    ("grep", 733),
    ("run_shell", 987),
    ("command_output", 348),
    ("stop_command", 290),
    ("git", 431),
    ("plan", 1696),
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
const TOTAL: usize = 14_763;

/// Every tool of this crate's a session may send, the VM tools whether or not a hypervisor is here.
fn resident() -> Vec<Arc<dyn Tool>> {
    use ca_tools::vm::{VmCopy, VmList, VmPower, VmRun, VmScreenshot, VmSnapshot, VmTest};
    vec![
        Arc::new(ca_tools::ReadFile),
        Arc::new(ca_tools::WriteFile),
        Arc::new(ca_tools::EditFile),
        Arc::new(ca_tools::ListDir),
        Arc::new(ca_tools::Glob),
        Arc::new(ca_tools::Grep),
        Arc::new(ca_tools::RunShell),
        Arc::new(ca_tools::CommandOutput),
        Arc::new(ca_tools::StopCommand),
        Arc::new(ca_tools::Git),
        Arc::new(ca_tools::plan::PlanTool),
        Arc::new(ca_tools::code_index::tools::CodeSearch),
        Arc::new(ca_tools::code_index::tools::CodeSymbol),
        Arc::new(ca_tools::code_index::tools::CodeOutline),
        Arc::new(VmList),
        Arc::new(VmPower),
        Arc::new(VmSnapshot),
        Arc::new(VmScreenshot),
        Arc::new(VmRun),
        Arc::new(VmCopy),
        Arc::new(VmTest),
    ]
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

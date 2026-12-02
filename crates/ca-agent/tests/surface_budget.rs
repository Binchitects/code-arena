//! What the agent's own resident tools cost every request: each definition as sent (compact JSON), within a byte
//! budget of its own and a total. The budgets are the sizes when they were set, plus 5%; raise one on purpose.
//! Not here: the memory tools (`ca-memory`), the session's own (`ca-cli`: session_search, read_result, checklists,
//! projects, automations), Arena's MCP tools and the note they join with; a budget over the whole set is to come.

use std::sync::{Arc, Mutex};

use ca_tools::Tool;

// run_code's grew with its safe mode (what a safe run may and may not do, its limits), on purpose.
const BUDGETS: &[(&str, usize)] =
    &[("skill", 412), ("task", 818), ("goal_check", 623), ("run_steps", 989), ("run_code", 2286)];

const TOTAL: usize = 5_127;

fn resident() -> Vec<Arc<dyn Tool>> {
    vec![
        ca_agent::library::skill_tool(vec![]),
        // With no sub-agents of the person's: the list of them adds its own words.
        Arc::new(ca_agent::task::TaskTool::new(Arc::new(Mutex::new(None)))),
        Arc::new(ca_agent::goal::GoalCheckTool { book: Arc::default() }),
        Arc::new(ca_agent::steps::RunSteps::new(Arc::new(Mutex::new(None)))),
        Arc::new(ca_agent::code_mode::RunCode::default()),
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

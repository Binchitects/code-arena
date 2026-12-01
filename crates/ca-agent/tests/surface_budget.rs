//! What the agent's own resident tools cost every request: each definition as sent (compact JSON), within a byte
//! budget of its own and a total. The budgets are the sizes when they were set, plus 5%; raise one on purpose.

use std::sync::{Arc, Mutex};

use ca_tools::Tool;

const BUDGETS: &[(&str, usize)] = &[("skill", 412), ("task", 818), ("goal_check", 623), ("run_code", 1566)];

const TOTAL: usize = 3_418;

fn resident() -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(ca_agent::library::SkillTool { sources: vec![] }),
        // With no sub-agents of the person's: the list of them adds its own words.
        Arc::new(ca_agent::task::TaskTool::new(Arc::new(Mutex::new(None)))),
        Arc::new(ca_agent::goal::GoalCheckTool { book: Arc::default() }),
        Arc::new(ca_agent::code_mode::RunCode),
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

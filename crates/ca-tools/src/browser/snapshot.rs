//! A page as its accessibility tree says it, a line a node, indented by depth: `uid=e3 button "Sign up"`, with
//! what else the node says (its value, focused, checked, disabled, expanded, its level). The uids name the nodes for
//! the tools that act (`browser_click`, `browser_fill`...) until the page goes to another document. Nodes the tree
//! ignores, and the generic containers that name nothing, are left out with their children taken up a level; a
//! text (or a line of it) that only says its parent's name again is left out too.

use std::collections::HashMap;

use serde_json::Value;

/// Roles that are only containers: shown only when they have a name.
const PLAIN: &[&str] = &["generic", "none", "presentation", "InlineTextBox", "LineBreak", "Section", "div"];

/// Properties said after a node, by their names in the tree.
const SAID: &[&str] =
    &["focused", "checked", "pressed", "selected", "expanded", "disabled", "required", "invalid", "level", "url"];

/// The text of a page's tree, and the uids it names (to the node ids of the page's document).
pub struct Snapshot {
    pub text: String,
    pub uids: HashMap<String, super::page::Uid>,
    pub lines: usize,
}

fn value_of(v: &Value) -> Option<String> {
    match &v["value"] {
        Value::String(s) => Some(s.clone()),
        Value::Null => None,
        other => Some(other.to_string()),
    }
}

/// The tree's nodes (as `Accessibility.getFullAXTree` gives them) made into the snapshot's text.
pub fn of(nodes: &[Value]) -> Snapshot {
    let by_id: HashMap<&str, &Value> = nodes.iter().filter_map(|n| Some((n["nodeId"].as_str()?, n))).collect();
    let root = nodes.iter().find(|n| n["parentId"].is_null()).or(nodes.first());
    let mut out = Snapshot { text: String::new(), uids: HashMap::new(), lines: 0 };
    if let Some(root) = root {
        walk(root, &by_id, 0, "", &mut out);
    }
    out
}

fn walk(node: &Value, by_id: &HashMap<&str, &Value>, depth: usize, parent_name: &str, out: &mut Snapshot) {
    let role = node["role"]["value"].as_str().unwrap_or("");
    let name = node["name"]["value"].as_str().unwrap_or("").trim().to_string();
    let ignored = node["ignored"].as_bool().unwrap_or(false);
    let plain = PLAIN.contains(&role) && name.is_empty();
    let echo = matches!(role, "StaticText" | "InlineTextBox") && (name.is_empty() || name == parent_name);
    let shown = !ignored && !plain && !echo;
    let mut next_depth = depth;
    let mut name_below = parent_name.to_string();
    if shown {
        let mut line = "  ".repeat(depth);
        if let Some(id) = node["backendDOMNodeId"].as_i64() {
            let uid = format!("e{}", out.uids.len() + 1);
            line.push_str(&format!("uid={uid} "));
            let label = if name.is_empty() { role.to_string() } else { format!("{role} {:?}", cut(&name, 60)) };
            out.uids.insert(uid, super::page::Uid { node: id, label });
        }
        line.push_str(if role.is_empty() { "node" } else { role });
        if !name.is_empty() {
            line.push_str(&format!(" {:?}", cut(&name, 200)));
        }
        if let Some(v) = value_of(&node["value"]).filter(|v| !v.is_empty() && *v != name) {
            line.push_str(&format!(" value={:?}", cut(&v, 200)));
        }
        for p in node["properties"].as_array().into_iter().flatten() {
            let pname = p["name"].as_str().unwrap_or("");
            if !SAID.contains(&pname) {
                continue;
            }
            match &p["value"]["value"] {
                Value::Bool(true) => line.push_str(&format!(" {pname}")),
                Value::Bool(false) | Value::Null => {}
                Value::String(s) if s == "false" => {}
                Value::String(s) if pname == "url" => line.push_str(&format!(" url={}", cut(s, 200))),
                v => line
                    .push_str(&format!(" {pname}={}", v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))),
            }
        }
        out.text.push_str(&line);
        out.text.push('\n');
        out.lines += 1;
        next_depth = depth + 1;
        name_below = name;
    }
    for c in node["childIds"].as_array().into_iter().flatten() {
        if let Some(child) = c.as_str().and_then(|id| by_id.get(id)) {
            walk(child, by_id, next_depth, &name_below, out);
        }
    }
}

fn cut(s: &str, most: usize) -> String {
    if s.chars().count() <= most {
        return s.to_string();
    }
    let mut c: String = s.chars().take(most).collect();
    c.push('…');
    c
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_tree_is_a_line_a_node_with_uids_and_the_plain_ones_left_out() {
        let nodes = json!([
            {"nodeId": "1", "role": {"value": "RootWebArea"}, "name": {"value": "Shop"}, "childIds": ["2"], "backendDOMNodeId": 1},
            {"nodeId": "2", "parentId": "1", "role": {"value": "generic"}, "childIds": ["3", "4", "5"], "backendDOMNodeId": 2},
            {"nodeId": "3", "parentId": "2", "role": {"value": "heading"}, "name": {"value": "Cart"},
             "properties": [{"name": "level", "value": {"type": "integer", "value": 2}}], "childIds": ["6"], "backendDOMNodeId": 3},
            {"nodeId": "6", "parentId": "3", "role": {"value": "StaticText"}, "name": {"value": "Cart"}, "childIds": ["8"], "backendDOMNodeId": 6},
            {"nodeId": "8", "parentId": "6", "role": {"value": "InlineTextBox"}, "name": {"value": "Cart"}},
            {"nodeId": "4", "parentId": "2", "role": {"value": "checkbox"}, "name": {"value": "Gift"},
             "properties": [{"name": "checked", "value": {"type": "tristate", "value": "true"}},
                            {"name": "disabled", "value": {"type": "boolean", "value": false}}], "backendDOMNodeId": 4},
            {"nodeId": "5", "parentId": "2", "ignored": true, "role": {"value": "none"}, "childIds": ["7"]},
            {"nodeId": "7", "parentId": "5", "role": {"value": "textbox"}, "name": {"value": "Note"}, "value": {"value": "hi"},
             "properties": [{"name": "focused", "value": {"value": true}}], "backendDOMNodeId": 7}
        ]);
        let s = of(nodes.as_array().expect("nodes"));
        assert_eq!(
            s.text,
            "uid=e1 RootWebArea \"Shop\"\n  uid=e2 heading \"Cart\" level=2\n  uid=e3 checkbox \"Gift\" checked=true\n  uid=e4 textbox \"Note\" value=\"hi\" focused\n"
        );
        assert_eq!(
            (s.uids["e2"].node, s.uids["e4"].node, s.uids["e4"].label.as_str(), s.lines),
            (3, 7, "textbox \"Note\"", 4)
        );
    }
}

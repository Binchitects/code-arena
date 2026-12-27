//! The tools the model has: a group turned on or off, each tool's own settings, the MCP servers and how the
//! model calls them.
//!
//! One of the IDE's areas: `ide_ext` says how an area joins the driver (its messages and their turn rules, its
//! fields in `state` and `tasks`, its part around a turn).
//!
//! - `tools{key?}` [T] → `tools{key, groups:[{id, title, description, on, locked, ask_first, functions, loaded}]}`:
//!   the session's tools by group, as `/tools` lists them: Code Arena's own (always on), the Arena project's, and
//!   each MCP server's. A server that connected since the last turn is listed with `loaded: false` (its tools
//!   join with the next message). Answered from what the session was when it last stood still.
//! - `tools_set{group, on, key?}` [Q] → `tools{key: group, group, ...}`, or `refused{of, key: group, reason}` for a
//!   group that is always on or not there. A group turned off stays off for the session, its tools that join later
//!   too, as `/tools off NAME` does.
//! - `servers{key?}` [T] → `servers{key, items:[{name, title, url, state, tools, error, next_try, protocol}]}`: each
//!   MCP server, `state` one of connecting, connected, unavailable, failed; `next_try` in ms since 1970 while it is
//!   tried again by itself; `protocol` the MCP revision agreed with a connected one (null: it did not say). Said
//!   again by itself whenever a server's state changes. A server that needs the person to sign in is `failed` with
//!   `needs_sign_in: true` besides (left out of every other), its `error` naming the command that signs in.
//! - `tool_progress{id, progress, total, message}`: an MCP server's progress report on the call `id` (ten a second
//!   at most).
//! - `servers_retry{name?}` [T] → `servers{...}`: tries one server again now (none: every one not connected).
//!   Answered at once, a turn running or not: it only wakes the server's connecting.
//! - `state.tool_mode{value, set, arena}`: how the model is given its tools now (`direct`, `code` or `both`),
//!   whether the person chose it (`tools.mode` in their settings), and Arena's word for the model (null: none).
//! - `tool_mode{value, key?}` [Q] → `tool_mode{key, value, set, arena}`: keeps the person's choice in their
//!   settings (`value` null forgets it, to follow Arena's word again), or `refused{of, key, reason}` for a word
//!   that is not a mode. The session's next request is made in the new mode.
//!
//! - `tool_settings`, `tool_settings_set`, `tool_enable`: Configure Tools, each tool's own settings ([`settings`]).
//!
//! A server's `url` is shown without its user, password and query, and a server run as a program shows its command
//! only: what may hold a secret is never said.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use ca_tools::Kind;
use serde_json::{Value, json};

use crate::ide_ext::{Area, Ctx, Rule, Shared, TurnEnd, kind, refuse, send};
use crate::servers::{Servers, State};
use crate::session::Prepared;

pub mod settings;

/// The group of Code Arena's own tools: always on.
const OWN: &str = "Code Arena's own";

/// This area in the driver.
pub struct Here;

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[
        ("tools", Rule::Turn),
        ("tools_set", Rule::Queue),
        ("servers", Rule::Turn),
        ("servers_retry", Rule::Turn),
        ("tool_mode", Rule::Queue),
        ("tool_settings", Rule::Turn),
        ("tool_settings_set", Rule::Queue),
        ("tool_enable", Rule::Queue),
    ];

    fn start(sh: &Shared) {
        watch(sh);
    }

    fn shared(sh: &Shared, m: &Value) -> bool {
        match kind(m) {
            "tools" => send(&sh.out, tools_message(sh, &m["key"])),
            "servers" => send(&sh.out, servers_message(&sh.servers, &m["key"])),
            "tool_settings" => send(&sh.out, settings::message(sh, &m["key"])),
            "servers_retry" => {
                let name = m["name"].as_str();
                for s in sh.servers.iter().filter(|s| name.is_none_or(|n| n == s.name)) {
                    s.retry();
                }
                let mut v = servers_message(&sh.servers, &m["key"]);
                if let Some(n) = name {
                    v["name"] = json!(n);
                }
                send(&sh.out, v);
            }
            _ => return false,
        }
        true
    }

    async fn idle(ctx: &mut Ctx<'_>, m: &Value) -> bool {
        match kind(m) {
            "tools_set" => {}
            "tool_mode" => {
                set_tool_mode(ctx, m);
                return true;
            }
            "tool_settings_set" => {
                joined(ctx);
                settings::set(ctx, m);
                return true;
            }
            "tool_enable" => {
                settings::enable(ctx, m);
                return true;
            }
            _ => return false,
        }
        let group = m["group"].as_str().unwrap_or("").to_string();
        let on = m["on"].as_bool().unwrap_or(true);
        let asked = json!({"type": "tools_set", "key": group});
        joined(ctx);
        let rows = rows_of(ctx.p);
        let had = rows.iter().any(|r| r.group == group) || ctx.sh.servers.iter().any(|s| s.name == group);
        if !had {
            refuse(&ctx.sh.out, &asked, &format!("No tool group {group}."));
            return true;
        }
        if group == OWN {
            refuse(&ctx.sh.out, &asked, &format!("{OWN} tools are always on."));
            return true;
        }
        let off = ctx.sh.kept.of::<Off>();
        off.set(&ctx.sh.session, &group, on);
        if on {
            // A tool turned off by its own settings stays off.
            let own_off = ctx.p.tools_off.clone();
            let (back, still): (Vec<_>, Vec<_>) =
                ctx.p.disabled.drain(..).partition(|t| t.group() == group && !own_off.contains(&t.def().name));
            ctx.p.disabled = still;
            ctx.p.agent.tools.extend(back);
        } else {
            apply_off(ctx.p, &off.of(&ctx.sh.session));
        }
        settings::apply(ctx.sh, ctx.p);
        keep(ctx.sh, ctx.p);
        let mut v = tools_message(ctx.sh, &json!(group));
        v["group"] = json!(group);
        send(&ctx.sh.out, v);
        true
    }

    async fn before_turn(ctx: &mut Ctx<'_>, _message: &str) {
        // An MCP server's progress reports are shown on the call they are of.
        let out = ctx.sh.out.clone();
        ctx.p.agent.ctx.progress = Some(ca_tools::Reporter(std::sync::Arc::new(
            move |id, progress, total, message| {
                send(
                    &out,
                    json!({"type": "tool_progress", "id": id, "progress": progress, "total": total, "message": message}),
                );
            },
        )));
        // The settings as they are now: a mode written in the file by hand counts too.
        ctx.p.agent.tool_mode = crate::session::tool_mode(&ctx.app.settings);
        // What joined since is taken in first, so that a group turned off keeps its late tools off too.
        joined(ctx);
        apply_off(ctx.p, &ctx.sh.kept.of::<Off>().of(&ctx.sh.session));
        settings::apply(ctx.sh, ctx.p);
        keep(ctx.sh, ctx.p);
    }

    async fn after_turn(ctx: &mut Ctx<'_>, _end: &TurnEnd) {
        // A server that joined during the turn brought its tools back even when its group was turned off.
        apply_off(ctx.p, &ctx.sh.kept.of::<Off>().of(&ctx.sh.session));
        settings::apply(ctx.sh, ctx.p);
        keep(ctx.sh, ctx.p);
    }

    fn state(sh: &Shared, p: Option<&Prepared>, v: &mut Value) {
        if let Some(p) = p {
            keep(sh, p);
        }
        v["tool_mode"] = tool_mode_of(&sh.settings);
    }

    fn status(sh: &Shared, p: Option<&Prepared>, _v: &mut Value) {
        if let Some(p) = p {
            keep(sh, p);
        }
    }
}

/// How the model is given its tools, as `state.tool_mode` and the `tool_mode` reply say it.
fn tool_mode_of(settings: &ca_settings::Settings) -> Value {
    json!({
        "value": crate::session::tool_mode(settings).name(),
        "set": settings.given(&ca_settings::schema::TOOL_MODE),
        "arena": Value::Null,
    })
}

/// The person chose how the model is given its tools (null: as Arena says): kept in their settings, and the
/// session's next request made so.
fn set_tool_mode(ctx: &mut Ctx<'_>, m: &Value) {
    let asked = json!({"type": "tool_mode", "key": m["key"]});
    let value = &m["value"];
    if !value.is_null() && value.as_str().and_then(ca_agent::code_mode::ToolMode::parse).is_none() {
        refuse(
            &ctx.sh.out,
            &asked,
            &format!("Tools are direct, code or both (or null, to follow Arena's word), not {value}."),
        );
        return;
    }
    let key = ca_settings::schema::TOOL_MODE.key;
    match crate::ide::keep_setting(ctx.app, ctx.p, key, value, ca_settings::Layer::User, None) {
        Ok((_, said)) => crate::ide_settings::tell(ctx.sh, ctx.p, said),
        Err(e) => {
            refuse(&ctx.sh.out, &asked, &format!("The tools' mode was not kept: {e}"));
            return;
        }
    }
    ctx.p.agent.tool_mode = crate::session::tool_mode(&ctx.app.settings);
    crate::ide_settings::kept(ctx.sh, &ctx.app.settings);
    let mut v = tool_mode_of(&ctx.app.settings);
    v["type"] = json!("tool_mode");
    v["key"] = m["key"].clone();
    send(&ctx.sh.out, v);
}

/// Takes in the tools of servers that connected since, and says so in the thread as a turn's step does.
fn joined(ctx: &mut Ctx<'_>) {
    for n in ctx.p.agent.take_joined() {
        if n > 0 {
            crate::ide_ext::say(&ctx.sh.out, &format!("{n} tools joined."));
        }
    }
}

/// Where one tool is: sent whole, listed and loaded when needed, or turned off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Where {
    On,
    Listed,
    Off,
}

/// One tool as the groups are made of it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    group: String,
    name: String,
    at: Where,
    /// It reads only (it never asks).
    reads: bool,
    kind: Kind,
    /// What its own definition tells the model of it.
    about: String,
    /// Its arguments as defined: (name, type, description).
    args: Vec<(String, Option<String>, Option<String>)>,
}

/// The session's tools, each with its group.
fn rows_of(p: &Prepared) -> Vec<Row> {
    let row = |t: &std::sync::Arc<dyn ca_tools::Tool>, at| {
        let def = ca_agent::tool_settings::base(t).def();
        let props = def.parameters.get("properties").and_then(Value::as_object);
        let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(String::from);
        Row {
            group: t.group(),
            name: def.name.clone(),
            at,
            reads: t.kind() == Kind::Read,
            kind: t.kind(),
            about: def.description.clone(),
            args: props
                .into_iter()
                .flatten()
                .map(|(k, v)| (k.clone(), text(v, "type"), text(v, "description")))
                .collect(),
        }
    };
    let mut rows: Vec<Row> = p.agent.tools.iter().map(|t| row(t, Where::On)).collect();
    rows.extend(p.agent.deferred.iter().map(|t| row(t, Where::Listed)));
    rows.extend(p.disabled.iter().map(|t| row(t, Where::Off)));
    rows
}

/// The rows as the session last stood still, kept for `tools` while a turn holds it.
#[derive(Default)]
struct Kept(Mutex<(String, Vec<Row>)>);

fn keep(sh: &Shared, p: &Prepared) {
    let rows = rows_of(p);
    if let Ok(mut g) = sh.kept.of::<Kept>().0.lock() {
        *g = (sh.session.clone(), rows);
    }
}

/// The groups the person turned off, for the session they were turned off in.
#[derive(Default)]
struct Off(Mutex<(String, BTreeSet<String>)>);

impl Off {
    fn set(&self, session: &str, group: &str, on: bool) {
        if let Ok(mut g) = self.0.lock() {
            if g.0 != session {
                *g = (session.to_string(), BTreeSet::new());
            }
            if on {
                g.1.remove(group);
            } else {
                g.1.insert(group.to_string());
            }
        }
    }

    fn of(&self, session: &str) -> BTreeSet<String> {
        self.0.lock().ok().filter(|g| g.0 == session).map(|g| g.1.clone()).unwrap_or_default()
    }
}

/// Moves the tools of the groups turned off out of what the model is sent.
fn apply_off(p: &mut Prepared, off: &BTreeSet<String>) {
    if off.is_empty() {
        return;
    }
    let (gone, kept): (Vec<_>, Vec<_>) = p.agent.tools.drain(..).partition(|t| off.contains(&t.group()));
    p.agent.tools = kept;
    let (gone2, kept2): (Vec<_>, Vec<_>) = p.agent.deferred.drain(..).partition(|t| off.contains(&t.group()));
    p.agent.deferred = kept2;
    p.disabled.extend(gone.into_iter().chain(gone2));
}

/// A server as the groups need it: its name, title, whether it is trusted, and its tools if connected.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ServerRow {
    name: String,
    title: String,
    trusted: bool,
    connected: Option<usize>,
}

/// What a group is for, in a line.
fn about(group: &str, server: Option<&ServerRow>) -> String {
    match (group, server) {
        (OWN, _) => "Reads, searches and edits the folder's files, runs commands, git and the plan.".into(),
        ("Arena's project", _) => "Reads and writes the files of the Arena project this session is in.".into(),
        ("arena", _) => "Arena's own tools, served to Code Arena: what Arena's chat can call.".into(),
        ("core-intel", _) => "Core Intel's code tools: what calls what, and where a name is used.".into(),
        (g, _) => format!("The tools of the MCP server {g}."),
    }
}

/// The groups, made of the tools and the servers: Code Arena's own first, then by name; a connected server whose
/// tools have not joined yet is a group not loaded.
fn groups(rows: &[Row], servers: &[ServerRow], off: &BTreeSet<String>) -> Vec<Value> {
    let mut by: BTreeMap<String, Vec<&Row>> = BTreeMap::new();
    for r in rows {
        by.entry(r.group.clone()).or_default().push(r);
    }
    let mut out = Vec::new();
    let mut order: Vec<&String> = by.keys().collect();
    order.sort_by_key(|g| (g.as_str() != OWN, g.to_lowercase()));
    for g in order {
        let tools = &by[g];
        let server = servers.iter().find(|s| &s.name == g);
        let locked = g == OWN;
        let asks = !locked && !server.is_some_and(|s| s.trusted) && tools.iter().any(|r| !r.reads);
        let on = locked || tools.iter().any(|r| r.at != Where::Off);
        out.push(json!({
            "id": g,
            "title": server.map(|s| s.title.clone()).unwrap_or_else(|| g.clone()),
            "description": about(g, server),
            "on": on,
            "locked": locked,
            "ask_first": asks,
            "functions": tools.iter().map(|r| r.name.clone()).collect::<Vec<_>>(),
            // How many of them the model has by name only, and asks for (a small window, or a server with many).
            "listed": tools.iter().filter(|r| r.at == Where::Listed).count(),
            "loaded": true,
        }));
    }
    for s in servers.iter().filter(|s| s.connected.is_some() && !by.contains_key(&s.name)) {
        out.push(json!({
            "id": s.name,
            "title": s.title,
            "description": about(&s.name, Some(s)),
            "on": !off.contains(&s.name),
            "locked": false,
            "ask_first": !s.trusted,
            "functions": [],
            "loaded": false,
        }));
    }
    out
}

fn server_rows(servers: &Servers) -> Vec<ServerRow> {
    servers
        .iter()
        .map(|s| ServerRow {
            name: s.name.clone(),
            title: s.title.clone(),
            trusted: s.trusted,
            connected: match s.state() {
                State::Connected { tools, .. } => Some(tools),
                _ => None,
            },
        })
        .collect()
}

/// `tools`: the groups as the session last stood still.
fn tools_message(sh: &Shared, key: &Value) -> Value {
    let rows = sh.kept.of::<Kept>().0.lock().ok().filter(|g| g.0 == sh.session).map(|g| g.1.clone());
    let off = sh.kept.of::<Off>().of(&sh.session);
    let groups = groups(&rows.unwrap_or_default(), &server_rows(&sh.servers), &off);
    json!({"type": "tools", "key": key, "groups": groups})
}

/// One server's row of `servers`.
fn server_item(name: &str, title: &str, url: &str, state: &State, next_try: Option<u64>) -> Value {
    let needs_sign_in = matches!(state, State::NeedsSignIn(_));
    let (state, tools, error, protocol) = match state {
        State::Connecting => ("connecting", 0, None, None),
        State::Connected { tools, protocol } => ("connected", *tools, None, protocol.clone()),
        State::Unavailable(e) => ("unavailable", 0, Some(e.clone()), None),
        // `failed` to every face, the error saying what to run; one that knows `needs_sign_in` may show it as its own.
        State::NeedsSignIn(e) | State::Failed(e) => ("failed", 0, Some(e.clone()), None),
    };
    let mut item = json!({
        "name": name, "title": title, "url": url, "state": state, "tools": tools, "error": error, "next_try": next_try,
        "protocol": protocol,
    });
    if needs_sign_in {
        item["needs_sign_in"] = json!(true);
    }
    item
}

fn servers_items(servers: &Servers) -> Vec<Value> {
    servers
        .iter()
        .map(|s| {
            let next = s.next_try().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64);
            let state = match s.state() {
                State::Unavailable(e) => State::Unavailable(s.shown_error(&e)),
                State::Failed(e) => State::Failed(s.shown_error(&e)),
                other => other,
            };
            server_item(&s.name, &s.title, &s.shown_url(), &state, next)
        })
        .collect()
}

/// `servers`: each server and where it stands.
fn servers_message(servers: &Servers, key: &Value) -> Value {
    json!({"type": "servers", "key": key, "items": servers_items(servers)})
}

/// Which watching is the current one: a newer start ends the one before.
#[derive(Default)]
struct Watching(AtomicU64);

/// Says `servers` again whenever a server's state changes, until the session is another.
fn watch(sh: &Shared) {
    let me = sh.kept.of::<Watching>().0.fetch_add(1, Ordering::SeqCst) + 1;
    let (kept, servers, out) = (sh.kept.of::<Watching>(), sh.servers.clone(), sh.out.clone());
    if servers.is_empty() {
        return;
    }
    tokio::spawn(async move {
        let mut was = servers_items(&servers);
        while kept.0.load(Ordering::SeqCst) == me {
            tokio::time::sleep(Duration::from_millis(500)).await;
            let now = servers_items(&servers);
            if now != was {
                send(&out, json!({"type": "servers", "key": null, "items": now}));
                was = now;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(group: &str, name: &str, at: Where, reads: bool) -> Row {
        let kind = if reads { Kind::Read } else { Kind::Edit };
        Row { group: group.into(), name: name.into(), at, reads, kind, about: String::new(), args: vec![] }
    }

    fn server(name: &str, trusted: bool, connected: Option<usize>) -> ServerRow {
        ServerRow { name: name.into(), title: format!("{name} title"), trusted, connected }
    }

    #[test]
    fn own_tools_come_first_always_on_and_servers_by_name() {
        let rows = vec![
            row("zeta", "z1", Where::On, true),
            row(OWN, "read_file", Where::On, true),
            row(OWN, "run_shell", Where::On, false),
            row("alpha", "a1", Where::Off, false),
        ];
        let servers = vec![server("zeta", false, Some(1)), server("alpha", true, Some(1))];
        let g = groups(&rows, &servers, &BTreeSet::new());
        let ids: Vec<_> = g.iter().map(|g| g["id"].as_str().unwrap_or("")).collect();
        assert_eq!(ids, [OWN, "alpha", "zeta"]);
        assert_eq!(g[0]["locked"], true);
        assert_eq!(g[0]["on"], true);
        assert_eq!(g[0]["ask_first"], false);
        assert_eq!(g[0]["functions"], json!(["read_file", "run_shell"]));
        // A trusted server never asks; its tools are all off, so it is off.
        assert_eq!(g[1]["title"], "alpha title");
        assert_eq!(g[1]["on"], false);
        assert_eq!(g[1]["ask_first"], false);
        // An untrusted server that only reads does not ask either.
        assert_eq!(g[2]["ask_first"], false);
    }

    #[test]
    fn an_untrusted_server_that_changes_things_asks_first() {
        let rows = vec![row("own", "w", Where::Listed, false)];
        let g = groups(&rows, &[server("own", false, Some(1))], &BTreeSet::new());
        assert_eq!(g[0]["ask_first"], true);
        assert_eq!(g[0]["on"], true);
        assert_eq!(g[0]["loaded"], true);
    }

    #[test]
    fn a_server_connected_since_the_last_turn_is_listed_not_loaded() {
        let servers = vec![server("late", false, Some(3)), server("down", false, None)];
        let off: BTreeSet<String> = ["late".to_string()].into();
        let g = groups(&[], &servers, &off);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0]["id"], "late");
        assert_eq!(g[0]["loaded"], false);
        assert_eq!(g[0]["on"], false);
    }

    #[test]
    fn a_server_row_says_its_state_and_why_not() {
        let v = server_item("x", "X", "https://h.test/mcp", &State::Failed("refused".into()), Some(5));
        assert_eq!(v["state"], "failed");
        assert_eq!(v["error"], "refused");
        assert_eq!(v["next_try"], 5);
        assert!(v.get("needs_sign_in").is_none());
        let v = server_item("x", "X", "", &State::NeedsSignIn("needs sign-in: run it".into()), None);
        assert_eq!((v["state"].as_str(), v["error"].as_str()), (Some("failed"), Some("needs sign-in: run it")));
        assert_eq!(v["needs_sign_in"], true);
        let v = server_item("x", "X", "", &State::Connected { tools: 4, protocol: Some("2025-11-25".into()) }, None);
        assert_eq!(v["state"], "connected");
        assert_eq!(v["tools"], 4);
        assert_eq!(v["protocol"], "2025-11-25");
        assert!(v["error"].is_null() && v["next_try"].is_null());
    }

    #[test]
    fn groups_turned_off_are_kept_for_their_session_only() {
        let off = Off::default();
        off.set("s1", "a", false);
        off.set("s1", "b", false);
        off.set("s1", "a", true);
        assert_eq!(off.of("s1"), ["b".to_string()].into());
        assert!(off.of("s2").is_empty());
        off.set("s2", "c", false);
        assert!(off.of("s1").is_empty());
    }
}

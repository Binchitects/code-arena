//! The Run and Debug view's sections as data: Variables, Watch, Call Stack and Breakpoints, each a header row of one
//! tree with its rows under it, as VS Code lists them. The adapter's answers are kept in a [`Model`] (the Run and
//! Debug view asks for them, `run_debug`), and [`listing`] turns it into the tree's rows and what each one shows.
//!
//! A row's id says where it is, not the adapter's numbers, so what was unfolded stays unfolded after a step: a
//! variable's id is its scope's and its parents' names (`v␟Locals␟point␟x`), a watch's its place (`w:0`), a thread's
//! and a frame's their adapter ids (`t:1`, `f:1000`), an exception filter's its filter (`x:uncaught`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{Hash, Hasher};

use serde_json::Value;

use crate::widgets::tree::{Node, folder, leaf};

/// The sections, by id and title, in VS Code's order.
pub const SECTIONS: [(&str, &str); 4] =
    [("variables", "Variables"), ("watch", "Watch"), ("stack", "Call Stack"), ("breakpoints", "Breakpoints")];
/// The frames asked for at a time (VS Code's 20).
pub const PAGE: usize = 20;
/// What a variable's id joins its parents' names with.
pub const SEP: char = '\u{1f}';

/// A variable, a scope or a watch's value, as the adapter says it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Var {
    pub name: String,
    pub value: String,
    pub kind: String,
    /// The reference its children are asked with: 0 when it has none.
    pub reference: i64,
    pub evaluate: Option<String>,
    /// A scope the adapter says is costly to read: left folded.
    pub expensive: bool,
    /// A watch the adapter could not evaluate: its value is the error.
    pub error: bool,
}

impl Var {
    /// A DAP `Variable`.
    pub fn of(v: &Value) -> Var {
        Var {
            name: v["name"].as_str().unwrap_or("").into(),
            value: v["value"].as_str().unwrap_or("").into(),
            kind: v["type"].as_str().unwrap_or("").into(),
            reference: v["variablesReference"].as_i64().unwrap_or(0),
            evaluate: v["evaluateName"].as_str().map(String::from),
            expensive: false,
            error: false,
        }
    }

    /// A DAP `Scope`.
    pub fn of_scope(v: &Value) -> Var {
        Var { expensive: v["expensive"] == true, ..Var::of(v) }
    }

    /// An `evaluate` response, for the watch `expression`.
    pub fn of_eval(expression: &str, r: &Value) -> Var {
        if r["success"] != true {
            let why = r["body"]["error"]["format"].as_str().or(r["message"].as_str()).unwrap_or("not available");
            return Var { name: expression.into(), value: why.into(), error: true, ..Var::default() };
        }
        let b = &r["body"];
        Var {
            name: expression.into(),
            value: b["result"].as_str().unwrap_or("").into(),
            kind: b["type"].as_str().unwrap_or("").into(),
            reference: b["variablesReference"].as_i64().unwrap_or(0),
            evaluate: Some(expression.into()),
            expensive: false,
            error: false,
        }
    }
}

/// A frame of a thread's stack.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Frame {
    pub id: i64,
    pub name: String,
    pub path: Option<String>,
    /// The source's name as shown (its file's name).
    pub source: String,
    pub line: u64,
    pub column: u64,
    /// One the adapter says to draw dimmed (a library's, a frame it has no source for).
    pub subtle: bool,
    /// One that is a label between frames, not a frame.
    pub label: bool,
}

impl Frame {
    pub fn of(f: &Value) -> Frame {
        let path = f["source"]["path"].as_str().map(String::from);
        let source = f["source"]["name"]
            .as_str()
            .map(String::from)
            .or_else(|| path.as_deref().map(|p| p.rsplit(['/', '\\']).next().unwrap_or(p).to_string()))
            .unwrap_or_default();
        let hint = f["presentationHint"].as_str().unwrap_or("");
        Frame {
            id: f["id"].as_i64().unwrap_or(0),
            name: f["name"].as_str().unwrap_or("").into(),
            path,
            source,
            line: f["line"].as_u64().unwrap_or(0),
            column: f["column"].as_u64().unwrap_or(0),
            subtle: hint == "subtle" || f["source"]["presentationHint"] == "deemphasize",
            label: hint == "label",
        }
    }
}

/// A thread's frames read so far, and whether there are more.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Frames {
    pub list: Vec<Frame>,
    pub more: bool,
}

impl Frames {
    /// A page of frames added (`stackTrace`'s body): there are more while the adapter says a larger total, or,
    /// saying none, while it gave a whole page.
    pub fn add(&mut self, body: &Value) {
        let got: Vec<Frame> = body["stackFrames"].as_array().into_iter().flatten().map(Frame::of).collect();
        let full = got.len() >= PAGE;
        self.list.extend(got);
        self.more = match body["totalFrames"].as_u64() {
            Some(total) if total > 0 => (self.list.len() as u64) < total && full,
            _ => full,
        };
    }

    /// The frame shown first: the top one with a source not dimmed, else the top one.
    pub fn first(&self) -> Option<&Frame> {
        let real = || self.list.iter().filter(|f| !f.label);
        real().find(|f| f.path.is_some() && !f.subtle).or_else(|| real().next())
    }
}

/// A thread.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Thread {
    pub id: i64,
    pub name: String,
}

/// An exception filter of the adapter's, and whether it is on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Filter {
    pub id: String,
    pub label: String,
    pub description: String,
    pub on: bool,
}

/// The adapter's exception filters, each on as the person chose, else as the adapter's default.
pub fn filters_of(caps: &Value, chosen: &BTreeMap<String, bool>) -> Vec<Filter> {
    caps["exceptionBreakpointFilters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let id = f["filter"].as_str()?.to_string();
            Some(Filter {
                on: chosen.get(&id).copied().unwrap_or(f["default"] == true),
                label: f["label"].as_str().unwrap_or(&id).into(),
                description: f["description"].as_str().unwrap_or("").into(),
                id,
            })
        })
        .collect()
}

/// The exception the program stopped on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Exception {
    pub id: String,
    pub description: String,
}

/// What the sections show, as the adapter last said it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Model {
    /// The session the sections are of, and the others running (shown in the Call Stack when there are several):
    /// each one's id, name and state.
    pub session: Option<String>,
    pub sessions: Vec<(String, String, String)>,
    pub threads: Vec<Thread>,
    pub frames: BTreeMap<i64, Frames>,
    /// The thread that stopped and why (VS Code's "Paused on breakpoint").
    pub stopped: Option<(i64, String)>,
    pub all_stopped: bool,
    /// The thread and frame chosen: the variables and the watches are of the frame.
    pub thread: Option<i64>,
    pub frame: Option<i64>,
    pub scopes: Vec<Var>,
    /// The children read of each row unfolded, by the row's id.
    pub kids: BTreeMap<String, Vec<Var>>,
    /// The rows unfolded (variables, watches, threads), and the ones folded that are open at first (the sections,
    /// the first scope, the thread that stopped).
    pub open: BTreeSet<String>,
    pub folded: BTreeSet<String>,
    pub watch: Vec<String>,
    pub watched: BTreeMap<usize, Var>,
    pub filters: Vec<Filter>,
    pub exception: Option<Exception>,
    /// Counts each stop and each run: an answer to an ask of before is dropped.
    pub generation: u64,
}

/// What a row shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Row {
    Section { id: &'static str, title: &'static str },
    Var(Var),
    Watch { index: usize, expression: String, value: Option<Var> },
    Session { id: String, name: String, state: String, focused: bool },
    Thread { id: i64, name: String, state: String },
    Frame { frame: Frame, chosen: bool },
    More { thread: i64 },
    Filter(Filter),
}

/// The tree's rows and what each one shows, by its id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    pub nodes: im::Vector<Node>,
    pub rows: HashMap<String, Row>,
}

impl Listing {
    fn push(&mut self, mut node: Node, row: Row) {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        row.hash(&mut h);
        node.stamp = h.finish();
        self.rows.insert(node.id.clone(), row);
        self.nodes.push_back(node);
    }
}

impl Model {
    /// Whether a row that folds is open: one open at first unless folded, another once unfolded.
    pub fn is_open(&self, id: &str, at_first: bool) -> bool {
        if at_first { !self.folded.contains(id) } else { self.open.contains(id) }
    }

    /// A row folded or unfolded.
    pub fn toggle(&mut self, id: &str, at_first: bool) {
        let set = if at_first { &mut self.folded } else { &mut self.open };
        if !set.remove(id) {
            set.insert(id.to_string());
        }
    }

    /// The scope open at first: the first one not costly to read.
    pub fn first_scope(&self) -> Option<String> {
        self.scopes.iter().find(|s| !s.expensive).map(|s| format!("v{SEP}{}", s.name))
    }

    /// Whether a variable's row (or a watch's) is open.
    pub fn var_open(&self, id: &str) -> bool {
        let first = self.first_scope().as_deref() == Some(id);
        self.is_open(id, first)
    }

    /// The variable a row shows, by its id.
    pub fn var(&self, id: &str) -> Option<Var> {
        if let Some(i) = id.strip_prefix("w:").filter(|i| !i.contains(SEP)) {
            return self.watched.get(&i.parse().ok()?).cloned();
        }
        let (parent, _) = id.rsplit_once(SEP)?;
        let list = if parent == "v" { &self.scopes } else { self.kids.get(parent)? };
        let names = ids_of(parent, list);
        list.iter().zip(names).find(|(_, n)| n == id).map(|(v, _)| v.clone())
    }

    /// The run went on: what was read of the stop let go, the threads kept.
    pub fn resumed(&mut self) {
        self.generation += 1;
        self.frames.clear();
        self.stopped = None;
        self.all_stopped = false;
        self.frame = None;
        self.scopes.clear();
        self.kids.clear();
        self.watched.clear();
        self.exception = None;
    }

    /// No session left: all of it let go but the watches, the filters chosen and what is folded.
    pub fn ended(&mut self) {
        self.resumed();
        self.session = None;
        self.sessions.clear();
        self.threads.clear();
        self.thread = None;
        self.filters.clear();
    }
}

/// The ids of a list's variables under `parent`: a name that comes again (a variable shadowed) gets its count.
pub fn ids_of(parent: &str, list: &[Var]) -> Vec<String> {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    list.iter()
        .map(|v| {
            let n = seen.entry(v.name.as_str()).or_insert(0);
            *n += 1;
            if *n == 1 { format!("{parent}{SEP}{}", v.name) } else { format!("{parent}{SEP}{}#{n}", v.name) }
        })
        .collect()
}

/// The rows of a variable and, while it is open, of its children read so far.
fn var_rows(m: &Model, out: &mut Listing, id: String, var: &Var, depth: usize) {
    if var.reference > 0 {
        let open = m.var_open(&id);
        out.push(folder(&id, depth, open), Row::Var(var.clone()));
        if open {
            kid_rows(m, out, &id, depth + 1);
        }
    } else {
        out.push(leaf(&id, depth), Row::Var(var.clone()));
    }
}

fn kid_rows(m: &Model, out: &mut Listing, parent: &str, depth: usize) {
    let Some(kids) = m.kids.get(parent) else { return };
    for (id, v) in ids_of(parent, kids).into_iter().zip(kids) {
        var_rows(m, out, id, v, depth);
    }
}

/// The words for why a thread stopped, as VS Code says them ("Paused on breakpoint").
pub fn paused_on(body: &Value) -> String {
    if let Some(d) = body["description"].as_str().filter(|d| !d.is_empty()) {
        return d.to_string();
    }
    match body["reason"].as_str().unwrap_or("") {
        "" => "Paused".into(),
        "function breakpoint" => "Paused on function breakpoint".into(),
        "data breakpoint" => "Paused on data breakpoint".into(),
        "instruction breakpoint" => "Paused on instruction breakpoint".into(),
        r => format!("Paused on {r}"),
    }
}

/// The tree's rows now.
pub fn listing(m: &Model) -> Listing {
    let mut out = Listing::default();
    for (id, title) in SECTIONS {
        let sid = format!("s:{id}");
        let open = m.is_open(&sid, true);
        out.push(folder(&sid, 0, open), Row::Section { id, title });
        if !open {
            continue;
        }
        match id {
            "variables" => {
                for (vid, scope) in ids_of("v", &m.scopes).into_iter().zip(&m.scopes) {
                    var_rows(m, &mut out, vid, scope, 1);
                }
            }
            "watch" => {
                for (index, expression) in m.watch.iter().enumerate() {
                    let wid = format!("w:{index}");
                    let value = m.watched.get(&index).cloned();
                    let row = Row::Watch { index, expression: expression.clone(), value: value.clone() };
                    match value.filter(|v| v.reference > 0) {
                        Some(_) => {
                            let open = m.is_open(&wid, false);
                            out.push(folder(&wid, 1, open), row);
                            if open {
                                kid_rows(m, &mut out, &wid, 2);
                            }
                        }
                        None => out.push(leaf(&wid, 1), row),
                    }
                }
            }
            "stack" => stack_rows(m, &mut out),
            _ => {
                for f in &m.filters {
                    out.push(leaf(&format!("x:{}", f.id), 1), Row::Filter(f.clone()));
                }
            }
        }
    }
    out
}

/// The Call Stack: the sessions when there are several, the threads when there are several, each one's frames.
fn stack_rows(m: &Model, out: &mut Listing) {
    let many = m.sessions.len() > 1;
    let mut depth = 1;
    for (id, name, state) in &m.sessions {
        let focused = m.session.as_deref() == Some(id.as_str());
        if !many {
            break;
        }
        let row = Row::Session { id: id.clone(), name: name.clone(), state: state.clone(), focused };
        if focused {
            out.push(folder(&format!("p:{id}"), 1, true), row);
            depth = 2;
            thread_rows(m, out, depth);
        } else {
            out.push(leaf(&format!("p:{id}"), 1), row);
        }
    }
    if !many && m.session.is_some() {
        thread_rows(m, out, depth);
    }
}

fn thread_rows(m: &Model, out: &mut Listing, depth: usize) {
    let one = m.threads.len() == 1;
    for t in &m.threads {
        let tid = format!("t:{}", t.id);
        let stopped = m.stopped.as_ref().filter(|(s, _)| *s == t.id || m.all_stopped);
        let state = match stopped {
            Some((_, why)) => why.clone(),
            None if m.frames.contains_key(&t.id) => "Paused".into(),
            None => "Running".into(),
        };
        let at = if one {
            depth
        } else {
            let open = m.is_open(&tid, stopped.is_some_and(|(s, _)| *s == t.id));
            out.push(
                folder(&tid, depth, open),
                Row::Thread { id: t.id, name: t.name.clone(), state: state.clone() },
            );
            if !open {
                continue;
            }
            depth + 1
        };
        let Some(frames) = m.frames.get(&t.id) else {
            if one && state == "Running" {
                out.push(leaf(&tid, depth), Row::Thread { id: t.id, name: t.name.clone(), state });
            }
            continue;
        };
        for f in &frames.list {
            out.push(leaf(&format!("f:{}", f.id), at), Row::Frame { frame: f.clone(), chosen: m.frame == Some(f.id) });
        }
        if frames.more {
            out.push(leaf(&format!("more:{}", t.id), at), Row::More { thread: t.id });
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn ids(l: &Listing) -> Vec<(String, usize)> {
        l.nodes.iter().map(|n| (n.id.replace(SEP, "/"), n.depth)).collect()
    }

    #[test]
    fn variables_unfold_by_their_names_and_the_first_scope_is_open() {
        let mut m = Model { session: Some("1".into()), ..Model::default() };
        m.scopes = vec![
            Var::of_scope(&json!({"name": "Locals", "variablesReference": 5})),
            Var::of_scope(&json!({"name": "Globals", "variablesReference": 6, "expensive": true})),
        ];
        let locals = format!("v{SEP}Locals");
        m.kids.insert(
            locals.clone(),
            vec![
                Var::of(&json!({"name": "p", "value": "{x, y}", "variablesReference": 9})),
                Var::of(&json!({"name": "n", "value": "1"})),
                Var::of(&json!({"name": "n", "value": "2"})),
            ],
        );
        let l = listing(&m);
        let got = ids(&l);
        assert_eq!(got[0], ("s:variables".into(), 0));
        assert_eq!(got[1], ("v/Locals".into(), 1));
        assert_eq!(got[2], ("v/Locals/p".into(), 2));
        assert_eq!(got[3], ("v/Locals/n".into(), 2));
        assert_eq!(got[4], ("v/Locals/n#2".into(), 2));
        assert_eq!(got[5], ("v/Globals".into(), 1));
        assert_eq!(l.nodes[2].fold, Some(false));
        // Unfolded by its name: it stays so when the numbers change after a step.
        let p = format!("{locals}{SEP}p");
        m.toggle(&p, false);
        m.kids.insert(p.clone(), vec![Var::of(&json!({"name": "x", "value": "3"}))]);
        assert!(ids(&listing(&m)).contains(&("v/Locals/p/x".into(), 3)));
        assert_eq!(m.var(&format!("{locals}{SEP}n#2")).unwrap().value, "2");
        assert_eq!(m.var(&p).unwrap().reference, 9);
        // The first scope folded by the person stays folded.
        m.toggle(&locals, true);
        assert!(!ids(&listing(&m)).iter().any(|(id, _)| id.starts_with("v/Locals/")));
    }

    #[test]
    fn frames_come_a_page_at_a_time() {
        let page = |from: i64, n: i64| {
            json!({"stackFrames": (from..from + n).map(|i| json!({"id": i, "name": format!("f{i}"), "line": 1})).collect::<Vec<_>>()})
        };
        let mut f = Frames::default();
        f.add(&page(0, 20));
        assert!(f.more);
        f.add(&page(20, 5));
        assert!(!f.more);
        assert_eq!(f.list.len(), 25);
        let mut g = Frames::default();
        let mut body = page(0, 20);
        body["totalFrames"] = json!(20);
        g.add(&body);
        assert!(!g.more);
        // The frame shown first is the top one with a source.
        let mut h = Frames::default();
        h.add(&json!({"stackFrames": [
            {"id": 1, "name": "libc", "presentationHint": "subtle", "source": {"path": "/lib/c.c"}},
            {"id": 2, "name": "main", "source": {"path": "/w/main.c"}, "line": 4},
        ]}));
        assert_eq!(h.first().unwrap().id, 2);
        assert_eq!(h.list[1].source, "main.c");
    }

    #[test]
    fn the_call_stack_shows_threads_when_there_are_several_and_more_frames_to_load() {
        let mut m = Model { session: Some("1".into()), ..Model::default() };
        m.threads = vec![Thread { id: 1, name: "main".into() }, Thread { id: 2, name: "worker".into() }];
        m.stopped = Some((1, "Paused on breakpoint".into()));
        let mut frames = Frames::default();
        frames.list = vec![Frame { id: 100, name: "main".into(), ..Frame::default() }];
        frames.more = true;
        m.frames.insert(1, frames.clone());
        m.frame = Some(100);
        let l = listing(&m);
        let got = ids(&l);
        let at = got.iter().position(|(id, _)| id == "s:stack").unwrap();
        assert_eq!(got[at + 1..at + 5], [
            ("t:1".into(), 1),
            ("f:100".into(), 2),
            ("more:1".into(), 2),
            ("t:2".into(), 1)
        ]);
        assert_eq!(l.rows["t:2"], Row::Thread { id: 2, name: "worker".into(), state: "Running".into() });
        assert!(matches!(&l.rows["f:100"], Row::Frame { chosen: true, .. }));
        // One thread: its frames straight under the section.
        m.threads.truncate(1);
        let got = ids(&listing(&m));
        assert!(got.contains(&("f:100".into(), 1)) && !got.iter().any(|(id, _)| id == "t:1"));
        // Several sessions: each listed, the threads under the one in focus.
        m.sessions = vec![("1".into(), "A".into(), "stopped".into()), ("2".into(), "B".into(), "running".into())];
        let got = ids(&listing(&m));
        let at = got.iter().position(|(id, _)| id == "s:stack").unwrap();
        assert_eq!(got[at + 1..at + 4], [("p:1".into(), 1), ("f:100".into(), 2), ("more:1".into(), 2)]);
        assert_eq!(got[at + 4], ("p:2".into(), 1));
    }

    #[test]
    fn watches_and_filters_are_listed() {
        let mut m = Model::default();
        m.watch = vec!["a + 1".into(), "obj".into()];
        m.watched.insert(0, Var::of_eval("a + 1", &json!({"success": true, "body": {"result": "3"}})));
        m.watched.insert(1, Var::of_eval("obj", &json!({"success": false, "message": "not defined"})));
        let caps = json!({"exceptionBreakpointFilters": [
            {"filter": "raised", "label": "Raised Exceptions"},
            {"filter": "uncaught", "label": "Uncaught Exceptions", "default": true},
        ]});
        let mut chosen = BTreeMap::new();
        assert_eq!(filters_of(&caps, &chosen).iter().map(|f| f.on).collect::<Vec<_>>(), [false, true]);
        chosen.insert("raised".to_string(), true);
        m.filters = filters_of(&caps, &chosen);
        assert!(m.filters[0].on);
        let l = listing(&m);
        let got = ids(&l);
        assert!(got.contains(&("w:0".into(), 1)) && got.contains(&("x:uncaught".into(), 1)));
        assert!(matches!(&l.rows["w:1"], Row::Watch { value: Some(v), .. } if v.error && v.value == "not defined"));
        assert_eq!(m.var("w:0").unwrap().value, "3");
        assert_eq!(paused_on(&json!({"reason": "breakpoint"})), "Paused on breakpoint");
        assert_eq!(paused_on(&json!({"reason": "exception", "description": "Paused on exception"})), "Paused on exception");
    }
}

//! The model router: which model answers a kind of request, how much it thinks, and what is asked when it fails.
//!
//! A request is of a kind (`Request::what`, and whether it follows tool results): the turn's first request of a step
//! (`turn`), one after tool results (`followup`), the wrap-up, a summary, a plan's second reading, the memory note, a
//! commit message or a pull request's text; and by whom or when it is made: a review's reader (`review`), the
//! session's own steps while the mode is plan (`plan`), a helper the model starts (`subagent`). A route says, for a
//! kind, any of: a `model` (as the gateway lists it, or `provider:model`), a `thinking` (`default`, `off`, `low`, … as
//! `/thinking` takes it) and a `fallback` list of models asked in turn when the first fails (the gateway away, the model not there, a stall). A
//! kind with no route is asked as the session has it, so nothing changes until someone writes a route.
//!
//! A route is resolved where the request is built ([`Router::resolve`]), so that what the caller decides after it (a
//! skip of the thinking, the room an answer is given) goes by what is sent. The gateway only asks the fallback.
//!
//! Routes come from the `agent.routes` setting and are changed for one session with `/route`.

use std::collections::BTreeMap;

use serde_json::Value;

use crate::types::{Request, Thinking};

/// The kinds a route may name, with what each is.
pub const KINDS: &[(&str, &str)] = &[
    ("turn", "a step's first request, after the person's words"),
    ("followup", "a request after tool results (a step that goes on)"),
    ("wrapup", "the answer asked for when the steps run out"),
    ("summary", "the summary that makes room in the window"),
    ("second-reading", "the second reading of a plan"),
    ("memory", "the note kept in memory after a turn"),
    ("commits", "a commit message, and the text of a pull request"),
    ("inline", "the lines chosen in an editor changed in place (Ctrl+I)"),
    ("review", "a review's reader and its checker, and the sub-agent that checks a result"),
    ("plan", "the session's own steps while the mode is plan"),
    ("subagent", "a helper whose definition names no model"),
    ("quick", "the PET's quick chat"),
];

/// The routes a step of an agent may take: a helper's own route stands in the place of all of them.
const STEPS: &[&str] = &["turn", "followup", "wrapup"];

/// What one kind is routed to. Each part is optional: what is not said stays as the session has it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Route {
    pub model: Option<String>,
    pub thinking: Option<Thinking>,
    /// Models asked, in this order, when the one before failed.
    pub fallback: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Router {
    routes: BTreeMap<String, Route>,
    /// What was passed over as the setting was read, in words: the kinds this version does not know.
    skipped: Vec<String>,
}

fn kind_of(request: &Request) -> Option<&'static str> {
    let what = request.what?;
    KINDS.iter().map(|(k, _)| *k).find(|k| *k == what)
}

impl Router {
    /// From the `agent.routes` setting: `{"summary": {"model": "m", "thinking": "off", "fallback": ["a"]}}`. A
    /// kind this version does not know (a later one's, a slip of the hand) is passed over alone and said in
    /// [`Router::skipped`], so that the other routes hold. A part of the wrong shape is an error that says which: a
    /// route that is silently dropped would be one nobody knows is not there.
    pub fn parse(value: &Value) -> Result<Self, String> {
        let (mut routes, mut skipped) = (BTreeMap::new(), Vec::new());
        let Some(map) = value.as_object() else {
            return if value.is_null() { Ok(Self::default()) } else { Err("agent.routes is an object".into()) };
        };
        for (kind, v) in map {
            if !KINDS.iter().any(|(k, _)| k == kind) {
                let known: Vec<&str> = KINDS.iter().map(|(k, _)| *k).collect();
                skipped.push(format!(
                    "agent.routes: no kind \"{kind}\" in this version, so it is passed over and the other routes hold (the kinds are {})",
                    known.join(", ")
                ));
                continue;
            }
            let Some(o) = v.as_object() else {
                return Err(format!("agent.routes.{kind} is an object with model, thinking, fallback"));
            };
            let mut route = Route::default();
            for (k, x) in o {
                match k.as_str() {
                    "model" => route.model = Some(string(kind, k, x)?),
                    "thinking" => route.thinking = Some(Thinking::parse(&string(kind, k, x)?)),
                    "fallback" => {
                        let Some(a) = x.as_array() else {
                            return Err(format!("agent.routes.{kind}.fallback is a list of models"));
                        };
                        for m in a {
                            route.fallback.push(string(kind, "fallback", m)?);
                        }
                    }
                    other => {
                        return Err(format!(
                            "agent.routes.{kind}: no part \"{other}\" (the parts are model, thinking, fallback)"
                        ));
                    }
                }
            }
            routes.insert(kind.clone(), route);
        }
        Ok(Self { routes, skipped })
    }

    /// The kinds passed over as the setting was read, each in words for the person.
    pub fn skipped(&self) -> &[String] {
        &self.skipped
    }

    pub fn is_empty(&self) -> bool {
        self.routes.is_empty()
    }

    /// The route of a kind, as it is written.
    pub fn get(&self, kind: &str) -> Option<&Route> {
        self.routes.get(kind)
    }

    /// Set (for this session) or, with `None`, clear a kind's route.
    pub fn set(&mut self, kind: &str, route: Option<Route>) {
        match route {
            Some(r) if r != Route::default() => {
                self.routes.insert(kind.to_string(), r);
            }
            _ => {
                self.routes.remove(kind);
            }
        }
    }

    /// The route of a request put on it where it is built: its model (the one it had is kept in `routed_from`) and
    /// its fallback. The thinking the route names is returned for the caller to put on its own way.
    pub fn resolve(&self, request: &mut Request) -> Option<Thinking> {
        let route = self.for_request(request)?;
        if let Some(m) = route.model.as_ref().filter(|m| **m != request.model) {
            request.routed_from = Some(std::mem::replace(&mut request.model, m.clone()));
        }
        request.fallback.clone_from(&route.fallback);
        // Planning goes on with the session's own model where the plan's cannot answer: it is asked last, and the
        // models before it are not waited for through an outage.
        if self.plans(request)
            && let Some(own) = request.routed_from.clone()
        {
            if !request.fallback.contains(&own) {
                request.fallback.push(own);
            }
            request.brief = true;
        }
        route.thinking.clone()
    }

    /// Whether the request takes the `plan` route.
    fn plans(&self, request: &Request) -> bool {
        request.plan && kind_of(request).is_some_and(|k| STEPS.contains(&k)) && self.routes.contains_key("plan")
    }

    /// The routes of a helper at work: its steps take `own` (none: what they take today), and never the session's
    /// `plan`.
    pub fn for_helper(&mut self, own: Option<Route>) {
        self.set("plan", None);
        if let Some(route) = own {
            for k in STEPS {
                self.set(k, None);
            }
            // The wrap-up is a step of its own kind; one after tool results takes the turn's where it has none.
            self.set("turn", Some(route.clone()));
            self.set("wrapup", Some(route));
        }
    }

    /// The routes of these kinds without their model: for an agent whose model was chosen for it.
    pub fn keep_model(&mut self, kinds: &[&str]) {
        for k in kinds {
            if let Some(r) = self.routes.get(*k) {
                let r = Route { model: None, ..r.clone() };
                self.set(k, Some(r));
            }
        }
    }

    /// Every route, by kind.
    pub fn all(&self) -> impl Iterator<Item = (&str, &Route)> {
        self.routes.iter().map(|(k, r)| (k.as_str(), r))
    }

    /// The route a request takes: a request after tool results takes `followup` where there is one, else its kind's.
    pub fn for_request(&self, request: &Request) -> Option<&Route> {
        if self.plans(request) {
            return self.routes.get("plan");
        }
        let kind = kind_of(request)?;
        let followup = (kind == "turn" && request.after_tools).then(|| self.routes.get("followup")).flatten();
        followup.or_else(|| self.routes.get(kind))
    }
}

fn string(kind: &str, part: &str, v: &Value) -> Result<String, String> {
    match v.as_str().map(str::trim) {
        Some(s) if !s.is_empty() => Ok(s.to_string()),
        _ => Err(format!("agent.routes.{kind}.{part} is a word")),
    }
}

impl Route {
    /// The route in a line, as `/route` shows it.
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some(m) = &self.model {
            parts.push(format!("model {m}"));
        }
        match &self.thinking {
            Some(Thinking::Default) => parts.push("thinking default".into()),
            Some(Thinking::Off) => parts.push("thinking off".into()),
            Some(Thinking::Level(l)) => parts.push(format!("thinking {l}")),
            None => {}
        }
        if !self.fallback.is_empty() {
            parts.push(format!("then {}", self.fallback.join(", ")));
        }
        parts.join(", ")
    }
}

/// What `/route` was told.
#[derive(Debug, PartialEq, Eq)]
pub enum Change {
    /// Show every route.
    Show,
    /// Set a kind's route (parts not said stay as they were in the route).
    Set(&'static str, Route),
    /// Clear a kind's route (`/route summary off`), or all of them (`/route off`).
    Clear(Option<&'static str>),
}

/// `/route`, `/route off`, `/route KIND off`, `/route KIND model=M thinking=T fallback=A,B`. A part not said is left
/// out of the new route: `/route summary thinking=off` replaces the route of `summary` with one that only sets that.
pub fn command(rest: &str) -> Result<Change, String> {
    let words: Vec<&str> = rest.split_whitespace().collect();
    let kind = |w: &str| {
        KINDS.iter().map(|(k, _)| *k).find(|k| *k == w).ok_or_else(|| {
            let known: Vec<&str> = KINDS.iter().map(|(k, _)| *k).collect();
            format!("no kind \"{w}\": the kinds are {}", known.join(", "))
        })
    };
    match words.as_slice() {
        [] => Ok(Change::Show),
        ["off"] => Ok(Change::Clear(None)),
        [k, "off"] => Ok(Change::Clear(Some(kind(k)?))),
        [k, parts @ ..] => {
            let k = kind(k)?;
            let mut route = Route::default();
            for part in parts {
                match part.split_once('=') {
                    Some(("model", v)) if !v.is_empty() => route.model = Some(v.to_string()),
                    Some(("thinking", v)) if !v.is_empty() => route.thinking = Some(Thinking::parse(v)),
                    Some(("fallback", v)) if !v.is_empty() => {
                        route.fallback = v.split(',').filter(|m| !m.is_empty()).map(str::to_string).collect()
                    }
                    _ => {
                        return Err(format!(
                            "\"{part}\": say model=NAME, thinking=LEVEL or fallback=A,B (or \"off\" to clear {k})"
                        ));
                    }
                }
            }
            if route == Route::default() {
                return Err(format!("/route {k} needs model=, thinking= or fallback= (or off)"));
            }
            Ok(Change::Set(k, route))
        }
    }
}

/// What a route's own thinking level costs, as `/route` and the settings say it.
pub const REREAD_NOTE: &str = "A thinking level other than the session's changes what the model's template is told, so the server reads the whole prompt again (off is expected not to, on Arena's gateway: the same request shape as the 1.2 skip-thinking path, not measured live in 1.4.0).";

/// The routes as lines, with the kinds that have none said once. `session` is the session's thinking: where a route
/// names another level, what that costs is said under them.
pub fn show(router: &Router, session: &Thinking) -> String {
    if router.is_empty() {
        let kinds: Vec<&str> = KINDS.iter().map(|(k, _)| *k).collect();
        return format!(
            "No routes: every request is asked as the session has it. Kinds: {}.\n  /route KIND model=M thinking=off fallback=A,B   (agent.routes in the settings keeps them)",
            kinds.join(", ")
        );
    }
    let mut lines: Vec<String> = router.all().map(|(k, r)| format!("{k}: {}", r.describe())).collect();
    // The kinds that ask the session's own conversation: the others send a prompt of their own.
    let rereads = ["turn", "followup", "wrapup", "summary", "plan"]
        .iter()
        .any(|k| router.get(k).and_then(|r| r.thinking.as_ref()).is_some_and(|t| *t != Thinking::Off && t != session));
    if rereads {
        lines.push(REREAD_NOTE.to_string());
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn req(what: &'static str, after_tools: bool) -> Request {
        Request { what: Some(what), after_tools, ..Default::default() }
    }

    #[test]
    fn nothing_written_routes_nothing() {
        let r = Router::parse(&json!({})).expect("empty");
        assert!(r.is_empty());
        assert_eq!(r.for_request(&req("turn", false)), None);
        assert!(Router::parse(&Value::Null).expect("null").is_empty());
    }

    #[test]
    fn a_route_has_a_model_a_thinking_and_a_fallback() {
        let r = Router::parse(&json!({"summary": {"model": "small", "thinking": "off", "fallback": ["big", "p:x"]}}))
            .expect("parses");
        let route = r.for_request(&req("summary", false)).expect("route");
        assert_eq!(route.model.as_deref(), Some("small"));
        assert_eq!(route.thinking, Some(Thinking::Off));
        assert_eq!(route.fallback, ["big", "p:x"]);
        assert_eq!(route.describe(), "model small, thinking off, then big, p:x");
        assert_eq!(r.for_request(&req("memory", false)), None, "a kind with no route is left as the session has it");
    }

    #[test]
    fn a_step_after_tool_results_takes_followup_before_turn() {
        let r = Router::parse(&json!({"turn": {"model": "big"}, "followup": {"thinking": "off"}})).expect("parses");
        assert_eq!(r.for_request(&req("turn", false)).and_then(|x| x.model.as_deref()), Some("big"));
        let after = r.for_request(&req("turn", true)).expect("followup");
        assert_eq!((after.model.as_deref(), after.thinking.clone()), (None, Some(Thinking::Off)));
        // Where there is no followup route, the turn's own is taken.
        let only = Router::parse(&json!({"turn": {"model": "big"}})).expect("parses");
        assert_eq!(only.for_request(&req("turn", true)).and_then(|x| x.model.as_deref()), Some("big"));
    }

    #[test]
    fn a_wrong_route_says_what_is_wrong() {
        let e = Router::parse(&json!({"summary": {"modle": "x"}})).expect_err("a wrong route");
        assert!(e.contains("no part \"modle\""), "{e}");
        assert!(Router::parse(&json!({"summary": {"model": 3}})).is_err());
        assert!(Router::parse(&json!({"summary": {"fallback": "x"}})).is_err());
        assert!(Router::parse(&json!([])).is_err());
    }

    #[test]
    fn a_kind_not_known_is_passed_over_alone_and_said() {
        let r = Router::parse(&json!({"sumary": {"model": 3}, "summary": {"model": "small"}})).expect("the rest holds");
        assert_eq!(r.get("summary").and_then(|x| x.model.as_deref()), Some("small"));
        assert_eq!(r.all().count(), 1);
        let said = r.skipped();
        assert!(said.len() == 1 && said[0].contains("no kind \"sumary\"") && said[0].contains("summary"), "{said:?}");
        assert!(Router::parse(&json!({"summary": {}})).expect("parses").skipped().is_empty());
    }

    #[test]
    fn a_step_in_plan_mode_takes_the_plans_route_and_ends_at_the_sessions_model() {
        let r = Router::parse(&json!({"plan": {"model": "wise", "fallback": ["b"]}, "followup": {"model": "f"}}))
            .expect("parses");
        let plan = |what, after| Request { model: "mine".into(), plan: true, ..req(what, after) };
        for mut ask in [plan("turn", false), plan("turn", true), plan("wrapup", false)] {
            r.resolve(&mut ask);
            assert_eq!((ask.model.as_str(), ask.routed_from.as_deref(), ask.brief), ("wise", Some("mine"), true));
            assert_eq!(ask.fallback, ["b", "mine"]);
        }
        // What is not a step of the session's, and a step in another mode, are as they were.
        let mut summary = plan("summary", false);
        r.resolve(&mut summary);
        assert_eq!((summary.model.as_str(), summary.brief), ("mine", false));
        let mut acts = Request { model: "mine".into(), ..req("turn", true) };
        r.resolve(&mut acts);
        assert_eq!((acts.model.as_str(), acts.brief, acts.fallback.len()), ("f", false, 0));
        // With no route for plan, a step in plan mode is asked as any other.
        let none = Router::parse(&json!({"turn": {"model": "t"}})).expect("parses");
        let mut ask = plan("turn", false);
        none.resolve(&mut ask);
        assert_eq!((ask.model.as_str(), ask.brief), ("t", false));
    }

    #[test]
    fn a_helpers_own_route_stands_for_every_step_of_its_and_the_plans_never_does() {
        let all = json!({"plan": {"model": "p"}, "turn": {"model": "t"}, "followup": {"model": "f"}, "summary": {"model": "s"}});
        let mut r = Router::parse(&all).expect("parses");
        r.for_helper(None);
        assert_eq!(r.get("plan"), None);
        assert_eq!(r.for_request(&req("turn", true)).and_then(|x| x.model.as_deref()), Some("f"));
        r.for_helper(Some(Route { thinking: Some(Thinking::Off), ..Default::default() }));
        for ask in [req("turn", false), req("turn", true), req("wrapup", false)] {
            assert_eq!(r.for_request(&ask).map(Route::describe).as_deref(), Some("thinking off"));
        }
        assert_eq!(r.get("summary").and_then(|x| x.model.as_deref()), Some("s"));
    }

    #[test]
    fn a_session_sets_and_clears_a_route() {
        let mut r = Router::default();
        r.set("summary", Some(Route { model: Some("m".into()), ..Default::default() }));
        assert_eq!(r.get("summary").and_then(|x| x.model.as_deref()), Some("m"));
        r.set("summary", None);
        assert!(r.is_empty());
        r.set("summary", Some(Route::default()));
        assert!(r.is_empty(), "a route that says nothing is no route");
    }

    #[test]
    fn the_route_command_in_its_forms() {
        assert_eq!(command(""), Ok(Change::Show));
        assert_eq!(command("off"), Ok(Change::Clear(None)));
        assert_eq!(command("summary off"), Ok(Change::Clear(Some("summary"))));
        let Ok(Change::Set("followup", r)) = command("followup thinking=off model=small fallback=a,b") else {
            panic!("a set");
        };
        assert_eq!(r.describe(), "model small, thinking off, then a, b");
        assert!(command("sumary off").expect_err("a wrong route").contains("no kind"));
        assert!(command("summary").expect_err("a wrong route").contains("needs"));
        assert!(command("summary model=").expect_err("a wrong route").contains("say model="));
        assert!(show(&Router::default(), &Thinking::Default).starts_with("No routes"));
        let mut r = Router::default();
        r.set("memory", Some(Route { thinking: Some(Thinking::Off), ..Default::default() }));
        assert_eq!(show(&r, &Thinking::Default), "memory: thinking off");
    }

    #[test]
    fn a_level_other_than_the_sessions_says_that_the_prompt_is_read_again() {
        let r = Router::parse(&json!({"followup": {"thinking": "high"}})).expect("parses");
        assert!(show(&r, &Thinking::Default).contains("reads the whole prompt again"));
        assert_eq!(show(&r, &Thinking::parse("high")), "followup: thinking high");
        let off = Router::parse(&json!({"followup": {"thinking": "off"}})).expect("parses");
        assert_eq!(show(&off, &Thinking::Default), "followup: thinking off");
    }

    #[test]
    fn resolving_puts_the_model_and_the_fallback_on_and_hands_the_thinking_back() {
        let mut router =
            Router::parse(&json!({"summary": {"model": "small", "thinking": "off", "fallback": ["a"]}})).expect("ok");
        let mut ask = Request { model: "mine".into(), ..req("summary", false) };
        assert_eq!(router.resolve(&mut ask), Some(Thinking::Off));
        assert_eq!((ask.model.as_str(), ask.routed_from.as_deref()), ("small", Some("mine")));
        assert_eq!((ask.fallback, ask.thinking), (vec!["a".to_string()], Thinking::Default));
        router.keep_model(&["summary", "turn"]);
        let mut ask = Request { model: "mine".into(), ..req("summary", false) };
        router.resolve(&mut ask);
        assert_eq!((ask.model.as_str(), ask.routed_from), ("mine", None));
    }
}

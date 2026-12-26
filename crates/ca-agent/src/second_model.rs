//! A second model beside the session's: a helper's (`subagent`), a review's (`review`) or the plan's (`plan`), as
//! `agent.routes` names it.
//!
//! A helper works in a context of its own, so it is sized for the window of the model that reads it, and where that
//! model cannot answer the session's own takes the work over from where it stands. The session's own steps in plan
//! mode keep the session's conversation: one that does not fit the plan's model is asked of the session's, so
//! planning neither overflows a smaller window nor has the conversation summarized for it. Nor is a conversation with
//! pictures asked of a model whose list says that it does not see them: the list's word is enough where the session's own
//! model can look instead, which is sent them whatever its list says.

use std::sync::Arc;

use ca_llm::{Gateway, Request, Thinking};
use ca_tools::Tool;

use crate::context::{self, Window};
use crate::instructions::SMALL_WINDOW;
use crate::task::Crew;
use crate::{Agent, Events};

/// The tools sent whole to a helper whose window is small while the session's is not; its others are listed for it to
/// load. In a small session they are listed already.
const SENT_WHOLE: &[&str] = &[
    "read_file",
    "write_file",
    "edit_file",
    "list_dir",
    "glob",
    "grep",
    "run_shell",
    "command_output",
    "stop_command",
];

/// What a helper works with.
pub(crate) struct Helper {
    /// The session's gateway, its routes those of this helper's steps.
    pub gateway: Gateway,
    pub model: String,
    pub window: Window,
    /// The model is another than the session's: the session's takes over where it cannot answer.
    pub second: bool,
}

/// What a helper of `crew` works with: the first of `kinds` that has a route says, and with none it is as the
/// session's `task` always had it. A model that lately did not answer is passed over for the route's next, and one
/// whose window the instructions and tools alone fill is not used.
pub(crate) fn helper(crew: &Crew, kinds: &[&str]) -> Helper {
    let mut gateway = crew.gateway.clone();
    let route = kinds.iter().find_map(|k| gateway.router.get(k)).cloned();
    let as_today = |mut gateway: Gateway| {
        gateway.router.for_helper(None);
        Helper { gateway, model: crew.model.clone(), window: crew.window.clone(), second: false }
    };
    let Some(mut route) = route else { return as_today(gateway) };
    let mut models: Vec<String> = route.model.take().or_else(|| Some(crew.model.clone())).into_iter().collect();
    models.append(&mut route.fallback);
    // Nor is one with no price while there is a limit in money, and the person is told.
    models.retain(|m| {
        if !gateway.meter.may_use(m) {
            if *m != crew.model
                && let Some(said) = gateway.meter.passed_over(m)
            {
                (crew.say)(format!("  ↳ {said}"));
            }
            return *m == crew.model;
        }
        *m == crew.model || !gateway.resting(m) && fits(crew, &window_of(&gateway, crew, m))
    });
    if models.is_empty() {
        return as_today(gateway);
    }
    let model = models.remove(0);
    route.fallback = models;
    let window = window_of(&gateway, crew, &model);
    let second = model != crew.model;
    if second {
        // The session's model is there to go on with: an outage of this one is not waited through,
        // and each model before the last of its own is passed over whatever its failure.
        gateway.outage_wait = std::time::Duration::ZERO;
        gateway.brief = true;
    }
    gateway.router.for_helper(Some(route));
    Helper { gateway, model, window, second }
}

/// The window of `model`, compacting as the session does; the session's where nothing says it.
pub(crate) fn window_of(gateway: &Gateway, crew: &Crew, model: &str) -> Window {
    match gateway.window_of(model).filter(|_| model != crew.model) {
        Some((size, most)) => Window::new(Some(size), most, crew.window.compact_at, crew.window.target),
        None => crew.window.clone(),
    }
}

/// Whether the crew's instructions and tools leave a helper room to work in `window`.
fn fits(crew: &Crew, window: &Window) -> bool {
    let (mut tools, mut listed) = (crew.tools.clone(), crew.deferred.clone());
    hold_back(&mut tools, &mut listed, window, &crew.window);
    !window.prefix_over(prefix(crew, &tools, window))
}

fn prefix(crew: &Crew, tools: &[Arc<dyn Tool>], window: &Window) -> u64 {
    let defs: Vec<_> = tools.iter().map(|t| t.def()).collect();
    window.tokens(context::request_chars(&crew.system, &[], &defs))
}

/// The tools a smaller window than the session's is not sent whole, listed instead.
pub(crate) fn hold_back(
    tools: &mut Vec<Arc<dyn Tool>>,
    listed: &mut Vec<Arc<dyn Tool>>,
    window: &Window,
    session: &Window,
) {
    if window.size >= SMALL_WINDOW || session.size < SMALL_WINDOW {
        return;
    }
    let (send, mut hold): (Vec<_>, Vec<_>) =
        std::mem::take(tools).into_iter().partition(|t| SENT_WHOLE.contains(&t.def().name.as_str()));
    *tools = send;
    hold.append(listed);
    *listed = hold;
}

/// Whether a task of `chars` characters takes more than half of what `window` has beside the instructions and the tools:
/// too much to do the work in it.
pub(crate) fn too_long(crew: &Crew, window: &Window, chars: usize) -> bool {
    let (mut tools, mut listed) = (crew.tools.clone(), crew.deferred.clone());
    hold_back(&mut tools, &mut listed, window, &crew.window);
    window.tokens(chars) * 2 > window.room(prefix(crew, &tools, window))
}

/// How many characters of something to read (a diff) a helper's first message may hold: under half of what its window
/// has beside the instructions and the tools, so that it can still read around it, and never over `most`.
pub(crate) fn reading_room(crew: &Crew, helper: &Helper, most: usize) -> usize {
    let (mut tools, mut listed) = (crew.tools.clone(), crew.deferred.clone());
    hold_back(&mut tools, &mut listed, &helper.window, &crew.window);
    let room = helper.window.room(prefix(crew, &tools, &helper.window));
    ((room as f64 * 0.45 * helper.window.chars_per_token) as usize).clamp(2_000.min(most), most)
}

/// What the session's model is told as it takes a helper's work over: `task` again where what was done is too long for
/// its window, which is then summarized.
pub(crate) fn taken_over(task: &str, too_long: bool) -> String {
    let mut said = "(Code Arena: the model that worked on this task stopped answering, and you go on in its place. What it did so far is above, done: carry on from there and end with the report.)".to_string();
    if too_long {
        said.push_str(&format!("\n\nThe task:\n{task}"));
    }
    said
}

/// What a turn knows of the routes of its own steps.
#[derive(Default)]
pub(crate) struct Steps {
    /// Said once each: the plan's model is too small for the conversation, and a route's model does not see its pictures.
    too_long_said: bool,
    unseen_said: bool,
    /// A route's model refused the pictures: the session's own is asked while the conversation has some.
    pub refused_pictures: bool,
}

impl Agent {
    /// The route of a turn's own request put on it: in plan mode the plan's, where the conversation fits that model's
    /// window. A model that does not see is not asked about a conversation with pictures: the session's own is, which
    /// was shown them. Each is said once a turn. Gives the thinking the route names.
    pub(crate) fn route_step(
        &self,
        request: &mut Request,
        steps: &mut Steps,
        events: &mut dyn Events,
    ) -> Option<Thinking> {
        let router = &self.gateway.router;
        // Where the session's own model takes none either, no other is kept from its work for them.
        let pictures =
            request.messages.iter().any(|m| !m.images.is_empty()) && self.gateway.sees_pictures(&self.model).sent();
        let blind = |model: &str| {
            pictures && model != self.model && (steps.refused_pictures || self.gateway.sees_pictures(model).says_no())
        };
        let mut unseen = None;
        request.plan = self.policy.mode() == crate::policy::Mode::Plan && router.get("plan").is_some();
        if request.plan {
            let chars = context::request_chars("", &request.messages, &request.tools);
            let holds = |model: &str| {
                let window = self.gateway.window_of(model).filter(|_| model != self.model);
                let Some((size, most)) = window else { return true };
                self.window.tokens(chars) <= Window::new(Some(size), most, None, 25).limit()
            };
            let mut planned =
                Request { model: self.model.clone(), what: request.what, plan: true, ..Default::default() };
            router.resolve(&mut planned);
            if !holds(&planned.model) {
                if !std::mem::replace(&mut steps.too_long_said, true) {
                    events.notice(&format!(
                        "This conversation is longer than the window of {}, the model for planning: {} plans on.",
                        planned.model, self.model
                    ));
                }
            } else if blind(&planned.model) {
                unseen = Some(planned.model);
            } else {
                let thinking = router.resolve(request);
                request.fallback.retain(|m| holds(m) && !blind(m));
                return thinking;
            }
            request.plan = false;
        }
        let mut thinking = router.resolve(request);
        if blind(&request.model)
            && let Some(own) = request.routed_from.take()
        {
            unseen = Some(std::mem::replace(&mut request.model, own));
            thinking = None;
        }
        // One that refused them was told of then.
        if let Some(model) = unseen
            && !steps.refused_pictures
            && !std::mem::replace(&mut steps.unseen_said, true)
        {
            events.notice(&format!(
                "{model} does not see the pictures of this conversation: {} is asked instead.",
                self.model
            ));
        }
        thinking
    }
}

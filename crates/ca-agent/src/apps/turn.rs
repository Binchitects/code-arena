//! A turn whose model is an app: the person's words go to the app, what it says and does is shown as the chat's
//! events, each of its asks is decided by the session's mode, kept rules, Laya and the person, and the chat keeps a
//! plain-text copy of the turn (the person's words, the app's answer) with the app's session to go on.

use std::collections::HashSet;

use ca_llm::Message;
use ca_tools::Output;

use super::{AppError, Got, TurnSettings, app_model};
use crate::policy::{Decision, Mode};
use crate::turn::{Call, Events, TurnError, TurnOutcome};

impl crate::Agent {
    /// The turn of `words` (the person's message as the model would read it, `@files` and all), given to the app
    /// the session's model names. The person's message was kept already.
    pub(crate) async fn app_turn(&mut self, words: &str, events: &mut dyn Events) -> Result<TurnOutcome, TurnError> {
        let model = self.model.clone();
        let Some((kind, own_model)) = app_model(&model) else {
            return Err(TurnError::App(format!("{model} names no app")));
        };
        if self.gateway.meter.limited() {
            return Err(TurnError::App(crate::cost::app_refused(kind.product())));
        }
        // Watched from before the mode is read for the turn, so that no change is missed while the app starts.
        let mut modes = self.policy.live().map(|l| l.watch());
        let settings = TurnSettings {
            model: own_model.map(str::to_string),
            thinking: self.thinking.clone(),
            mode: self.policy.mode(),
            cwd: self.ctx.workspace.cwd().to_path_buf(),
        };
        let key = super::live_key(&model, &self.thinking);
        let source = match self.apps.take_live(&key).await {
            Some(s) => s,
            None => {
                // A session of its own, begun now: what the chat said before (on another model, or before a rewind
                // or a fork) is not in it.
                let earlier = self.history.iter().any(|m| m.role == ca_llm::Role::Assistant);
                if earlier && !self.apps.sessions.contains_key(&kind) {
                    events.notice(&format!(
                        "{} begins a session of its own: the chat's earlier turns are not in it",
                        kind.product()
                    ));
                }
                self.apps.start(&model, &self.thinking, &settings.cwd).await.map_err(TurnError::App)?
            }
        };
        // Put back in the session's slot however the turn ends: dropped where it is (the person stopped it), it is
        // told to cancel at once and heard to its end in the background, so its session goes on.
        let mut held = Held {
            slot: self.apps.slot(),
            key: key.clone(),
            source: Some(source),
            finished: false,
            settle: self.apps.settle_wait(),
        };
        let source = held.source.as_mut().expect("held");
        if let Err(e) = source.begin(words, &settings).await {
            // A model it does not offer leaves it as it was, for the next turn; one that ended is started again.
            if matches!(e, AppError::Ended(_)) || source.gone() {
                held.source = None;
            } else {
                held.finished = true;
            }
            return Err(TurnError::App(e.to_string()));
        }
        // The mode made stricter while it works: it began with more leave than the mode now gives (Codex's sandbox,
        // Claude Code's mode are set as the turn begins), so its turn is stopped.
        let began_in = settings.mode;
        let mut out = TurnOutcome { steps: 1, ..Default::default() };
        let mut answer = String::new();
        let mut begun: HashSet<String> = HashSet::new();
        // Calls refused here: what the app says of them after (failed, cancelled) is not shown as their run.
        let mut denied: HashSet<String> = HashSet::new();
        let mut tools: std::collections::HashMap<String, super::Tool> = Default::default();
        let ended = loop {
            enum Step {
                Got(Result<Got, AppError>),
                Mode(Option<Mode>),
            }
            let step = match modes.as_mut() {
                Some(rx) => tokio::select! {
                    biased;
                    m = async { rx.changed().await.ok().map(|()| *rx.borrow_and_update()) } => Step::Mode(m),
                    g = source.next() => Step::Got(g),
                },
                None => Step::Got(source.next().await),
            };
            let got = match step {
                Step::Mode(None) => {
                    modes = None;
                    continue;
                }
                Step::Mode(Some(now)) => {
                    if stricter(now, began_in) {
                        modes = None;
                        events.notice(&format!(
                            "The mode is now {}: {}'s turn is stopped, since it began with more leave than that",
                            now.name(),
                            kind.product()
                        ));
                        source.cancel().await;
                    }
                    continue;
                }
                Step::Got(Ok(g)) => g,
                Step::Got(Err(e)) => break Err(e),
            };
            match got {
                Got::Text(t) => {
                    events.text(&t);
                    self.streamed.add(&t, "");
                    answer.push_str(&t);
                }
                Got::Thinking(t) => {
                    events.reasoning(&t);
                    self.streamed.add("", &t);
                }
                Got::Notice(n) => events.notice(&n),
                Got::Session(id) => {
                    self.apps.sessions.insert(kind, id.clone());
                    if let Some(r) = self.recorder.as_mut() {
                        r.app_session(kind.name(), &id);
                    }
                }
                Got::ToolStart(tool) => {
                    if denied.contains(&tool.id) {
                        continue;
                    }
                    if begun.insert(tool.id.clone()) {
                        events.tool_start(&call_of(&tool));
                        out.tool_calls += 1;
                    }
                    tools.insert(tool.id.clone(), tool);
                }
                Got::ToolEnd { id, text, is_error, wrote } => {
                    // A call refused here ends as the app says it did: already shown as not run.
                    if !begun.contains(&id) || denied.contains(&id) {
                        continue;
                    }
                    let Some(tool) = tools.get(&id) else { continue };
                    let o = Output { text: self.ctx.secrets.hide(text), is_error, wrote: wrote.clone(), whole: None };
                    events.tool_end(&call_of(tool), &o, std::time::Duration::ZERO);
                    for w in wrote {
                        if !out.wrote.contains(&w) {
                            out.wrote.push(w);
                        }
                    }
                }
                Got::Ask { ask, mut tool } => {
                    // A path the app gives whole is judged as the session's own tools name it, relative to the
                    // folder; a deny rule written for the whole path holds too.
                    let whole = in_folder(&self.ctx.workspace, &mut tool);
                    let call = call_of(&tool);
                    // What was not read from a field the protocol names, and a path outside the session's folders
                    // (read or changed), asks whatever the mode and the rules say.
                    let outside = tool.paths.iter().any(|p| self.ctx.workspace.resolve(p).is_err());
                    let permission = (!tool.structured || outside).then_some("ask");
                    let refused = whole.and_then(|w| match self.policy.decide(&tool.name, tool.kind, &w) {
                        Decision::Refuse(why) => Some(why),
                        _ => None,
                    });
                    let allowed = match refused {
                        Some(why) => Err(why),
                        None => self.allow(tool.kind, &call, permission, events).await,
                    };
                    let said = source.answer(ask, allowed.is_ok()).await;
                    match allowed {
                        Ok(()) => {
                            denied.remove(&tool.id);
                            if begun.insert(tool.id.clone()) {
                                events.tool_start(&call);
                                out.tool_calls += 1;
                            }
                        }
                        Err(why) => {
                            events.tool_not_run(&call, &why, true);
                            denied.insert(tool.id.clone());
                        }
                    }
                    tools.insert(tool.id.clone(), tool);
                    if let Err(e) = said {
                        break Err(e);
                    }
                }
                Got::Usage(u) => out.usage = u,
                Got::Done(stop) => break Ok(stop),
            }
        };
        match ended {
            Ok(stop) => {
                held.finished = true;
                match stop.as_str() {
                    "max_tokens" | "max_turn_requests" => {
                        events.notice(&format!("{} stopped the turn at its own limit ({stop})", kind.product()))
                    }
                    "refusal" => events.notice(&format!("{} refused to go on with this turn", kind.product())),
                    _ => {}
                }
            }
            // The app ended or broke the protocol: started again at the next turn, with its session where it can.
            // What it said of its answer is kept.
            Err(e) => {
                held.source = None;
                self.keep_cut_answer();
                return Err(TurnError::App(e.to_string()));
            }
        }
        drop(held);
        events.step_end();
        self.streamed = Default::default();
        let _ = self.add(Message::assistant(answer.clone()), false);
        self.saved()?;
        out.answer = answer;
        out.refused = std::mem::take(&mut self.refused);
        log_usage(self, kind, &out);
        Ok(out)
    }
}

/// The app's source, held by its turn and put back in the session's slot however the turn ends: ready, or (its
/// turn stopped) ending that turn in the background.
struct Held {
    slot: super::Slot,
    key: String,
    source: Option<Box<dyn super::Source>>,
    finished: bool,
    settle: std::time::Duration,
}

impl Drop for Held {
    fn drop(&mut self) {
        let Some(source) = self.source.take() else { return };
        let key = self.key.clone();
        let parked = if self.finished {
            super::Parked::Ready { key, source }
        } else {
            // With no runtime to hear it end, it is ended here.
            let Some(task) = super::settle(source, self.settle) else { return };
            super::Parked::Settling { key, task }
        };
        if let Ok(mut s) = self.slot.lock() {
            *s = Some(parked);
        }
    }
}

/// Whether `now` gives an app less leave than the mode its turn began in: plan after any other, ask after auto-edit
/// or yolo.
fn stricter(now: Mode, began: Mode) -> bool {
    let rank = |m: Mode| match m {
        Mode::Plan => 0,
        Mode::Ask => 1,
        Mode::AutoEdit => 2,
        Mode::Yolo => 3,
    };
    rank(now) <= 1 && rank(now) < rank(began)
}

/// A file tool's whole path inside the session's working folder, given as the session's own tools name it (relative
/// to the folder): the whole path it had, when it was changed.
fn in_folder(ws: &ca_workspace::Workspace, tool: &mut super::Tool) -> Option<String> {
    if !matches!(tool.name.as_str(), "read_file" | "edit_file" | "write_file")
        || tool.paths.len() != 1
        || tool.paths[0] != tool.subject
        || !std::path::Path::new(&tool.subject).is_absolute()
    {
        return None;
    }
    let real = ws.resolve(&tool.subject).ok()?;
    let cwd = std::fs::canonicalize(ws.cwd()).unwrap_or_else(|_| ws.cwd().to_path_buf());
    let rel = real.strip_prefix(&cwd).or_else(|_| real.strip_prefix(ws.cwd())).ok()?;
    if rel.as_os_str().is_empty() {
        return None;
    }
    let shown = rel.to_string_lossy().replace('\\', "/");
    Some(std::mem::replace(&mut tool.subject, shown))
}

fn call_of(tool: &super::Tool) -> Call<'_> {
    Call { id: &tool.id, name: &tool.name, subject: &tool.subject, arguments: &tool.arguments }
}

/// A line in the usage log (`CODE_ARENA_USAGE_LOG`) for the turn: the app's name and what it said it used, never
/// the words. Its cost is the app's own (a plan's, not billed here), so none is said.
fn log_usage(agent: &crate::Agent, kind: super::AppKind, out: &TurnOutcome) {
    let Some(log) = agent.gateway.usage_log.as_ref() else { return };
    let line = serde_json::json!({
        "time": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0),
        "model": agent.model,
        "source": format!("app:{}", kind.name()),
        "purpose": "turn",
        "session": agent.gateway.session,
        "prompt": out.usage.prompt,
        "cached": out.usage.cached,
        "completion": out.usage.completion,
        "tool_calls": out.tool_calls,
    });
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
        let _ = writeln!(f, "{line}");
    }
}

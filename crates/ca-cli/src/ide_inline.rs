//! Edit in place (Ctrl+I in the window's editor): the lines the person chose and what they want done with them, asked
//! of the model on the side.
//!
//! - `inline_edit{id, path, language, instruction, before, text, after}` [T] → `inline_edited{id, path, text}` (the
//!   text to put in the place of `text`) or `inline_edited{id, path, error}`. `text` is whole lines, 400 or 24,000
//!   characters at most; of `before` and `after`, the text around it, the model is given the nearest 6,000 and 2,000
//!   characters. `id` is the window's own: a reply goes to every face, and each takes only its own. Asked while a
//!   turn runs too, and a turn that begins does not end it.
//! - `inline_edit_stop{id}` [T]: the request of that id is ended and answered by nothing.
//!
//! Nothing is written: no file, no conversation. The model is the `inline` route's, else the session's
//! (`ca_agent::inline_edit`).

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use ca_agent::inline_edit::{self, Asked};
use serde_json::{Value, json};
use tokio::task::AbortHandle;

use crate::ide_ext::{Area, Rule, Shared, kind, send};

/// The most that are asked at once: the windows of a session have one each.
const MOST: usize = 4;

/// This area in the driver.
pub struct Here;

/// The requests being asked, by their id.
#[derive(Default)]
struct Asking(Mutex<HashMap<String, AbortHandle>>);

impl Asking {
    fn now(&self) -> MutexGuard<'_, HashMap<String, AbortHandle>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stop(&self, id: &str) {
        if let Some(task) = self.now().remove(id) {
            task.abort();
        }
    }
}

/// Whether the file may hold secrets by its name, its own or that of the file a link leads to.
fn holds_secrets(sh: &Shared, path: &str) -> bool {
    ca_tools::text::holds_secrets(path) || sh.workspace.resolve(path).is_ok_and(|real| crate::ask_change::secret(&real))
}

async fn asked(sh: Shared, a: Asked) -> Result<(String, ca_llm::Usage), String> {
    if holds_secrets(&sh, &a.path) {
        return Err("The file may hold secrets, so its text is not sent to the model.".into());
    }
    let crew = sh.crew.lock().ok().and_then(|c| c.clone()).ok_or("The session is not ready yet. Try again.")?;
    inline_edit::propose(&sh.gateway, &sh.was.model, &sh.tags, &crew.hooks, &crew.ctx.secrets, &a).await
}

impl Area for Here {
    const MESSAGES: &'static [(&'static str, Rule)] = &[("inline_edit", Rule::Turn), ("inline_edit_stop", Rule::Turn)];

    fn shared(sh: &Shared, m: &Value) -> bool {
        let text = |k: &str| m[k].as_str().unwrap_or("").to_string();
        let id = text("id");
        let asking = sh.kept.of::<Asking>();
        match kind(m) {
            "inline_edit" => {}
            "inline_edit_stop" => {
                asking.stop(&id);
                return true;
            }
            _ => return false,
        }
        let path = text("path");
        let reply = {
            let (out, id, path) = (sh.out.clone(), id.clone(), path.clone());
            move |said: Result<(String, ca_llm::Usage), String>| send(&out, answer(&id, &path, said))
        };
        if id.is_empty() {
            return true;
        }
        asking.stop(&id);
        // Held until the request is among those asked, so that it is not taken out before it is in.
        let mut now = asking.now();
        if now.len() >= MOST {
            reply(Err("Too many edits are being asked for at once. Wait for one to end.".into()));
            return true;
        }
        let a = Asked {
            path,
            language: text("language"),
            instruction: text("instruction"),
            before: text("before"),
            text: text("text"),
            after: text("after"),
        };
        let (sh2, asking2, id2) = (sh.clone(), asking.clone(), id.clone());
        let task = tokio::spawn(async move {
            let said = asked(sh2, a).await;
            // Stopped meanwhile: answered by nothing.
            if asking2.now().remove(&id2).is_some() {
                reply(said);
            }
        });
        now.insert(id, task.abort_handle());
        true
    }
}

fn answer(id: &str, path: &str, said: Result<(String, ca_llm::Usage), String>) -> Value {
    let mut v = json!({"type": "inline_edited", "id": id, "path": path});
    match said {
        Ok((text, u)) => {
            v["text"] = json!(text);
            v["usage"] = json!({"prompt": u.prompt, "cached": u.cached, "completion": u.completion});
        }
        Err(e) => v["error"] = json!(e),
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ide_ext::rule;

    #[test]
    fn an_edit_in_place_is_answered_at_once_with_its_id_and_its_file() {
        assert_eq!((rule("inline_edit"), rule("inline_edit_stop")), (Some(Rule::Turn), Some(Rule::Turn)));
        let ok = answer("w1-3", "a.rs", Ok(("x\n".into(), ca_llm::Usage::default())));
        assert_eq!((&ok["id"], &ok["path"], &ok["text"]), (&json!("w1-3"), &json!("a.rs"), &json!("x\n")));
        let e = answer("w1-3", "a.rs", Err("no".into()));
        assert!(e["error"] == "no" && e.get("text").is_none());
    }
}

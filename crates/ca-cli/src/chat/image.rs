//! `/image`: the pictures that go with the next message typed at the prompt.

use ca_agent::pictures::{self, Picture};
use ca_agent::policy::Policy;
use ca_llm::Sight;
use ca_workspace::Workspace;

/// The pictures waiting for the next message, in the order added, and the model the person was last told takes none.
#[derive(Default)]
pub struct Waiting(Vec<Picture>, Option<String>);

/// A path as it is typed, pasted or dropped on a terminal: with quotes about it, or a backslash before each space.
fn forms(path: &str) -> Vec<String> {
    let mut all = vec![path.to_string()];
    for q in ['"', '\''] {
        if let Some(inside) = path.strip_prefix(q).and_then(|p| p.strip_suffix(q)) {
            all.push(inside.to_string());
        }
    }
    if path.contains("\\ ") {
        all.push(path.replace("\\ ", " "));
    }
    all
}

impl Waiting {
    /// `/image PATH`, `/image` or `/image clear`: what is said of it. None: the line is not this command's.
    pub fn command(&mut self, line: &str, ws: &Workspace, policy: &Policy, model: (&str, Sight)) -> Option<String> {
        let rest = line.strip_prefix("/image").filter(|r| r.is_empty() || r.starts_with(char::is_whitespace))?.trim();
        Some(match rest {
            "" if self.0.is_empty() => {
                "No picture waits. /image PATH adds one to your next message (png, jpeg, gif or webp).".into()
            }
            "" => format!("With your next message: {}. /image clear lets them go.", self.names()),
            "clear" => {
                self.0.clear();
                "No picture goes with your next message.".into()
            }
            path => match self.add(path, ws, policy) {
                Err(why) => why,
                Ok(()) if model.1 == Sight::Refused => {
                    self.1 = Some(model.0.to_string());
                    format!("Added {}. {}", self.names(), ca_agent::mention_extras::blind(model.0, &self.names()))
                }
                Ok(()) if model.1 == Sight::ListedNot => {
                    format!("With your next message: {}. {}", self.names(), ca_llm::pictures::doubted(model.0))
                }
                Ok(()) => format!("With your next message: {}.", self.names()),
            },
        })
    }

    fn add(&mut self, path: &str, ws: &Workspace, policy: &Policy) -> Result<(), String> {
        let there = |p: &String| ws.resolve(p).is_ok_and(|r| r.is_file());
        let path = forms(path).into_iter().find(there).unwrap_or_else(|| path.to_string());
        let Some(p) = pictures::at(&path, ws, policy)? else {
            return Err(if there(&path) {
                format!("{path} is not a png, jpeg, gif or webp picture. @{path} sends a text file's lines.")
            } else {
                format!("There is no file {path}.")
            });
        };
        if self.0.iter().any(|had| had.id == p.id) {
            return Ok(());
        }
        if self.0.len() >= pictures::MOST {
            return Err(format!("A message carries {} pictures at most.", pictures::MOST));
        }
        if self.0.iter().map(|p| p.size).sum::<u64>() + p.size > pictures::MOST_TOGETHER {
            return Err(format!("A message's pictures hold {} MB together at most.", pictures::MOST_TOGETHER >> 20));
        }
        self.0.push(p);
        Ok(())
    }

    fn names(&self) -> String {
        self.0.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")
    }

    /// What goes with the message sent now; none waits after it. What is said first, when the model chosen since they
    /// were added takes none.
    pub fn take(&mut self, (model, sees): (&str, Sight)) -> (ca_agent::Attached, Option<String>) {
        let told = self.1.take().is_some_and(|m| m == model);
        let said = (!sees.sent() && !self.0.is_empty() && !told)
            .then(|| ca_agent::mention_extras::blind(model, &self.names()));
        (pictures::attached(&std::mem::take(&mut self.0), sees, &[]), said)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ca_agent::Rules;
    use ca_agent::policy::Mode;

    #[test]
    fn pictures_wait_for_the_next_message_and_are_let_go() {
        let d = tempfile::tempdir().expect("temp");
        std::fs::write(d.path().join("my shot.png"), b"\x89PNG\r\n\x1a\nx").expect("write");
        std::fs::write(d.path().join("notes.txt"), "words").expect("write");
        let ws = Workspace::open(d.path(), &[]).expect("ws");
        let policy = Policy::new(Mode::Ask, Rules::default());
        let mut w = Waiting::default();
        let mut say = |line: &str, sees| w.command(line, &ws, &policy, ("m", sees));
        assert_eq!(say("/images", Sight::Unsaid), None);
        assert_eq!(say("/imagine", Sight::Unsaid), None);
        assert!(say("/image", Sight::Unsaid).expect("said").starts_with("No picture waits."));
        for path in ["my shot.png", "\"my shot.png\"", "'my shot.png'", "my\\ shot.png"] {
            assert_eq!(
                say(&format!("/image {path}"), Sight::Unsaid).as_deref(),
                Some("With your next message: my shot.png.")
            );
        }
        assert!(say("/image my shot.png", Sight::Refused).expect("said").contains("m cannot see images"));
        assert_eq!(
            say("/image my shot.png", Sight::ListedNot).as_deref(),
            Some(
                "With your next message: my shot.png. m's list says it does not see images. They are sent to find out."
            )
        );
        assert!(
            say("/image notes.txt", Sight::Unsaid).expect("said").contains("is not a png, jpeg, gif or webp picture")
        );
        assert_eq!(say("/image gone.png", Sight::Unsaid).as_deref(), Some("There is no file gone.png."));
        assert!(say("/image", Sight::Unsaid).expect("said").contains("my shot.png. /image clear"));
        assert_eq!(w.take(("m", Sight::Unsaid)).0.images.len(), 1);
        assert_eq!(w.take(("m", Sight::Unsaid)), (ca_agent::Attached::default(), None));
        w.command("/image my shot.png", &ws, &policy, ("m", Sight::Unsaid));
        w.command("/image clear", &ws, &policy, ("m", Sight::Unsaid));
        assert!(w.take(("m", Sight::Unsaid)).0.images.is_empty());
        // One whose list says no is sent them.
        w.command("/image my shot.png", &ws, &policy, ("m", Sight::ListedNot));
        assert_eq!(w.take(("m", Sight::ListedNot)).0.images.len(), 1);
        // Told once of a model that takes none: as it is added, or as it is sent to one chosen since.
        w.command("/image my shot.png", &ws, &policy, ("blind", Sight::Refused));
        assert_eq!(w.take(("blind", Sight::Refused)).1, None);
        w.command("/image my shot.png", &ws, &policy, ("m", Sight::Unsaid));
        let (sent, said) = w.take(("blind", Sight::Refused));
        assert!(sent.images.is_empty() && said.expect("said").contains("blind cannot see images"));
    }
}

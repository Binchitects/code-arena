//! A host the commands' proxy refused (`tools.sandboxHosts`), put to the person: may commands reach it for the rest of
//! this session? Asked after the command, which has ended with the refusal by then: nothing it runs waits for a person,
//! and what the model writes neither asks nor answers. Each host is asked about once. Where nobody can answer, and in
//! yolo, where nothing asks, it stays refused, and the result says how the person can list it.

use std::sync::{Arc, OnceLock};

use ca_tools::hosts::Hosts;
use ca_tools::{Kind, Output};
use serde_json::json;

use crate::policy::{Answer, Mode, Question, outside};
use crate::turn::Agent;

/// The question's name: no tool's, so no rule of the person's for one answers it.
pub const NAME: &str = "network_host";
/// Questions after one command at most: what goes to a hundred hosts is not asked about a hundred times.
const MOST: usize = 5;

impl Agent {
    /// Where the refusals stand before a call; `None` where commands are held to no list.
    pub(crate) fn hosts_refused(&self) -> Option<(Arc<Hosts>, u64)> {
        let hosts = self.ctx.sandbox.as_deref().filter(|s| s.network)?.hosts.clone()?;
        let mark = hosts.mark();
        Some((hosts, mark))
    }

    /// A call's result, once the person was asked about the hosts it was refused (`since`: where they stood before it).
    pub(crate) async fn ask_hosts(
        &mut self,
        since: Option<(Arc<Hosts>, u64)>,
        kind: Kind,
        tool: &str,
        mut o: Output,
    ) -> Output {
        let Some((hosts, mark)) = since.filter(|_| kind == Kind::Shell) else { return o };
        let refused = hosts.since(mark);
        if refused.is_empty() {
            return o;
        }
        let mut say = |line: String| {
            for text in std::iter::once(&mut o.text).chain(o.whole.as_mut()) {
                text.push('\n');
                text.push_str(&line);
            }
        };
        let turn = self.ctx.owner.turn();
        // Work that no turn owns ends at a no: it is left with the refusal.
        let asks = self.policy.mode() != Mode::Yolo
            && !matches!(self.ctx.owner, ca_tools::Owner::Apart(_))
            && self.approver.has_a_person();
        let ask = if asks { hosts.askable(&refused, turn) } else { vec![] };
        for host in ask.iter().take(MOST) {
            let withdrawn = OnceLock::new();
            // The terminal shows what comes after the question alone.
            let title =
                "Let commands reach this host? A command was refused it; a yes holds for the rest of this session.";
            let arguments = json!({});
            let q = Question {
                tool: NAME,
                subject: host,
                title,
                arguments: &arguments,
                always: None,
                risk: None,
                timeless: false,
                background: false,
                withdrawn: Some(&withdrawn),
                workspace: None,
            };
            let asking = Self::ask(self.hooks.clone(), self.approver.clone(), &q);
            tokio::pin!(asking);
            let answer = tokio::select! {
                a = &mut asking => a,
                () = tokio::time::sleep(outside::WAIT) => {
                    // Said before the asking is dropped, which closes its card with it.
                    let _ = withdrawn.set("Nobody answered: the host stays refused.".into());
                    None
                }
            };
            match answer {
                Some(Answer::Yes | Answer::Always) => {
                    hosts.answer(host, true);
                    say(format!(
                        "(Network: the person now lets commands reach {host}: run it again if it is still needed.)"
                    ));
                }
                Some(Answer::No) => {
                    hosts.answer(host, false);
                    say(format!("(Network: the person said no to {host}: go on without it.)"));
                }
                None => {
                    hosts.nobody(turn);
                    break;
                }
            }
        }
        // Those that run a command say their own.
        if !crate::policy::runs_its_subject(tool)
            && let Some(note) = hosts.note(&refused)
        {
            say(note);
        }
        o
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::sync::Mutex;

    use ca_tools::hosts::Rules;
    use ca_tools::sandbox::{Kind as Sort, Sandbox};

    use super::*;
    use crate::policy::Approver;
    use crate::turn::tests::agent;

    /// A person with an answer for every question, and what they were asked.
    struct Says(Option<Answer>, Mutex<Vec<(String, String)>>);

    #[async_trait::async_trait]
    impl Approver for Says {
        async fn ask(&self, q: &Question<'_>) -> Option<Answer> {
            assert!(q.always.is_none(), "one yes is for the session already");
            self.1.lock().expect("asked").push((q.tool.into(), q.subject.into()));
            self.0
        }
    }

    /// A sandbox held to one host, never run: its proxy is asked as a command of it would ask.
    fn held(asks: bool) -> (Arc<Sandbox>, impl Fn(&str) -> String) {
        let rules = Rules { hosts: ca_core::hosts::Hosts::parse(&["a.test"]).0, persons: vec![], asks };
        let hosts = Hosts::start(&Sort::SandboxExec, rules, std::path::Path::new("none")).expect("started");
        let s = Sandbox {
            kind: Sort::SandboxExec,
            network: true,
            hosts: Some(hosts),
            writable: vec![],
            read_only: vec![],
            hidden: vec![],
            engine: None,
        };
        let (_, args) = s.wrap("x", &[], std::path::Path::new("/"));
        let at = args.iter().find_map(|a| a.strip_prefix("HTTPS_PROXY=http://")).expect("its address").to_string();
        let ask = move |host: &str| {
            let mut c = std::net::TcpStream::connect(&at).expect("connects");
            c.write_all(format!("CONNECT {host} HTTP/1.1\r\n\r\n").as_bytes()).expect("asked");
            c.shutdown(std::net::Shutdown::Write).expect("said");
            let mut got = String::new();
            c.read_to_string(&mut got).expect("answered");
            got
        };
        (Arc::new(s), ask)
    }

    async fn after(mode: Mode, person: Option<Answer>, times: usize) -> (Vec<String>, Vec<(String, String)>) {
        let (_s, mut a, _d, _) = agent(vec![], mode).await;
        let says = Arc::new(Says(person, Mutex::default()));
        a.approver = says.clone();
        let (sandbox, ask) = held(true);
        a.ctx.sandbox = Some(sandbox);
        let mut results = vec![];
        for _ in 0..times {
            let before = a.hosts_refused();
            assert!(ask("b.test:443").starts_with("HTTP/1.1 403 "));
            results.push(a.ask_hosts(before, Kind::Shell, "run_code", Output::ok("ran")).await.text);
        }
        let asked = says.1.lock().expect("asked").clone();
        (results, asked)
    }

    #[tokio::test]
    async fn the_person_is_asked_once_about_a_refused_host_and_their_yes_holds() {
        let (got, asked) = after(Mode::Ask, Some(Answer::Yes), 1).await;
        assert_eq!(asked, [(NAME.to_string(), "b.test".to_string())]);
        assert!(got[0].contains("now lets commands reach b.test") && !got[0].contains("Refused"), "{got:?}");
        let (got, asked) = after(Mode::AutoEdit, Some(Answer::No), 2).await;
        assert_eq!(asked.len(), 1, "{asked:?}");
        assert!(got[0].contains("said no to b.test") && got[1].contains("Refused: b.test"), "{got:?}");
    }

    #[tokio::test]
    async fn where_nobody_answers_or_nothing_asks_the_host_stays_refused() {
        let (got, asked) = after(Mode::Ask, None, 2).await;
        assert_eq!(asked.len(), 1, "not again in the same turn");
        assert!(got.iter().all(|g| g.contains("Refused: b.test, not in tools.sandboxHosts")), "{got:?}");
        let (got, asked) = after(Mode::Yolo, Some(Answer::Yes), 1).await;
        assert!(asked.is_empty() && got[0].contains("Refused: b.test"), "{got:?}");
    }

    #[tokio::test]
    async fn an_administrators_list_and_a_call_that_ran_no_command_ask_nothing() {
        let (_s, mut a, _d, _) = agent(vec![], Mode::Ask).await;
        let says = Arc::new(Says(Some(Answer::Yes), Mutex::default()));
        a.approver = says.clone();
        assert!(a.hosts_refused().is_none(), "no sandbox");
        let (sandbox, ask) = held(false);
        a.ctx.sandbox = Some(sandbox);
        let before = a.hosts_refused();
        ask("b.test:443");
        assert_eq!(a.ask_hosts(before.clone(), Kind::Read, "read_file", Output::ok("read")).await.text, "read");
        let got = a.ask_hosts(before, Kind::Shell, "run_code", Output::ok("ran")).await.text;
        assert!(got.contains("Only an administrator"), "{got}");
        assert!(says.1.lock().expect("asked").is_empty());
    }
}

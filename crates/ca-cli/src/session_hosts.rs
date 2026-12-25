//! The hosts a session's commands may reach (`tools.sandboxHosts`), from the settings to the sandbox: what is said where
//! the list cannot be held to, and what of it a running session keeps when its settings change.

use std::sync::Arc;

use ca_settings::{Settings, schema};
use ca_tools::hosts::{Hosts, Rules, SETTING};
use ca_tools::sandbox::Sandbox;

use crate::session::Prepared;

/// The settings with the project's files read: a terminal's session and a `-p` run read the person's alone, and a
/// project's list, which only takes away, holds in them too.
pub fn whole(app: &crate::app::App, root: &std::path::Path) -> Settings {
    let s = &app.settings;
    if s.has(ca_settings::Layer::Project) || s.has(ca_settings::Layer::Workspace) {
        return s.clone();
    }
    s.again(&app.paths.settings_file(), Some(&root.join(".code-arena").join("settings.json")))
}

/// The list in force, if there is one, and what of it does not read.
fn rules(settings: &Settings) -> Option<(Rules, Vec<String>)> {
    let list = settings.strings(&schema::SANDBOX_HOSTS);
    if list.is_empty() {
        return None;
    }
    let (hosts, wrong) = ca_core::hosts::Hosts::parse(&list);
    let asks = settings.managed_lock(schema::SANDBOX_HOSTS.key).is_none();
    Some((Rules { hosts, persons: persons(settings), asks }, wrong))
}

/// The list as the person alone wrote it.
fn persons(settings: &Settings) -> Vec<String> {
    let all = settings.persons(&schema::SANDBOX_HOSTS);
    all.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect()
}

/// The person's list as it counts for a session that runs with `was`: with their file gone or not read (a comma too many,
/// saved while they edit it), they took nothing back.
fn said_now(now: &Settings, was: Option<Rules>) -> Vec<String> {
    let said = persons(now);
    match was {
        Some(was) if said.is_empty() && !now.has(ca_settings::Layer::User) => was.persons,
        _ => said,
    }
}

/// What is said, and whether it stops the session, where a list is set and there is no sandbox to hold commands to it
/// (`why`); `None` with no list. The person's own list stops it, since they would take it for kept; one that only a
/// project asks for does not, nor does any on Windows, where the setting has no effect and says so.
pub fn without(settings: &Settings, why: &str) -> Option<(bool, String)> {
    rules(settings)?;
    let why = why.trim_end_matches('.');
    if cfg!(windows) {
        let said = format!(
            "{SETTING} has no effect on Windows: {why}. Commands run as you and reach any host; the mode is what guards them."
        );
        return Some((false, said));
    }
    Some(if persons(settings).is_empty() {
        let said = format!(
            "This project limits the hosts commands may reach ({SETTING}), which only a sandbox can: {why}. Commands run as you, with no such limit."
        );
        (false, said)
    } else {
        (true, format!("{SETTING} limits the hosts commands may reach, which only a sandbox can: {why}"))
    })
}

/// The sandbox, held to the list where there is one and the network is not shut altogether, and what to tell the person
/// (the entries that do not read, which let nothing through). `Err` as [`without`] says it: where the person's own list
/// cannot be held to, no command runs as if it were; where a project's cannot, its commands get no network.
pub fn held_to(sandbox: Sandbox, settings: &Settings) -> Result<(Sandbox, Vec<String>), (bool, String)> {
    let Some((rules, wrong)) = rules(settings).filter(|_| sandbox.network) else { return Ok((sandbox, vec![])) };
    let mut said: Vec<String> =
        wrong.into_iter().map(|w| format!("{SETTING}: {w}. It lets nothing through.")).collect();
    let made = crate::own::path().ok_or("this program's own path is not known".to_string()).and_then(|me| {
        let held = sandbox.clone().reaching(Hosts::start(&sandbox.kind, rules, &me)?);
        Hosts::try_out(&held).map(|()| held)
    });
    match made {
        Ok(held) => Ok((held, said)),
        Err(why) if persons(settings).is_empty() => {
            said.push(format!(
                "This project limits the hosts commands may reach ({SETTING}), which cannot be done here ({why}): they get no network."
            ));
            Ok((Sandbox { network: false, ..sandbox }, said))
        }
        Err(why) => Err((true, format!("{SETTING} is set, and cannot be held to: {why}"))),
    }
}

/// What a session's commands reach now, to be held against what new settings let them.
pub struct Reach {
    pub network: bool,
    hosts: Option<Arc<Hosts>>,
}

impl Reach {
    /// `None` where they run in no sandbox.
    pub fn of(p: &Prepared) -> Option<Reach> {
        let s = p.agent.ctx.sandbox.as_deref()?;
        Some(Reach { network: s.network, hosts: s.hosts.clone() })
    }
}

/// The session's sandbox, made again from the settings `now`, goes on with the proxy it had (with what the person let
/// through since, and for the commands that run already), its list no wider than it was unless the person's own list
/// changed. Whether more was held back.
pub fn hold(p: &mut Prepared, now: &Settings, was: Option<Reach>) -> bool {
    let Some(old) = was.and_then(|w| w.hosts) else { return false };
    // With no network at all there is nothing to hold.
    let Some(s) = p.agent.ctx.sandbox.as_deref().filter(|s| s.network) else { return false };
    // As the sandbox was just made from it: with the project's file read, which `now` may be without (`whole`).
    let (next, held) = old.next(s.hosts.as_ref().and_then(|h| h.current()), &said_now(now, old.current()));
    let hosts = next.map(|r| {
        old.set(r);
        old
    });
    let s = Sandbox { hosts, ..s.clone() };
    crate::session::set_sandbox(p, Some(Arc::new(s)));
    held
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(person: &str, project: &str) -> Settings {
        let d = tempfile::tempdir().expect("temp");
        let (user, theirs) = (d.path().join("user.json"), d.path().join("project.json"));
        std::fs::write(&user, person).expect("written");
        std::fs::write(&theirs, project).expect("written");
        Settings::load(&user, Some(&theirs), ca_settings::Env::default())
    }

    #[test]
    fn a_list_that_nothing_can_hold_commands_to_stops_only_who_set_it() {
        let list = r#"{"tools.sandboxHosts": ["example.com"]}"#;
        assert_eq!(without(&settings("{}", "{}"), "no reason"), None);
        let (stops, said) = without(&settings(list, "{}"), "bubblewrap is not installed.").expect("said");
        assert!(stops != cfg!(windows) && said.contains("bubblewrap is not installed"), "{said}");
        let (stops, said) = without(&settings("{}", list), "bubblewrap is not installed").expect("said");
        assert!(!stops && said.contains("Commands run as you"), "{said}");
    }

    #[test]
    fn a_settings_file_that_no_longer_reads_does_not_take_the_persons_list_away() {
        let list = r#"{"tools.sandboxHosts": ["example.com"]}"#;
        let was = || Some(rules(&settings(list, "{}")).expect("a list").0);
        assert_eq!(said_now(&settings(r#"{"tools.sandboxHosts": ["example.com" "#, "{}"), was()), ["example.com"]);
        // Taken away by the person, in a file that reads: gone.
        assert!(said_now(&settings("{}", "{}"), was()).is_empty());
        assert_eq!(said_now(&settings(r#"{"tools.sandboxHosts": ["b.test"]}"#, "{}"), was()), ["b.test"]);
    }

    #[test]
    fn a_list_whose_entries_do_not_read_is_a_list_still() {
        let (rules, wrong) = rules(&settings(r#"{"tools.sandboxHosts": ["*", "https://example.com/a"]}"#, "{}"))
            .expect("it is no less a list");
        assert_eq!(wrong.len(), 2, "{wrong:?}");
        assert!(rules.hosts.is_empty() && rules.asks);
    }
}

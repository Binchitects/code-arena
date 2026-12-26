//! Pairing from the phone's side: the code read, the sheet that asks, `phone_pair`, the six digits, and what is kept
//! (`Folder::paired`): the computers' keys' hashes, names and addresses, and no secret. Nothing is kept before the
//! computer said that its person pressed Allow.

use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::watch;

use crate::line::{self, As};
use crate::wire::code::{ADDRESSES, Code, CodeError};
use crate::wire::{keys, texts};
use crate::{Core, list, page, sheet, words};

/// The phone's two public keys as the shell made them.
#[derive(Clone)]
pub(crate) struct Keys {
    pub who: Vec<u8>,
    /// None: the phone has no screen lock.
    pub yes: Option<Vec<u8>>,
    /// The phone's id, made of "who".
    pub id: String,
}

/// `paired.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Paired {
    /// The id of the one whose rows are shown.
    pub shown: Option<String>,
    pub computers: Vec<Computer>,
    /// Computers that were taken off and whose rows, threads and words are not all off the disk yet: written with their
    /// going, so that a phone killed in the middle goes on with it at the next start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forgets: Vec<String>,
}

/// A computer this phone is paired with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Computer {
    /// The SHA-256 of its public key, in hex digits: the line goes on with no other key.
    pub id: String,
    pub name: String,
    pub port: u16,
    /// In the order they are tried.
    pub addresses: Vec<IpAddr>,
    /// When the phone was paired, and when the computer answered last, by the phone's clock.
    pub added: i64,
    #[serde(default)]
    pub seen: Option<i64>,
    /// Where a code read later says that it is, its port and its addresses: tried before the others, and taken in
    /// their place only once the computer itself answered there. A code proves nothing of who made it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub said: Option<(u16, Vec<IpAddr>)>,
}

impl Paired {
    pub fn shown(&self) -> Option<&Computer> {
        self.computers.iter().find(|c| Some(&c.id) == self.shown.as_ref())
    }

    fn read(file: &Path) -> Paired {
        let read = std::fs::read(file).ok().and_then(|b| serde_json::from_slice::<Paired>(&b).ok());
        let mut paired = read.unwrap_or_default();
        paired.computers.retain(|c| c.pin().is_some());
        if paired.shown().is_none() {
            paired.shown = paired.computers.first().map(|c| c.id.clone());
        }
        paired
    }
}

impl Computer {
    /// Its key's SHA-256; none: the file holds something else.
    pub fn pin(&self) -> Option<[u8; 32]> {
        let digits = self.id.as_bytes();
        if digits.len() != 64 || !digits.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        let mut out = [0; 32];
        for (byte, two) in out.iter_mut().zip(self.id.as_bytes().chunks(2)) {
            *byte = u8::from_str_radix(std::str::from_utf8(two).ok()?, 16).ok()?;
        }
        Some(out)
    }

    /// What the computer says of itself in its welcome: its present addresses first, the one that worked before them
    /// all, and after them those it had, as many as a code holds: one of them may be the VPN's.
    pub fn learns(&mut self, welcome: &Value, worked: IpAddr, now: i64) {
        let present = welcome["addresses"].as_array().into_iter().flatten();
        let present: Vec<IpAddr> = present.filter_map(|a| a.as_str()?.parse().ok()).collect();
        let mut all = vec![worked];
        all.extend(present);
        self.addresses_now(all);
        if let Some(port) = welcome["port"].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p != 0) {
            self.port = port;
        }
        if let Some(name) = welcome["name"].as_str().filter(|n| !n.is_empty()) {
            self.name = name.to_string();
        }
        self.seen = Some(now);
    }

    fn addresses_now(&mut self, first: Vec<IpAddr>) {
        let before = std::mem::take(&mut self.addresses);
        for a in first.into_iter().chain(before) {
            if self.addresses.len() < ADDRESSES && !self.addresses.contains(&a) {
                self.addresses.push(a);
            }
        }
    }
}

pub(crate) fn id_of(computer: &[u8; 32]) -> String {
    computer.iter().map(|b| format!("{b:02x}")).collect()
}

/// The computers this phone is paired with are read once, before the first look at them.
pub(crate) fn known(core: &Core) {
    // A few hundred bytes on the phone's own storage: no thread is made for them.
    core.line.held().paired.get_or_insert_with(|| Paired::read(&core.folder.paired()));
}

/// Writes them as they are now. False: the phone's storage did not take it.
pub(crate) async fn save(core: &Arc<Core>) -> bool {
    let _one = core.line.saving.lock().await;
    let Some(paired) = core.line.held().paired.clone() else { return true };
    let file = core.folder.paired();
    let wrote = tokio::task::spawn_blocking(move || {
        let bytes = serde_json::to_vec_pretty(&paired).map_err(std::io::Error::other)?;
        ca_core::durable::write_private(&file, &bytes)
    });
    wrote.await.is_ok_and(|w| w.is_ok())
}

/// The phone's two public keys as the shell made them (`shell_keys`): what `phone_pair` gives the computer, what the
/// phone's id and the six digits are made of. Kept in memory alone: the shell says them at every start. Without the
/// key "yes" (no screen lock) nobody is paired, and the person is told why.
pub async fn keys(core: &Arc<Core>, m: &Value) {
    let key = |k: &str| {
        let spki = STANDARD.decode(m[k].as_str()?).ok()?;
        keys::point(&spki).is_ok().then_some(spki)
    };
    let Some(who) = key("who") else { return };
    let id = keys::phone_id(&who);
    core.line.held().keys = Some(Keys { who, yes: key("yes"), id });
    line::begin(core);
}

fn failed(core: &Core, text: &str) {
    core.calls.shell(&json!({"type": "show_pairing", "state": "failed", "text": text}));
}

/// A code was read or pasted (`shell_code`): the person is asked, or a paired computer's new addresses are taken.
pub async fn code(core: &Arc<Core>, m: &Value) {
    known(core);
    let code = match Code::read(m["text"].as_str().unwrap_or("")) {
        Ok(code) => code,
        Err(CodeError::NotOurs) => return failed(core, words::line::NOT_OURS),
        Err(CodeError::Newer) => return failed(core, words::line::NEWER_CODE),
        Err(CodeError::Broken | CodeError::Nothing) => return failed(core, words::line::BROKEN_CODE),
    };
    let name = words::line::named(&code.name);
    if code.secret.is_none() {
        return again(core, code, &name).await;
    }
    let ready = core.line.held().keys.as_ref().map(|k| k.yes.is_some());
    match ready {
        None => return failed(core, words::line::NO_KEYS),
        Some(false) => return failed(core, words::line::NO_LOCK),
        Some(true) => {}
    }
    let number = sheet::number();
    core.line.held().open = Some((number, sheet::Open::Pair(Box::new(code))));
    core.calls.shell(&json!({
        "type": "show_sheet", "sheet": number, "kind": "pair", "title": words::line::pair_title(&name),
        "rows": [{"text": words::line::PAIR_WHAT}, {"text": words::line::PAIR_HOW}], "allow": true,
    }));
}

/// The code of a computer that is paired already, with its present addresses.
async fn again(core: &Arc<Core>, code: Code, name: &str) {
    let id = id_of(&code.computer);
    let there = {
        let mut state = core.line.held();
        let paired = state.paired.get_or_insert_default();
        let found = paired.computers.iter_mut().find(|c| c.id == id);
        found.map(|c| c.said = Some((code.port, code.addresses)))
    };
    if there.is_none() {
        return failed(core, &words::line::not_paired_yet(name));
    }
    if !line::show(core, &id).await {
        return;
    }
    // The rows shown are those of the computer the line goes to.
    list::show(core, &id).await;
    let kept = save(core).await;
    let text = if kept { words::line::addresses(name) } else { words::NOT_KEPT.into() };
    core.calls.shell(&json!({"type": "show_pairing", "state": "paired", "computer": name, "text": text}));
    line::anew(core);
}

/// The person pressed Allow on pairing's sheet: the computer is dialled. A pairing before it ends.
pub(crate) fn begin(core: &Arc<Core>, code: Code) {
    let (Some(secret), Some(own)) = (code.secret, core.line.held().keys.clone()) else { return };
    let (stop, stopped) = watch::channel(());
    core.line.held().pairing = Some(stop);
    let own_core = core.clone();
    core.run(async move { paired(&own_core, code, secret, own, stopped).await });
}

/// The person closed the six digits (`shell_pairing_end`): the pairing under way ends, and its line with it.
pub(crate) fn end(core: &Core) {
    core.line.held().pairing = None;
}

/// `stopped`: another code was read, the person closed the digits, or everything was taken off this phone. Once the
/// computer is among those of this phone it is gone through with.
async fn paired(core: &Arc<Core>, code: Code, secret: [u8; 16], own: Keys, stopped: watch::Receiver<()>) {
    let name = words::line::named(&code.name);
    let yes = own.yes.as_deref().unwrap_or_default();
    let digits = texts::spaced(&texts::digits(&code.computer, &secret, &own.who, yes));
    // Its other end is dropped under the line's lock, and it is looked at and told under it: once the pairing was ended
    // nothing of it is said, which would bring the screen back that the person closed.
    let over = || stopped.has_changed().is_err();
    let show = |state: &str, digits: Option<&str>, text: &str| {
        let _held = core.line.held();
        if !over() {
            core.calls.shell(
                &json!({"type": "show_pairing", "state": state, "digits": digits, "computer": name, "text": text}),
            );
        }
    };
    show("dialling", Some(&digits), &words::line::dialling(&name));
    let asks = || show("waits", Some(&digits), &words::line::compare(&name));
    let mut ended = stopped.clone();
    let entered = tokio::select! {
        biased;
        _ = ended.changed() => return,
        entered = line::enter(core, code.computer, &code.addresses, code.port, As::New(&own, &secret), asks) => entered,
    };
    let (given, worked) = match entered {
        Ok(in_) => in_,
        Err(e) => return show("failed", None, &words::line::not_paired(&e, &name)),
    };
    // What is left of a computer taken off before goes first: it may be this one.
    finish(core).await;
    let (id, now) = (id_of(&code.computer), core.clock.now());
    let mut computer = Computer {
        id: id.clone(),
        name: code.name,
        port: code.port,
        addresses: code.addresses,
        added: now,
        seen: None,
        said: None,
    };
    computer.learns(&given.welcome, worked, now);
    let name = words::line::named(&computer.name);
    {
        let mut state = core.line.held();
        // Looked at under the lock too: after "everything" no computer comes back.
        if over() {
            return;
        }
        let paired = state.paired.get_or_insert_default();
        paired.computers.retain(|c| c.id != id);
        paired.computers.push(computer);
        paired.shown = Some(id.clone());
    }
    let kept = save(core).await;
    list::show(core, &id).await;
    let text = if kept { words::line::paired(&name) } else { words::NOT_KEPT.into() };
    core.calls.shell(&json!({"type": "show_pairing", "state": "paired", "computer": name, "text": text}));
    page::settings(core).await;
    core.line.held().given = Some(given);
    line::anew(core);
}

/// A computer taken off this phone, or all of them (`shell_forget`): its line ends and nothing of it is kept.
pub async fn forget(core: &Arc<Core>, id: Option<&str>) {
    off(core, id, None).await;
}

/// `added`: only the pairing of that time. False: it is not there, and nothing was done.
async fn off(core: &Arc<Core>, id: Option<&str>, added: Option<i64>) -> bool {
    known(core);
    {
        let mut state = core.line.held();
        let all = state.paired.as_ref().map(|p| p.computers.as_slice()).unwrap_or_default();
        if added.is_some_and(|added| !all.iter().any(|c| id == Some(&c.id) && c.added == added)) {
            return false;
        }
        let shown = state.shown_id();
        if id.is_none() {
            state.pairing = None;
            state.open.take_if(|(_, open)| matches!(open, sheet::Open::Pair(_)));
            state.given = None;
        }
        let paired = state.paired.get_or_insert_default();
        let (gone, stay): (Vec<Computer>, _) =
            std::mem::take(&mut paired.computers).into_iter().partition(|c| id.is_none_or(|i| i == c.id));
        paired.computers = stay;
        if paired.shown().is_none() {
            paired.shown = paired.computers.first().map(|c| c.id.clone());
        }
        paired.forgets.extend(gone.into_iter().map(|c| c.id));
        if state.shown_id() != shown {
            // How the one before stood says nothing of the one that is shown now.
            state.stands = line::Stands::Unknown;
        }
    }
    sheet::forget(core, id);
    line::let_go(core, id);
    if !save(core).await {
        core.note(&Value::Null, words::NOT_KEPT);
    }
    line::anew(core);
    finish(core).await;
    // The list shows the one the line goes to from now on, not one of its own choosing.
    if let Some(id) = line::shown(core) {
        list::show(core, &id).await;
    }
    page::state(core);
    page::settings(core).await;
    true
}

/// The computer itself said that this phone is removed there: on a line that was signed in to (`phone_bye`), or, to a
/// phone that was away then, as the answer to its proof. Both are said under the paired computer's own certificate.
/// Everything kept of it goes, as if the person had taken it off here, and it is said. No other refusal and no line that
/// broke comes here: anybody can cut a line.
///
/// `added`: the pairing that was refused; one made since stays. A phone killed before the first of this is written
/// hears it again at its next start, and one killed after it goes on with it ([`finish`]).
pub(crate) async fn removed(core: &Arc<Core>, id: &str, added: Option<i64>) {
    let name = core.line.held().name_of(id);
    if !off(core, Some(id), added).await {
        return;
    }
    let text = words::line::removed(&name);
    {
        let mut state = core.line.held();
        if !state.page {
            // Nobody is there yet to read why the chats are gone.
            state.removed = Some(text);
            return;
        }
    }
    core.note(&Value::Null, &text);
}

/// What was kept of the computers that were taken off goes, off the screen and off the disk. Each is done with once the
/// disk has nothing of it: until then `paired.json` names it, and it is gone on with at the next start.
pub(crate) async fn finish(core: &Arc<Core>) {
    known(core);
    let gone = core.line.held().paired.as_ref().map(|p| p.forgets.clone()).unwrap_or_default();
    if gone.is_empty() {
        return;
    }
    // What a line still tells would be kept after it was forgotten: first the line ends, and who writes down what it
    // told.
    line::over(core, &gone.iter().map(String::as_str).collect::<Vec<_>>()).await;
    let mut done = Vec::new();
    for id in gone {
        list::forget(core, Some(&id)).await;
        // Once more, when nothing is under way any more: whether it is gone is known by this one.
        if core.keep.forget(Some(&id)).await.is_ok() {
            done.push(id);
        }
    }
    if let Some(paired) = core.line.held().paired.as_mut() {
        paired.forgets.retain(|id| !done.contains(id));
    }
    save(core).await;
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn computer(addresses: &[&str]) -> Computer {
        Computer {
            id: "0f".repeat(32),
            name: "SHOP-PC".into(),
            port: 47931,
            addresses: addresses.iter().map(|a| a.parse().unwrap()).collect(),
            added: 1,
            seen: None,
            said: None,
        }
    }

    #[test]
    fn the_address_that_worked_is_first_then_the_present_ones_and_the_old_ones_stay_behind_them() {
        let mut c = computer(&["192.168.1.20", "100.64.0.7"]);
        let welcome = json!({"addresses": ["192.168.1.33", "no address", "fd00::1"], "port": 5, "name": "SHOP"});
        c.learns(&welcome, "100.64.0.7".parse().unwrap(), 9);
        let now: Vec<String> = c.addresses.iter().map(ToString::to_string).collect();
        assert_eq!(now, ["100.64.0.7", "192.168.1.33", "fd00::1", "192.168.1.20"]);
        assert_eq!((c.port, c.name.as_str(), c.seen), (5, "SHOP", Some(9)));
        let many: Vec<String> = (0..12).map(|n| format!("10.0.0.{n}")).collect();
        c.learns(&json!({"addresses": many, "port": 70000}), "100.64.0.7".parse().unwrap(), 10);
        assert_eq!((c.addresses.len(), c.port), (ADDRESSES, 5));
    }

    #[test]
    fn a_file_that_holds_something_else_pairs_nobody() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("paired.json");
        assert_eq!(Paired::read(&file), Paired::default());
        std::fs::write(&file, "{\"computers\": 7}").unwrap();
        assert_eq!(Paired::read(&file), Paired::default());
        let bad = Computer { id: "zz".repeat(32), ..computer(&["10.0.0.1"]) };
        let all =
            Paired { shown: Some(bad.id.clone()), computers: vec![bad, computer(&["10.0.0.1"])], forgets: vec![] };
        std::fs::write(&file, serde_json::to_vec(&all).unwrap()).unwrap();
        let read = Paired::read(&file);
        assert_eq!((read.computers.len(), read.shown().unwrap().pin()), (1, Some([15; 32])));
    }
}

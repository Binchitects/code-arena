//! What is said of Arena: its sign-in, its chats, an answer. Made from the kinds of the errors and never from their
//! texts: those name commands of the program for a computer.

use ca_arena::ArenaError;
use ca_llm::LlmError;
use ca_net::NetError;

use crate::No;
use crate::arena::NoPlace;
use crate::arena::chats::ChatError;

pub const NO_CERTIFICATES: &str =
    "This phone's certificates could not be read. Only an Arena with a certificate of its own can be reached.";

// ---- signing in ----

pub const NO_ADDRESS: &str = "That is not an address of an Arena. It looks like llm.example.";
pub const PLAIN: &str = "Only an Arena on https is taken: over http everybody on the network could read your key.";
pub const NO_NAME: &str = "Give Arena's name, not a number: its certificate is made out to the name. The number goes under Connection, IP address.";
pub const BAD_NETWORK_ADDRESS: &str = "That is not an IP address. It looks like 192.168.1.20.";
pub const BAD_BUDGET: &str = "The limit is dollars a month, more than none.";
pub const NO_PASSWORD: &str = "Give your user name and your password.";
pub const NO_KEY: &str = "That is not a key of Arena's: it is one word without a blank.";
pub const NOBODY_SIGNS_IN: &str = "Begin signing in again.";
pub const TOO_LATE: &str = "That took too long. Begin signing in again.";
pub const CODE: &str = "Give the code of your authenticator app, or a recovery code.";
pub const WRONG_CODE: &str = "That code is not right. Give the one that is shown now.";
pub const WRONG_PASSWORD: &str = "The user name or the password is not right.";
pub const LOCKED_OUT: &str = "Too many wrong tries: Arena has locked this account for a while.";
pub const BANNED: &str = "Too many tries from this network. Arena takes none for a while.";
pub const DISABLED: &str = "Arena does not let this account in. Ask an admin of it.";
pub const DIRECTORY_AWAY: &str = "Arena cannot check passwords now. Try again later, or paste a key made in Arena.";
pub const PAGE_FIRST: &str = "Arena refused. Sign in on its web page once, for what it asks there, then here.";
pub const NOT_AN_ARENA: &str = "What answers there is not an Arena that signs people in with a password.";
pub const SENDS_ON: &str =
    "That address sends on to another one, and your key is not sent after it. Give the address it sends to.";
pub const KEYS_OFF: &str = "Arena's admins have turned API keys off for this account.";
pub const TOO_MANY_KEYS: &str =
    "Arena makes no more keys for this account now. Delete one there under Your account, API keys, or wait an hour.";
pub const KEY_UNKNOWN: &str = "Arena does not know this key. Copy it once more, or make another one there.";
pub const KEY_MAY_NOT: &str = "This key may not use Code Arena's chats. Ask an admin of Arena.";
pub const KEYSTORE: &str = "This phone's keystore did not close the key, so nothing of it was kept.";
pub const SET_A_LIMIT: &str =
    "Signed in. This key has the limits it was given in Arena: set a monthly one there if it has none.";
pub const NO_GATEWAY: &str =
    "Signed in. Arena's gateway does not answer yet: chats can be read, and no answer comes before it does.";
pub const SIGNED_OUT: &str = "Signed out. Arena has taken this phone's key back.";

// ---- a certificate ----

pub const UNKNOWN_CA: &str = "Nobody on this phone knows the CA of this Arena's certificate. Nothing was sent. Trust it only if this number is the same as the one of the CA your Arena uses.";
pub const NOT_TRUSTED: &str = "Nothing was sent to that Arena.";
pub const OTHER_NAME: &str = "The certificate that answers there is made out to another name. Nothing was sent. Check the name and the IP address.";
pub const EXPIRED: &str = "The certificate that answers there is not valid at this time. Nothing was sent. Check this phone's clock, or tell an admin of Arena.";
pub const NO_CA_SHOWN: &str = "Nobody on this phone knows who made the certificate that answers there, and it does not say. Nothing was sent. Open Connection and add its certificate, or pair a computer that uses this Arena.";

pub const UNKNOWN_OWN: &str = "This Arena made its certificate itself, and nobody on this phone knows it. Nothing was sent. Trust it only if this number is the same as the one on the computer where it was made.";
pub const NO_SERVER_NAME: &str = "The certificate that answers there has no name of a server in it, so it cannot be checked. Nothing was sent. Make it anew for both of Arena's names: the guide says how, under \"Trying it in your own network\".";
pub const HOLDS_A_KEY: &str = "There is a private key in that file. It was not read any further and nothing of it was kept. Choose the certificate alone, often a .crt or .pem file.";
pub const NO_CERTIFICATE: &str = "There is no certificate in it. Choose a .crt, .pem, .cer or .der file.";
pub const SEVERAL_CERTIFICATES: &str =
    "There are several certificates in it. Choose the file of the one that Arena's own was made with.";
pub const CERTIFICATE_TOO_LARGE: &str = "That is too large for a certificate.";
pub const NOT_VALID_TODAY: &str = "It is not valid today. Check this phone's clock.";
pub const ADD_IT_AGAIN: &str = "That certificate is not here any more. Add it once more under Connection.";
pub const KEPT_UNTRIED: &str = "Kept, and not tried.";

pub fn counts_for(name: &str, gateway: &str) -> String {
    format!("It counts for {} alone: for no other server, no web page and no other app.", both(name, gateway))
}

pub fn for_neither(name: &str, gateway: &str) -> String {
    format!(
        "It is not for {}. Arena would be refused with it. Check the name, or choose another one.",
        both(name, gateway)
    )
}

/// The gateway's name is not in it.
pub fn not_for_answers(gateway: &str) -> String {
    format!("It is not for {gateway}, where the answers come from.")
}

pub fn not_for_name(name: &str) -> String {
    format!("It is not for {name}, where this phone signs in.")
}

/// It is marked as a CA, has no name of a server in it, and calls itself as Arena does: made by hand, most likely.
pub fn names_no_server(name: &str, gateway: &str) -> String {
    format!(
        "It has no name of a server in it. As Arena's own certificate it would be refused: make it anew for {}, as the guide says. As the CA that made Arena's it is right.",
        both(name, gateway)
    )
}

fn both(name: &str, gateway: &str) -> String {
    if name == gateway { name.into() } else { format!("{name} and {gateway}") }
}

/// The certificate a computer brought is wanted back, and it is not there to say it.
pub fn computer_silent(name: Option<&str>) -> String {
    format!("{} does not answer now, so its certificate cannot be had.", name.unwrap_or("The computer"))
}

// ---- the way there, tried out ----

fn at(host: &str, address: Option<std::net::IpAddr>) -> String {
    address.map_or(host.to_string(), |a| format!("{host} at {a}"))
}

pub fn answers_at(host: &str, address: Option<std::net::IpAddr>) -> String {
    match address {
        Some(a) => format!("{host} answers at {a}, and its certificate is right."),
        None => format!("{host} answers, and its certificate is right."),
    }
}

pub fn name_leads_nowhere(host: &str) -> String {
    format!("This phone does not find {host}. In your own network, write its IP address under Connection.")
}

pub fn silent_at(host: &str, address: Option<std::net::IpAddr>, port: u16) -> String {
    format!(
        "Nobody answers for {}, port {port}. Is the phone in the same network, and does the server run there?",
        at(host, address)
    )
}

pub fn no_https_at(host: &str) -> String {
    format!("What answers for {host} is not a server with https.")
}

pub fn certificate_of_another(host: &str) -> String {
    format!(
        "The certificate that answers there is not made out to {host}. Nothing was sent. Check the name and the IP address."
    )
}

pub fn nobody_knows_it(host: &str) -> String {
    format!(
        "Nobody on this phone knows the certificate that answers for {host}. Nothing was sent. Open Connection and add it, or the CA it was made with."
    )
}

pub fn another_answers(host: &str) -> String {
    format!(
        "Another certificate answers for {host} than the one under Connection. Nothing was sent. Add the right one there."
    )
}

// ---- signing out ----

/// The key could not be taken back; it is off this phone all the same.
pub fn not_revoked(name: Option<&str>) -> String {
    match name {
        Some(name) => format!(
            "The key is off this phone, but Arena could not be told. Delete it there under Your account, API keys: \"{name}\"."
        ),
        None => "The key is off this phone, but Arena could not be told. Delete it there under Your account, API keys."
            .into(),
    }
}

/// A key the person has for more than this phone.
pub const NOT_OWN: &str = "The key is off this phone. It is your main key, which stays as it is: replace it in Arena under Your account, API keys.";

/// A key was made and could not be kept, and Arena could not be told either.
pub fn left_over(name: &str) -> String {
    format!(
        "The key could not be kept. One is left in Arena: delete it there under Your account, API keys: \"{name}\"."
    )
}

pub fn no_place(e: NoPlace) -> &'static str {
    match e {
        NoPlace::NoAddress => NO_ADDRESS,
        NoPlace::Plain => PLAIN,
        NoPlace::NoName => NO_NAME,
    }
}

/// The line at the top while Arena alone does not answer.
pub fn away(since: i64, now: i64) -> String {
    format!("Arena is away since {}.", super::line::at(since, now))
}

/// Why signing in with a password did not go on. `code`: at the second factor.
pub fn signin(e: &ArenaError, code: bool) -> &'static str {
    let ArenaError::Status { status, code: word, .. } = e else { return arena(e) };
    match (status, word.as_deref()) {
        (_, Some("invalid")) if code => WRONG_CODE,
        (_, Some("invalid")) => WRONG_PASSWORD,
        (423, _) | (_, Some("locked")) => LOCKED_OUT,
        (_, Some("too_many" | "too_many_keys")) => TOO_MANY_KEYS,
        (429, _) => BANNED,
        (_, Some("disabled" | "not_allowed")) => DISABLED,
        (_, Some("api_off")) => KEYS_OFF,
        (_, Some("expired" | "signin")) => NOBODY_SIGNS_IN,
        (403, _) => PAGE_FIRST,
        (300..=399, _) => SENDS_ON,
        (503, _) => DIRECTORY_AWAY,
        (404 | 405 | 200..=299, _) => NOT_AN_ARENA,
        _ => arena(e),
    }
}

/// Why a pasted key was not taken.
pub fn pasted(e: &ArenaError) -> &'static str {
    match e {
        ArenaError::Key(_) => KEY_UNKNOWN,
        ArenaError::Refused(_) => KEY_MAY_NOT,
        ArenaError::Status { status: 404 | 405, .. } | ArenaError::Parse { .. } => TOO_OLD,
        ArenaError::Status { status: 300..=399, .. } => SENDS_ON,
        e => arena(e),
    }
}

// ---- its chats ----

pub const NOT_SIGNED_IN: &str = "This phone is not signed in to Arena.";
/// After the computer's trouble, in the line at the top.
pub const THROUGH_ARENA: &str = "Chats go through Arena.";
pub const NEITHER: &str = "Arena does not answer either.";
pub const KEY_REFUSED: &str = "Arena does not take this phone's key any more. Sign in again.";
pub const KEY_GONE: &str = "This phone's keystore has lost what opens the Arena key. Sign in again.";
pub const NO_KEYSTORE: &str = "This phone's keystore did not answer. Try again.";
pub const LOCKED: &str = "The app is locked.";
pub const MAY_NOT: &str = "Arena does not allow this for your account.";
pub const GONE: &str = "This chat is not in Arena any more: it was deleted.";
pub const NO_CHAT: &str = "There is no such chat in Arena.";
pub const TOO_OLD: &str = "This Arena does not have what the app needs. Ask an admin to update it.";
pub const FULL: &str = "Arena is asked too often now. Try again in a minute.";
pub const TROUBLE: &str = "Arena has a fault now. Try again later.";
pub const UNREADABLE: &str = "What Arena answered could not be read.";
pub const NO_NAME_FOUND: &str = "This phone does not find Arena's name. Is it on the right network? A private Arena may need its IP address, under Connection.";
pub const AWAY: &str = "Arena does not answer.";
pub const CERTIFICATE: &str = "The certificate that answers under Arena's name is not one this phone trusts. Nothing was sent. Sign in again to look at it.";
pub const ON_THE_WEB: &str = "This chat is being answered on Arena's page.";
/// Who works in a chat when nobody says a name.
pub const A_COMPUTER: &str = "A computer";

pub fn held(by: &str) -> String {
    format!("{by} works in this chat.")
}

pub fn net(e: &NetError) -> &'static str {
    match e {
        NetError::Certificate { .. } => CERTIFICATE,
        NetError::Resolve { .. } => NO_NAME_FOUND,
        NetError::CaFile { .. } | NetError::Other(_) => UNREADABLE,
        NetError::Timeout { .. } | NetError::Connect { .. } => AWAY,
    }
}

pub fn arena(e: &ArenaError) -> &'static str {
    match e {
        ArenaError::Net(e) => net(e),
        ArenaError::Key(_) => KEY_REFUSED,
        ArenaError::Refused(_) => MAY_NOT,
        ArenaError::Status { code: Some(c), .. } if c == "gone" => GONE,
        ArenaError::Status { status: 404 | 405, .. } => TOO_OLD,
        ArenaError::Status { status: 429, .. } => FULL,
        ArenaError::Status { status: 300..=399, .. } => SENDS_ON,
        ArenaError::Status { .. } => TROUBLE,
        ArenaError::Parse { .. } => UNREADABLE,
    }
}

pub fn keystore(e: No) -> &'static str {
    match e {
        No::Gone => KEY_GONE,
        No::Person | No::Fault | No::Late => NO_KEYSTORE,
    }
}

pub fn chat(e: &ChatError) -> &'static str {
    match e {
        ChatError::NotSignedIn => NOT_SIGNED_IN,
        ChatError::Arena(e) => arena(e),
        ChatError::Keystore(e) => keystore(*e),
        ChatError::Locked => LOCKED,
        ChatError::OnTheWeb => ON_THE_WEB,
        ChatError::NotYet => super::NOT_YET,
    }
}

// ---- a message and its answer ----

pub const EMPTY: &str = "There are no words to send.";
pub const TOO_MANY_WAIT: &str = "A hundred messages wait here already.";
pub const NOT_SENT: &str = "This was not sent. Nothing is sent by itself.";
pub const MAYBE_SENT: &str = "Arena did not answer, so nobody knows whether it has this. Sent again, it is there once.";
pub const SOMEBODY_WRITES: &str = "Somebody else writes in this chat now. Read it, then send again.";
pub const CUT: &str = "The answer was cut off.";
pub const NOT_ANSWERED: &str = "The question is in the chat and has no answer.";
pub const NO_WORDS: &str = "The model gave no words.";
pub const BESIDE: &str = "The answer is on this phone and not in Arena: somebody wrote in the chat before it came.";
pub const NOT_ADDED: &str = "The answer is on this phone and not in Arena yet. It is added as soon as Arena takes it.";
pub const PART_NOT_ADDED: &str =
    "The part of the answer that came is on this phone and not in Arena. Keep it, or ask again.";
pub const NO_CREDIT: &str = "Your credit in Arena is used up. Ask an admin to raise it.";
pub const NO_BUDGET: &str = "The monthly limit of this phone's key is used up. Raise it in Arena under Your account, API keys, or go on next month.";
pub const TOO_MANY: &str = "This phone's key has asked as often as it may in a minute. Ask again in a minute.";
pub const TOO_LONG: &str = "This chat is too long for its model. Go on with it on the computer, or begin a new one.";
pub const NO_MODEL: &str = "Arena does not offer this model to you any more. Choose another one.";
pub const NOTHING_SAID: &str = "Arena's gateway refused this message.";
pub const STALLED: &str = "The model went silent, and its answer was given up.";
pub const GATEWAY_AWAY: &str = "Arena's gateway does not answer.";
pub const NOTHING_TO_ASK: &str = "There is nothing here to ask again.";
pub const NOTHING_TO_KEEP: &str = "There is no part of an answer here to keep.";
pub const WAITS_NO_MORE: &str = "That message does not wait any more.";
/// The lasting notice while an answer comes: no words of anybody's.
pub const NOTICE: &str = "An answer comes from Arena";

/// Why the gateway gave no answer. Its own words are read here for what kind of refusal it is, as it has one number for
/// several, and never shown.
pub fn answer(e: &LlmError) -> &'static str {
    match e {
        LlmError::Net(e) => match e {
            NetError::Timeout { .. } | NetError::Connect { .. } => GATEWAY_AWAY,
            e => net(e),
        },
        LlmError::Key => KEY_REFUSED,
        LlmError::NoApi { .. } | LlmError::Status { status: 404, .. } => NO_MODEL,
        LlmError::ContextOverflow { overflow, .. } if !overflow.shared_cache => TOO_LONG,
        LlmError::TooMany { .. } => TOO_MANY,
        LlmError::Stalled(_) => STALLED,
        LlmError::Cost(_) | LlmError::Unpriced(_) => NO_CREDIT,
        LlmError::Refused(said) | LlmError::Away(said) => {
            let said = said.to_ascii_lowercase();
            let has = |w: &str| said.contains(w);
            if has("budget has been exceeded") {
                NO_BUDGET
            } else if has("credit") {
                NO_CREDIT
            } else if has("rate limit") || has("too many requests") {
                TOO_MANY
            } else if matches!(e, LlmError::Away(_)) {
                GATEWAY_AWAY
            } else if has("model") {
                NO_MODEL
            } else {
                NOTHING_SAID
            }
        }
        LlmError::Parse(_) => UNREADABLE,
        LlmError::Status { .. } | LlmError::ContextOverflow { .. } => TROUBLE,
    }
}

/// How a queue that is held stands.
pub fn queue(held: &str) -> &'static str {
    match held {
        "person" => "Held by you",
        "stopped" => "Held: the answer was stopped",
        "left" => "Held: the app was ended",
        _ => "Held: the answer before it did not come",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every kind of error, driven through its sentence: none tells a person to run a command, and none is the
    /// error's own text.
    #[test]
    fn no_sentence_names_a_command() {
        let secret = "somebody's words `code-arena login`";
        let nets = || {
            [
                NetError::Certificate { host: secret.into() },
                NetError::Resolve { url: secret.into() },
                NetError::Timeout { url: secret.into() },
                NetError::Connect { url: secret.into(), message: secret.into() },
                NetError::CaFile { path: secret.into(), message: secret.into() },
                NetError::Other(secret.into()),
            ]
        };
        let mut arenas: Vec<ArenaError> = nets().into_iter().map(ArenaError::Net).collect();
        arenas.push(ArenaError::Key(secret.into()));
        arenas.push(ArenaError::Refused(secret.into()));
        arenas.push(ArenaError::Parse { path: secret.into(), message: secret.into() });
        let codes = [
            "invalid",
            "locked",
            "disabled",
            "not_allowed",
            "banned",
            "unavailable",
            "expired",
            "too_many",
            "gone",
            "too_many_keys",
            "name_taken",
            "api_off",
            "csrf",
            "answering",
            "role",
            "name",
            "no_turn",
        ];
        for status in [200, 302, 400, 401, 403, 404, 405, 409, 423, 429, 500, 502, 503] {
            for code in codes.iter().map(|c| Some(c.to_string())).chain([None]) {
                arenas.push(ArenaError::Status { status, code, message: secret.into() });
            }
        }
        let mut said: Vec<String> = Vec::new();
        for e in &arenas {
            said.extend([arena(e), signin(e, false), signin(e, true), pasted(e)].map(str::to_string));
        }
        let mut models: Vec<LlmError> = nets().into_iter().map(LlmError::Net).collect();
        let overflow = |shared_cache| ca_llm::overflow::Overflow { shared_cache, ..Default::default() };
        models.extend([
            LlmError::Key,
            LlmError::NoApi { url: secret.into() },
            LlmError::ContextOverflow { message: secret.into(), overflow: overflow(false) },
            LlmError::ContextOverflow { message: secret.into(), overflow: overflow(true) },
            LlmError::Stalled(3),
            LlmError::Parse(secret.into()),
            LlmError::TooMany { message: secret.into(), again: std::time::Duration::from_secs(1) },
            LlmError::Cost(secret.into()),
            LlmError::Unpriced(secret.into()),
        ]);
        for m in ["credit", "Budget has been exceeded!", "Rate limit reached", "this model is not yours", "no"] {
            models.extend([LlmError::Refused(format!("{m} {secret}")), LlmError::Away(format!("{m} {secret}"))]);
        }
        models.extend([400, 404, 500, 503].map(|status| LlmError::Status { status, message: secret.into() }));
        said.extend(models.iter().map(|e| answer(e).to_string()));
        said.extend([No::Person, No::Gone, No::Fault, No::Late].map(|e| keystore(e).to_string()));
        said.extend([NoPlace::NoAddress, NoPlace::Plain, NoPlace::NoName].map(|e| no_place(e).to_string()));
        said.extend(["person", "stopped", "left", "failed", "refused"].map(|h| queue(h).to_string()));
        let ip = "192.168.1.20".parse().ok();
        said.extend([
            counts_for("a", "b"),
            for_neither("a", "a"),
            not_for_answers("b"),
            not_for_name("a"),
            names_no_server("a", "b"),
            computer_silent(None),
            answers_at("a", ip),
            answers_at("a", None),
            name_leads_nowhere("a"),
            silent_at("a", ip, 443),
            no_https_at("a"),
            certificate_of_another("a"),
            nobody_knows_it("a"),
            another_answers("a"),
        ]);
        said.extend([not_revoked(None), not_revoked(Some("x")), left_over("x"), held(A_COMPUTER)]);
        for s in &said {
            assert!(!s.is_empty());
            for not in ["code-arena", "login", "--", "`", "Ctrl", "terminal", "somebody's words"] {
                assert!(!s.contains(not), "{s}");
            }
        }
        // And the constants that no kind leads to.
        let own = include_str!("arena.rs").split("#[cfg(test)]").next().unwrap_or("");
        for line in own.lines().filter(|l| !l.trim_start().starts_with("//")) {
            assert!(!line.contains("code-arena") && !line.contains("--ca"), "{line}");
        }
    }

    #[test]
    fn a_limit_of_the_key_is_not_the_credit_of_the_person() {
        let refused = |m: &str| answer(&LlmError::Refused(m.into()));
        assert_eq!(refused("You have used all your credit. Ask an admin to raise it."), NO_CREDIT);
        assert_eq!(refused("Budget has been exceeded! Current cost: 10.01, Max budget: 10"), NO_BUDGET);
        let many =
            "Rate limit reached for this key: too many requests this minute. Limit type: requests. Current limit: 20";
        assert_eq!((refused(many), answer(&LlmError::Away(many.into()))), (TOO_MANY, TOO_MANY));
    }
}

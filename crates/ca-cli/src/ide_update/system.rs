//! apt and dnf: updating is the administrator's. Where the system updates its packages by itself (unattended-upgrades,
//! dnf-automatic), Code Arena is among them: our .deb puts the repository on unattended-upgrades' list, and
//! dnf-automatic takes every repository that is on. Whether that is so is read here from the system's own settings,
//! which are never changed. Otherwise a person's click asks the system (`pkexec`) to run one fixed command, and the
//! system's own dialog asks for the password: Code Arena never sees it, and never runs as root.
//!
//! - unattended-upgrades: https://github.com/mvo5/unattended-upgrades/blob/master/README.md
//! - dnf-automatic: https://dnf.readthedocs.io/en/latest/automatic.html,
//!   https://dnf5.readthedocs.io/en/latest/dnf5_plugins/automatic.8.html

use crate::installed::Manager;

use super::managers::Run;

/// The system's files, as they are read (a test gives its own).
pub struct Files<'a> {
    /// A file's text; none when it is not there.
    pub read: &'a dyn Fn(&str) -> Option<String>,
    /// The names of a folder's files, sorted.
    pub list: &'a dyn Fn(&str) -> Vec<String>,
}

/// Those of this computer.
pub fn files() -> Files<'static> {
    Files {
        read: &|p| {
            let bytes = std::fs::read(p).ok()?;
            Some(String::from_utf8_lossy(&bytes).into_owned())
        },
        list: &|d| {
            let mut names: Vec<String> = std::fs::read_dir(d)
                .map(|all| all.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
                .unwrap_or_default();
            names.sort();
            names
        },
    }
}

/// Whether the system puts a newer Code Arena in place by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Itself {
    /// Its settings say so; by what.
    Yes(&'static str),
    /// Why not, in a sentence.
    No(String),
    /// Not even when asked: no repository of ours is set up here.
    NoRepository,
}

/// As the system's settings stand for the packages of `manager` (apt or dnf).
pub fn itself(manager: Manager, files: &Files<'_>) -> Itself {
    match manager {
        Manager::Apt => apt(files),
        _ => dnf(files),
    }
}

/// A part of the repository's address that is in every way of writing it down, in small letters: GitHub takes the
/// address in any.
const REPOSITORY: &str = "binchitects/code-arena/releases/download";

/// Whether a line of a list of repositories names ours.
fn names_ours(line: &str) -> bool {
    line.to_ascii_lowercase().contains(REPOSITORY)
}

fn apt(files: &Files<'_>) -> Itself {
    let mut sources = vec!["/etc/apt/sources.list".to_string()];
    let dir = "/etc/apt/sources.list.d";
    sources.extend((files.list)(dir).into_iter().map(|n| format!("{dir}/{n}")));
    let ours = |text: String| text.lines().map(str::trim_start).any(|l| !l.starts_with('#') && names_ours(l));
    if !sources.iter().filter_map(|p| (files.read)(p)).any(ours) {
        return Itself::NoRepository;
    }
    if (files.read)("/usr/bin/unattended-upgrade").is_none() {
        return Itself::No("unattended-upgrades is not installed on this system.".into());
    }
    let mut all = Vec::new();
    let dir = "/etc/apt/apt.conf.d";
    // As apt reads them: these in order, then apt.conf.
    for name in (files.list)(dir) {
        let taken = name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            && (!name.contains('.') || name.ends_with(".conf"));
        if taken && let Some(text) = (files.read)(&format!("{dir}/{name}")) {
            conf(&text, &mut all);
        }
    }
    if let Some(text) = (files.read)("/etc/apt/apt.conf") {
        conf(&text, &mut all);
    }
    let on = |key: &str| {
        let last = all.iter().rev().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str());
        last.is_some_and(|v| !matches!(v, "" | "0"))
    };
    if !on("APT::Periodic::Update-Package-Lists") || !on("APT::Periodic::Unattended-Upgrade") {
        return Itself::No("this system's automatic updates (unattended-upgrades) are off.".into());
    }
    let list = |key: &str| {
        let key = format!("{key}::");
        all.iter()
            .filter(move |(k, _)| k.len() >= key.len() && k[..key.len()].eq_ignore_ascii_case(&key))
            .map(|(_, v)| v)
    };
    let named = list("Unattended-Upgrade::Origins-Pattern").any(|p| matches_us(p))
        || list("Unattended-Upgrade::Allowed-Origins").any(|p| {
            p.split_once(':').is_some_and(|(origin, archive)| glob(origin, "Code Arena") && glob(archive, "apt"))
        });
    if named {
        Itself::Yes("unattended-upgrades")
    } else {
        Itself::No("this system's automatic updates (unattended-upgrades) leave Code Arena's repository out.".into())
    }
}

/// Whether an entry of `Origins-Pattern` takes our repository: `keyword=pattern`, all of which must match.
fn matches_us(pattern: &str) -> bool {
    pattern.split(',').all(|part| {
        let Some((key, value)) = part.split_once('=') else { return false };
        let is = match key.trim() {
            "o" | "origin" => "Code Arena",
            "l" | "label" => "Code Arena",
            "a" | "suite" | "archive" | "n" | "codename" => "apt",
            "site" => "github.com",
            "c" | "component" => "",
            _ => return false,
        };
        glob(value.trim(), is)
    })
}

/// A file name pattern's `*` and `?` alone, which is what these lists are written with.
fn glob(pattern: &str, text: &str) -> bool {
    match pattern.chars().next() {
        None => text.is_empty(),
        Some('*') => text.char_indices().map(|(i, _)| i).chain([text.len()]).any(|i| glob(&pattern[1..], &text[i..])),
        Some(p) => text
            .chars()
            .next()
            .is_some_and(|t| (p == '?' || p == t) && glob(&pattern[p.len_utf8()..], &text[t.len_utf8()..])),
    }
}

/// apt.conf's settings, each by its whole name (`A::B::C`), an entry of a list as `A::B::`; `#clear` takes away.
fn conf(text: &str, all: &mut Vec<(String, String)>) {
    let mut clean = String::new();
    let mut chars = text.chars().peekable();
    let (mut quoted, mut start) = (false, true);
    while let Some(c) = chars.next() {
        let next = chars.peek().copied();
        if !quoted && c == '/' && next == Some('*') {
            let mut last = ' ';
            chars.next();
            for c in chars.by_ref() {
                if last == '*' && c == '/' {
                    break;
                }
                last = c;
            }
            continue;
        }
        let directive = |rest: String| start && (rest.starts_with("clear") || rest.starts_with("include"));
        if !quoted && (c == '/' && next == Some('/') || c == '#' && !directive(chars.clone().take(8).collect())) {
            for c in chars.by_ref() {
                if c == '\n' {
                    break;
                }
            }
            clean.push('\n');
            start = true;
            continue;
        }
        if c == '"' {
            quoted = !quoted;
        }
        start = c == '\n' || start && c.is_whitespace();
        clean.push(c);
    }
    let mut within: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut words: Vec<(bool, String)> = Vec::new();
    let mut quoted = false;
    let join = |within: &[String], name: &str| {
        let above = within.join("::");
        match (above.is_empty(), name.is_empty()) {
            (true, _) => name.to_string(),
            (false, true) => format!("{above}::"),
            (false, false) => format!("{above}::{name}"),
        }
    };
    for c in clean.chars() {
        if quoted {
            if c == '"' {
                quoted = false;
                words.push((true, std::mem::take(&mut word)));
            } else {
                word.push(c);
            }
            continue;
        }
        if matches!(c, '"' | '{' | '}' | ';') || c.is_whitespace() {
            if !word.is_empty() {
                words.push((false, std::mem::take(&mut word)));
            }
        } else {
            word.push(c);
        }
        match c {
            '"' => quoted = true,
            '{' => {
                within.push(words.drain(..).find(|w| !w.0).map(|w| w.1).unwrap_or_default());
            }
            '}' => {
                within.pop();
                words.clear();
            }
            ';' => match std::mem::take(&mut words).as_slice() {
                [(false, clear), (false, name), ..] if clear == "#clear" => {
                    let name = join(&within, name).to_lowercase();
                    all.retain(|(k, _)| {
                        let k = k.to_lowercase();
                        k != name && !k.starts_with(&format!("{name}::"))
                    });
                }
                [(false, name), (true, value), ..] => all.push((join(&within, name), value.clone())),
                [(true, value)] => all.push((join(&within, ""), value.clone())),
                _ => {}
            },
            _ => {}
        }
    }
}

fn dnf(files: &Files<'_>) -> Itself {
    let dir = "/etc/yum.repos.d";
    let ours = (files.list)(dir)
        .into_iter()
        .filter(|n| n.ends_with(".repo"))
        .filter_map(|n| (files.read)(&format!("{dir}/{n}")))
        .any(|t| t.lines().map(str::trim_start).any(|l| !l.starts_with('#') && names_ours(l)));
    if !ours {
        return Itself::NoRepository;
    }
    let timers = (files.list)("/etc/systemd/system/timers.target.wants");
    let has = |t: &str| timers.iter().any(|n| n == t);
    let always = has("dnf-automatic-install.timer");
    if !always && !has("dnf-automatic.timer") && !has("dnf5-automatic.timer") {
        return Itself::No("this system's automatic updates (dnf-automatic) are off.".into());
    }
    // The later file says over the earlier: what dnf5 ships, then the administrator's.
    let (shipped, own) = ("/usr/share/dnf5/dnf5-plugins/automatic.conf", "/etc/dnf/automatic.conf");
    let (mut apply, mut kind) = (false, "default".to_string());
    for base in [shipped, own] {
        let more = format!("{base}.d");
        let drop_ins = (files.list)(&more).into_iter().filter(|n| n.ends_with(".conf")).map(|n| format!("{more}/{n}"));
        for text in std::iter::once(base.to_string()).chain(drop_ins).filter_map(|p| (files.read)(&p)) {
            let mut section = String::new();
            for line in text.lines().map(str::trim) {
                if line.starts_with('[') {
                    section = line.to_string();
                } else if section == "[commands]"
                    && let Some((key, value)) = line.split_once('=')
                {
                    match key.trim() {
                        "apply_updates" => {
                            apply = matches!(value.trim().to_lowercase().as_str(), "yes" | "true" | "1" | "on");
                        }
                        "upgrade_type" => kind = value.trim().to_string(),
                        _ => {}
                    }
                }
            }
        }
    }
    if !always && !apply {
        Itself::No("this system's automatic updates (dnf-automatic) only look, and install nothing.".into())
    } else if kind == "security" {
        Itself::No("this system's automatic updates (dnf-automatic) take security updates alone.".into())
    } else {
        Itself::Yes("dnf-automatic")
    }
}

/// The system's own program that asks for the administrator's password.
const PKEXEC: &str = "/usr/bin/pkexec";

/// One click's command: the manager's own for Code Arena alone, as root through the system's dialog. Fixed words:
/// nothing of the person's, of a project's or of a server's is in it. None where the system has no such dialog.
pub fn click(manager: Manager) -> Option<Run> {
    if !std::path::Path::new(PKEXEC).is_file() {
        return None;
    }
    words(manager)
}

fn words(manager: Manager) -> Option<Run> {
    let args: Vec<&str> = match manager {
        // A repository of another's that cannot be read does not keep ours from being updated. A settings file the
        // administrator changed stays as they have it. No other package is taken away for it: where apt would need
        // that, it does nothing and says so.
        Manager::Apt => vec![
            "/bin/sh",
            "-c",
            "export DEBIAN_FRONTEND=noninteractive; /usr/bin/apt-get -q update; exec /usr/bin/apt-get -q install -y \
             --only-upgrade --no-remove -o Dpkg::Options::=--force-confold code-arena",
        ],
        Manager::Dnf => vec!["/usr/bin/dnf", "upgrade", "-y", "--refresh", "code-arena"],
        _ => return None,
    };
    Some(Run { program: PKEXEC.into(), args: args.into_iter().map(str::to_string).collect(), env: Vec::new() })
}

/// What `pkexec` ending so means, in a sentence; `command` is what a person can type instead.
pub fn refused(why: &str, command: &str) -> String {
    if why.starts_with("pkexec ended with 126") {
        "The administrator's password was not given: nothing changed.".into()
    } else if why.starts_with("pkexec ended with 127") {
        format!("This system could not ask for the administrator's password: nothing changed. In a terminal: {command}")
    } else {
        format!("{why} In a terminal: {command}")
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn with(manager: Manager, files: &[(&str, &str)]) -> Itself {
        let all: BTreeMap<&str, &str> = files.iter().copied().collect();
        let read = |p: &str| all.get(p).map(ToString::to_string);
        let list = |d: &str| {
            let of = |p: &&str| p.strip_prefix(d).and_then(|r| r.strip_prefix('/')).map(str::to_string);
            all.keys().filter_map(of).filter(|n| !n.contains('/')).collect()
        };
        itself(manager, &Files { read: &read, list: &list })
    }

    const SOURCE: (&str, &str) = (
        "/etc/apt/sources.list.d/code-arena.list",
        "deb [signed-by=/x.asc] https://github.com/Binchitects/code-arena/releases/download apt/\n",
    );
    const PROGRAM: (&str, &str) = ("/usr/bin/unattended-upgrade", "#!/usr/bin/python3");
    const ON: (&str, &str) = (
        "/etc/apt/apt.conf.d/20auto-upgrades",
        "APT::Periodic::Update-Package-Lists \"1\";\nAPT::Periodic::Unattended-Upgrade \"1\";\n",
    );
    /// As Ubuntu ships it, in short.
    const FIFTY: (&str, &str) = (
        "/etc/apt/apt.conf.d/50unattended-upgrades",
        "// Automatically upgrade packages from these (origin:archive) pairs\nUnattended-Upgrade::Allowed-Origins {\n\t\"${distro_id}:${distro_codename}\";\n\t\"${distro_id}:${distro_codename}-security\";\n//\t\"${distro_id}:${distro_codename}-updates\";\n};\nUnattended-Upgrade::Package-Blacklist {\n    // \"linux-\";\n};\n",
    );
    /// The file our .deb ships.
    const OURS: &str = include_str!("../../../../packaging/deb/51code-arena");

    #[test]
    fn unattended_upgrades_takes_code_arena_where_it_is_on_and_our_file_is_there() {
        let ours = ("/etc/apt/apt.conf.d/51code-arena", OURS);
        let itself = with(Manager::Apt, &[SOURCE, PROGRAM, ON, FIFTY, ours]);
        assert_eq!(itself, Itself::Yes("unattended-upgrades"));
        let says = |files: &[(&str, &str)], why: &str| match with(Manager::Apt, files) {
            Itself::No(said) => assert!(said.contains(why), "{said}"),
            o => panic!("{o:?}, not {why}"),
        };
        says(&[SOURCE, PROGRAM, ON, FIFTY], "leave Code Arena's repository out");
        says(&[SOURCE, PROGRAM, FIFTY, ours], "are off");
        says(&[SOURCE, ON, FIFTY, ours], "not installed");
        assert_eq!(with(Manager::Apt, &[PROGRAM, ON, FIFTY, ours]), Itself::NoRepository);
        // The address in small letters, as GitHub takes it too, is the same repository; one taken out is none.
        let small = (SOURCE.0, "deb https://github.com/binchitects/code-arena/releases/download apt/\n");
        assert_eq!(with(Manager::Apt, &[small, PROGRAM, ON, FIFTY, ours]), Itself::Yes("unattended-upgrades"));
        let out = (SOURCE.0, "# deb https://github.com/Binchitects/code-arena/releases/download apt/\n");
        assert_eq!(with(Manager::Apt, &[out, PROGRAM, ON, FIFTY, ours]), Itself::NoRepository);
        // The administrator turned it off again, in a file read after.
        let off = ("/etc/apt/apt.conf.d/90mine", "APT::Periodic::Unattended-Upgrade \"0\";");
        says(&[SOURCE, PROGRAM, ON, FIFTY, ours, off], "are off");
        let cleared = ("/etc/apt/apt.conf.d/90mine", "#clear Unattended-Upgrade::Origins-Pattern;");
        says(&[SOURCE, PROGRAM, ON, FIFTY, ours, cleared], "leave Code Arena's repository out");
        // Every line of it taken out by its comment sign.
        let out: String = OURS.lines().map(|l| format!("//{l}\n")).collect();
        says(&[SOURCE, PROGRAM, ON, FIFTY, ("/etc/apt/apt.conf.d/51code-arena", &out)], "leave");
    }

    #[test]
    fn apts_settings_are_read_as_apt_writes_them() {
        let read = |text: &str| {
            let mut all = Vec::new();
            conf(text, &mut all);
            all
        };
        let one = |k: &str, v: &str| (k.to_string(), v.to_string());
        assert_eq!(
            read(
                "APT { Periodic { Unattended-Upgrade \"1\"; }; };\n/* no \"x\"; */ A::B:: \"c // d\"; # end\nE \"f\";"
            ),
            [one("APT::Periodic::Unattended-Upgrade", "1"), one("A::B::", "c // d"), one("E", "f")]
        );
        assert_eq!(read("A { \"1\"; \"2\"; };\n#clear A;\nA { \"3\"; };"), [one("A::", "3")]);
        assert!(matches_us("origin=Code Arena,label=Code Arena,suite=apt,site=github.com"));
        assert!(matches_us("site=*") && matches_us("o=Code*,a=apt") && matches_us("origin=*"));
        assert!(!matches_us("origin=Code Arena,site=example.com") && !matches_us("origin=Debian") && !matches_us(""));
    }

    #[test]
    fn dnf_automatic_takes_it_where_updates_are_applied() {
        const REPO: (&str, &str) = (
            "/etc/yum.repos.d/code-arena.repo",
            "[code-arena]\nbaseurl=https://github.com/Binchitects/code-arena/releases/download\nenabled=1\n",
        );
        let timer = |n: &'static str| (n, "");
        let four = timer("/etc/systemd/system/timers.target.wants/dnf-automatic.timer");
        let install = timer("/etc/systemd/system/timers.target.wants/dnf-automatic-install.timer");
        let five = timer("/etc/systemd/system/timers.target.wants/dnf5-automatic.timer");
        let conf = |t: &'static str| ("/etc/dnf/automatic.conf", t);
        let yes = Itself::Yes("dnf-automatic");
        assert_eq!(with(Manager::Dnf, &[REPO, four, conf("[commands]\napply_updates = yes\n")]), yes);
        assert_eq!(with(Manager::Dnf, &[REPO, install]), yes);
        let shipped =
            ("/usr/share/dnf5/dnf5-plugins/automatic.conf", "[commands]\napply_updates = no\nupgrade_type = default\n");
        let own = ("/etc/dnf/automatic.conf.d/mine.conf", "[commands]\napply_updates=True\n");
        assert_eq!(with(Manager::Dnf, &[REPO, five, shipped, own]), yes);
        let says = |files: &[(&str, &str)], why: &str| match with(Manager::Dnf, files) {
            Itself::No(said) => assert!(said.contains(why), "{said}"),
            o => panic!("{o:?}, not {why}"),
        };
        says(&[REPO], "are off");
        says(&[REPO, five, shipped], "only look");
        says(&[REPO, four, conf("[commands]\napply_updates=yes\nupgrade_type = security")], "security updates alone");
        says(&[REPO, four, conf("[emitters]\napply_updates=yes")], "only look");
        assert_eq!(with(Manager::Dnf, &[four]), Itself::NoRepository);
    }

    #[test]
    fn one_click_runs_a_fixed_command_for_code_arena_alone() {
        let apt = words(Manager::Apt).expect("apt");
        assert_eq!(apt.program, std::path::Path::new("/usr/bin/pkexec"));
        assert_eq!(apt.args[..2], ["/bin/sh", "-c"]);
        assert!(apt.args[2].ends_with("-o Dpkg::Options::=--force-confold code-arena"), "{apt:?}");
        for word in ["--only-upgrade", "--no-remove"] {
            assert!(apt.args[2].contains(&format!(" {word} ")), "{word}: {apt:?}");
        }
        assert!(!apt.args[2].contains("dist-upgrade") && !apt.args[2].contains("autoremove"));
        let dnf = words(Manager::Dnf).expect("dnf");
        assert_eq!(dnf.args, ["/usr/bin/dnf", "upgrade", "-y", "--refresh", "code-arena"]);
        assert_eq!(words(Manager::Pacman), None);
        let of = |why: &str| refused(why, "sudo x");
        assert_eq!(of("pkexec ended with 126: x"), "The administrator's password was not given: nothing changed.");
        assert!(of("pkexec ended with 127: x").ends_with("In a terminal: sudo x"));
        assert_eq!(
            of("pkexec ended with 100: E: no space"),
            "pkexec ended with 100: E: no space In a terminal: sudo x"
        );
    }
}

//! What the scenes ask of the person's own system, off the window's thread: where it is, its languages, and whether
//! its own switch asks for less motion. Read from the environment, a link and the system's small tools; nothing of it
//! leaves the computer. What cannot be asked is not known, and then less moves (`docs/scenes.md`).

use ca_core::season::Where;

/// What the system said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Said {
    pub at: Where,
    /// The system's own switch: true asks for less motion; none: it could not be asked.
    pub less: Option<bool>,
}

/// Asks the system. It starts programs: never on the window's thread.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn ask() -> Said {
    let zone = zone_of(std::env::var("TZ").ok().as_deref(), std::fs::read_link("/etc/localtime").ok().as_deref());
    let languages = languages_of(|name| std::env::var(name).ok());
    Said { at: Where { zone, country: String::new(), languages }, less: less() }
}

/// The system's own switch alone, for the scenes and the PET's character: [`Said::less`]. It starts a program too.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn less() -> Option<bool> {
    // Only a desktop that follows this key is asked: elsewhere it is answered too, and means nothing.
    let env = ca_settings::env::Env::from_process();
    if !follows_gnome(env.get("XDG_CURRENT_DESKTOP").unwrap_or_default()) {
        return None;
    }
    output("gsettings", &["get", "org.gnome.desktop.interface", "enable-animations"]).as_deref().and_then(gnome)
}

#[cfg(target_os = "macos")]
pub fn ask() -> Said {
    let zone = zone_of(std::env::var("TZ").ok().as_deref(), std::fs::read_link("/etc/localtime").ok().as_deref());
    let languages = output("defaults", &["read", "-g", "AppleLanguages"]).map(|t| listed(&t)).unwrap_or_default();
    let country = output("defaults", &["read", "-g", "AppleLocale"]).map(|t| country_of(&t)).unwrap_or_default();
    Said { at: Where { zone, country, languages }, less: less() }
}

#[cfg(target_os = "macos")]
pub fn less() -> Option<bool> {
    // A key never set is not there: the switch is off.
    output("defaults", &["read", "com.apple.universalaccess"]).map(|t| apple(&t))
}

/// A value of the registry.
#[cfg(windows)]
fn read(key: &str, name: &str) -> Option<String> {
    output("reg.exe", &["query", key, "/v", name]).and_then(|t| registry(&t, name))
}

#[cfg(windows)]
pub fn ask() -> Said {
    let country = read(r"HKCU\Control Panel\International\Geo", "Name").unwrap_or_default();
    let languages = read(r"HKCU\Control Panel\International", "LocaleName").into_iter().collect();
    // The country is known: Windows names its time zones in words of its own.
    Said { at: Where { zone: String::new(), country, languages }, less: less() }
}

#[cfg(windows)]
pub fn less() -> Option<bool> {
    read(r"HKCU\Control Panel\Desktop", "UserPreferencesMask").and_then(|t| windows_mask(&t))
}

/// What a small tool of the system prints; none when it is not there or fails.
fn output(program: &str, args: &[&str]) -> Option<String> {
    let mut c = std::process::Command::new(program);
    c.args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    // CREATE_NO_WINDOW: a console of its own that is never shown.
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
    let out = c.output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// The time zone's name: `TZ` when it is one (`Asia/Tehran`, `:Asia/Tehran`), else the one `/etc/localtime` links to.
#[cfg(any(test, not(windows)))]
fn zone_of(tz: Option<&str>, link: Option<&std::path::Path>) -> String {
    let named = |name: &str| name.contains('/') && !name.starts_with('/') && !name.contains("..");
    if let Some(tz) = tz.map(|t| t.trim_start_matches(':')).filter(|t| named(t)) {
        return tz.to_string();
    }
    let link = link.map(|l| l.to_string_lossy().into_owned()).unwrap_or_default();
    link.split_once("zoneinfo/").map(|(_, name)| name.to_string()).unwrap_or_default()
}

/// The languages the environment names, the first of them first, none twice.
#[cfg(any(test, not(any(windows, target_os = "macos"))))]
fn languages_of(var: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LC_TIME", "LANG"] {
        for one in var(name).unwrap_or_default().split(':') {
            let one = one.split(['.', '@']).next().unwrap_or("").replace('_', "-");
            if !one.is_empty() && one != "C" && one != "POSIX" && !out.contains(&one) {
                out.push(one);
            }
        }
    }
    out
}

/// Whether a desktop of this name (`XDG_CURRENT_DESKTOP`, its names parted by colons) keeps GNOME's switch for
/// animations.
#[cfg(any(test, not(any(windows, target_os = "macos"))))]
fn follows_gnome(desktop: &str) -> bool {
    desktop.split(':').any(|d| d.to_ascii_lowercase().starts_with("gnome"))
}

/// GNOME's `enable-animations`: false asks for less motion.
#[cfg(any(test, not(any(windows, target_os = "macos"))))]
fn gnome(said: &str) -> Option<bool> {
    match said.trim() {
        "true" => Some(false),
        "false" => Some(true),
        _ => None,
    }
}

/// macOS's list of languages as `defaults` prints it: a name between quotes, or bare, in each line.
#[cfg(any(test, target_os = "macos"))]
fn listed(said: &str) -> Vec<String> {
    let words = said.lines().map(|l| l.trim().trim_matches(['(', ')', ',', '"', ' ']).to_string());
    words.filter(|w| !w.is_empty()).collect()
}

/// The country of a locale's name (`fa_IR`, `en-US@calendar=gregorian`).
#[cfg(any(test, target_os = "macos"))]
fn country_of(locale: &str) -> String {
    let name = locale.split(['@', '.']).next().unwrap_or("");
    let two = |p: &&str| p.len() == 2 && p.bytes().all(|b| b.is_ascii_uppercase());
    name.split(['_', '-']).skip(1).find(two).unwrap_or("").to_string()
}

/// macOS's accessibility settings as `defaults` prints them: whether Reduce Motion is on.
#[cfg(any(test, target_os = "macos"))]
fn apple(said: &str) -> bool {
    said.lines().any(|l| {
        let mut parts = l.trim().trim_end_matches(';').splitn(2, '=').map(|p| p.trim().trim_matches('"'));
        parts.next() == Some("reduceMotion") && parts.next() == Some("1")
    })
}

/// A value of the registry as `reg query` prints it: `    Name    REG_SZ    IR`.
#[cfg(any(test, windows))]
fn registry(said: &str, name: &str) -> Option<String> {
    said.lines().find_map(|l| {
        let mut words = l.split_whitespace();
        (words.next()? == name && words.next()?.starts_with("REG_")).then(|| words.collect::<Vec<_>>().join(" "))
    })
}

/// Windows' "Animation effects" in `UserPreferencesMask`: the second bit of the fifth byte, off for less motion.
#[cfg(any(test, windows))]
fn windows_mask(said: &str) -> Option<bool> {
    let byte = u8::from_str_radix(said.get(8..10)?, 16).ok()?;
    Some(byte & 0x02 == 0)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    #[test]
    fn the_time_zone_is_the_environments_then_the_systems_link() {
        let link = Path::new("/usr/share/zoneinfo/Europe/Berlin");
        assert_eq!(zone_of(Some(":Asia/Tehran"), Some(link)), "Asia/Tehran");
        // A rule or a file is no name.
        assert_eq!(zone_of(Some("CET-1CEST"), Some(link)), "Europe/Berlin");
        assert_eq!(zone_of(Some("/tmp/zone"), Some(Path::new("../usr/share/zoneinfo/UTC"))), "UTC");
        assert_eq!(zone_of(None, Some(Path::new("/etc/zone"))), "");
        assert_eq!(zone_of(None, None), "");
    }

    #[test]
    fn the_languages_are_the_environments_each_once() {
        let of = |pairs: &[(&str, &str)]| {
            let pairs: Vec<(String, String)> = pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
            languages_of(move |name| pairs.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone()))
        };
        assert_eq!(of(&[("LANGUAGE", "fa:en_US"), ("LANG", "en_US.UTF-8")]), ["fa", "en-US"]);
        assert_eq!(of(&[("LC_TIME", "de_DE@euro"), ("LANG", "C.UTF-8")]), ["de-DE"]);
        assert!(of(&[]).is_empty());
    }

    #[test]
    fn only_a_desktop_that_keeps_gnome_s_switch_is_asked_for_it() {
        for yes in ["GNOME", "ubuntu:GNOME", "GNOME-Classic:GNOME", "Budgie:GNOME", "gnome"] {
            assert!(follows_gnome(yes), "{yes}");
        }
        for no in ["", "KDE", "XFCE", "X-Cinnamon", "sway", "Hyprland"] {
            assert!(!follows_gnome(no), "{no}");
        }
    }

    #[test]
    fn what_the_systems_tools_print_is_read_and_anything_else_is_not_known() {
        assert_eq!((gnome("true"), gnome("false\n"), gnome("No such schema")), (Some(false), Some(true), None));
        assert_eq!(listed("(\n    \"fa-IR\",\n    en\n)"), ["fa-IR", "en"]);
        assert_eq!(
            (country_of("fa_IR"), country_of("zh-Hans_CN@x=y"), country_of("en")),
            ("IR".into(), "CN".into(), String::new())
        );
        assert!(apple("{\n    closeViewZoom = 1;\n    reduceMotion = 1;\n}"));
        assert!(!apple("{\n    reduceMotion = 0;\n}") && !apple("{\n}"));
        let said = "\r\nHKEY_CURRENT_USER\\Control Panel\\International\\Geo\r\n    Name    REG_SZ    IR\r\n\r\n";
        assert_eq!(registry(said, "Name").as_deref(), Some("IR"));
        assert_eq!(registry(said, "Nation"), None);
        assert_eq!(windows_mask("9E1E078012000000"), Some(false));
        assert_eq!(windows_mask("9012038010000000"), Some(true));
        assert_eq!(windows_mask("90"), None);
    }
}

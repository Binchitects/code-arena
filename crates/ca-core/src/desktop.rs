//! The words of a notification on the person's desktop, as the program of each system that says one takes them.

/// What a desktop notification says at most, in characters.
pub const MOST: usize = 200;

/// A PowerShell string of a text, as it is. PowerShell takes the typographic single quotes for the plain one, so a folder
/// named with one would end the string and have the rest of its name run: each is doubled.
pub fn powershell(text: &str) -> String {
    let mut out = String::from("'");
    for c in text.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
            out.push(c);
        }
        out.push(c);
    }
    out + "'"
}

/// The program and its arguments that say a notification on this desktop (`std::env::consts::OS`), none where
/// there is no known way. Nothing goes through a shell: the words are arguments, and where a script holds them
/// (AppleScript, PowerShell) they are quoted as its strings.
pub fn command(os: &str, title: &str, body: &str) -> Option<(String, Vec<String>)> {
    let body: String = body.chars().take(MOST).collect();
    match os {
        "macos" => {
            let apple = |t: &str| format!("\"{}\"", t.replace('\\', "\\\\").replace('"', "\\\""));
            let script =
                format!("display notification {} with title \"Code Arena\" subtitle {}", apple(&body), apple(title));
            Some(("osascript".into(), vec!["-e".into(), script]))
        }
        "windows" => {
            let script = format!(
                "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null; \
                 $t = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
                 $x = $t.GetElementsByTagName('text'); \
                 $x.Item(0).AppendChild($t.CreateTextNode({})) > $null; \
                 $x.Item(1).AppendChild($t.CreateTextNode({})) > $null; \
                 [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}}\\WindowsPowerShell\\v1.0\\powershell.exe').Show([Windows.UI.Notifications.ToastNotification]::new($t))",
                powershell(title),
                powershell(&body)
            );
            Some(("powershell".into(), vec!["-NoProfile".into(), "-NonInteractive".into(), "-Command".into(), script]))
        }
        "linux" | "freebsd" | "openbsd" | "netbsd" | "dragonfly" => {
            Some(("notify-send".into(), vec!["--app-name=Code Arena".into(), "--".into(), title.to_string(), body]))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_with_any_of_powershells_quotes_stays_words() {
        for q in ['\'', '\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}'] {
            let (_, args) = command("windows", "Code Arena", &format!("Done: a{q}); calc; ({q}b")).expect("known");
            let script = args.last().expect("script");
            assert!(script.contains(&format!("'Done: a{q}{q}); calc; ({q}{q}b'")), "{script}");
        }
    }
}

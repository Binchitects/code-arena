//! The words of a notification on the person's desktop, as the program of each system that says one takes them.

/// What a desktop notification says at most, in characters.
pub const MOST: usize = 200;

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
            let ps = |t: &str| format!("'{}'", t.replace('\'', "''"));
            let script = format!(
                "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] > $null; \
                 $t = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
                 $x = $t.GetElementsByTagName('text'); \
                 $x.Item(0).AppendChild($t.CreateTextNode({})) > $null; \
                 $x.Item(1).AppendChild($t.CreateTextNode({})) > $null; \
                 [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}}\\WindowsPowerShell\\v1.0\\powershell.exe').Show([Windows.UI.Notifications.ToastNotification]::new($t))",
                ps(title),
                ps(&body)
            );
            Some(("powershell".into(), vec!["-NoProfile".into(), "-NonInteractive".into(), "-Command".into(), script]))
        }
        "linux" | "freebsd" | "openbsd" | "netbsd" | "dragonfly" => {
            Some(("notify-send".into(), vec!["--app-name=Code Arena".into(), "--".into(), title.to_string(), body]))
        }
        _ => None,
    }
}

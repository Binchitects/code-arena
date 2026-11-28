//! The status bar's language server: the server of the file shown, by name, with its state (starting, ready and
//! what it is doing, failed, off until the folder is trusted, in use by another window, not installed, off), its
//! tooltip saying why. A click offers what fits: Manage Workspace Trust, Copy how to install it, Restart Language
//! Server, Show Language Server Log. What every part has (`register`, `take`) is said in `ext.rs`.

use floem::prelude::*;
use floem::{AnyView, IntoView};
use serde_json::Value;

use super::client::{self, Phase, Status};
use crate::icons::icon;
use crate::state::{Send, Ui};
use crate::widgets::tip::tooltip;
use crate::widgets::{quick, toast};

/// The item's codicon for a status.
pub fn icon_of(s: &Status) -> &'static str {
    match s.phase {
        Phase::Starting => "loading",
        Phase::Ready if !s.progress.is_empty() => "sync",
        Phase::Ready => "server-process",
        Phase::Failed => "error",
        Phase::Restricted => "workspace-untrusted",
        Phase::Taken => "debug-disconnect",
        Phase::Missing | Phase::Off => "circle-slash",
    }
}

/// The item's words: the server's name, and what it does while it is ready.
pub fn text_of(s: &Status) -> String {
    if s.phase == Phase::Ready && !s.progress.is_empty() {
        format!("{}: {}", s.name, s.progress)
    } else {
        s.name.clone()
    }
}

/// Its tooltip: the name and version, the state and why.
pub fn tip_of(s: &Status) -> String {
    let version = if s.version.is_empty() { String::new() } else { format!(" {}", s.version) };
    let detail = if s.detail.is_empty() { String::new() } else { format!(". {}", s.detail) };
    let install =
        if s.phase == Phase::Missing && !s.install.is_empty() { format!(" {}", s.install) } else { String::new() };
    format!("{}{version}: {}{detail}{install}", s.name, s.words())
}

/// The rows a click offers for a status.
pub fn choices(s: &Status) -> Vec<quick::Item> {
    let mut rows = Vec::new();
    if s.phase == Phase::Restricted {
        rows.push(
            quick::item("trust", "Manage Workspace Trust").description("its language servers run the folder's code"),
        );
    }
    if s.phase == Phase::Missing && !s.install.is_empty() {
        rows.push(quick::item("install", "Copy how to install it").description(&s.install));
    }
    if s.phase != Phase::Missing {
        rows.push(quick::item("restart", "Restart Language Server").description(&s.name));
    }
    rows.push(quick::item("log", "Show Language Server Log").description(&s.name));
    rows
}

fn choose(ui: Ui, send: &Send, s: Status) {
    let send = send.clone();
    let placeholder = if s.detail.is_empty() { "Select an action".to_string() } else { s.detail.clone() };
    let title = format!("{}: {}", s.name, s.words());
    quick::pick(&title).back_to_editor(ui).placeholder(&placeholder).items(choices(&s)).open(ui, move |it| {
        let Some(it) = it else { return };
        match it.id.as_str() {
            "trust" => crate::trust::manage(ui, &send),
            "restart" => client::restart(ui, &send, &s.id),
            "log" => crate::output::show(ui, &send, Some(&s.id)),
            "install" => {
                if floem::Clipboard::set_contents(s.install.clone()).is_err() {
                    toast::error(ui, "Could not copy to the clipboard.");
                } else {
                    toast::info(ui, "Copied.");
                }
            }
            _ => {}
        }
    });
}

/// The item: shown for a file's text whose language the driver has a server for.
fn item(ui: Ui, send: Send) -> AnyView {
    let t = ui.colors;
    let shown = ui.scope.create_memo(move |_| {
        let path = ui.active.get()?;
        let file = ui.tabs.with(|tabs| tabs.iter().find(|t| t.path == path).is_some_and(|t| t.is_file()));
        if !file || super::sync::uri(&path).is_none() {
            return None;
        }
        client::status_for(ui, crate::language::id(ui, &path))
    });
    // Built again only when the codicon changes, not with each word of progress.
    let name = ui.scope.create_memo(move |_| shown.with(|s| s.as_ref().map(icon_of)));
    let glyph = dyn_container(move || name.get(), move |name| icon(name.unwrap_or("server-process"), 14.0).into_any());
    let body = h_stack((glyph, label(move || shown.with(|s| s.as_ref().map(text_of).unwrap_or_default()))))
        .on_click_stop(move |_| {
            if let Some(s) = shown.get_untracked() {
                choose(ui, &send, s);
            }
        })
        .style(move |s| {
            let c = t.get();
            let phase = shown.with(|s| s.as_ref().map(|s| s.phase));
            crate::statusbar::item(t, s)
                .cursor(floem::style::CursorStyle::Pointer)
                .apply_if(phase.is_none(), |s| s.hide())
                .apply_if(
                    *crate::widgets::ITALIC
                        && matches!(phase, Some(Phase::Missing | Phase::Off | Phase::Restricted | Phase::Taken)),
                    |s| s.font_style(floem::text::Style::Italic),
                )
                .apply_if(phase == Some(Phase::Failed), |s| {
                    s.background(c.status_warning_bg).color(c.status_warning_fg)
                })
        });
    tooltip(body, move || label(move || shown.with(|s| s.as_ref().map(tip_of).unwrap_or_default()))).into_any()
}

/// What it adds to the window's registries, once at start: the status bar's item, as the plan places it.
pub fn register(_ui: Ui, _send: &Send) {
    crate::statusbar::add("status.languageServer", crate::statusbar::Side::Right, 260, item);
}

/// The session's messages that are this part's: none (the client takes them).
pub fn take(_ui: Ui, _m: &Value, _send: &Send) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(phase: Phase) -> Status {
        Status {
            id: "rust-analyzer".into(),
            name: "rust-analyzer".into(),
            version: "1.2".into(),
            phase,
            detail: String::new(),
            progress: String::new(),
            install: "rustup component add rust-analyzer".into(),
        }
    }

    #[test]
    fn the_item_says_the_server_and_what_it_does() {
        let mut s = status(Phase::Ready);
        assert_eq!(text_of(&s), "rust-analyzer");
        s.progress = "Indexing 30%".into();
        assert_eq!(text_of(&s), "rust-analyzer: Indexing 30%");
        assert_eq!(tip_of(&s), "rust-analyzer 1.2: ready, Indexing 30%");
        assert_eq!(icon_of(&s), "sync");
        let missing = status(Phase::Missing);
        assert_eq!(tip_of(&missing), "rust-analyzer 1.2: not installed rustup component add rust-analyzer");
    }

    #[test]
    fn a_click_offers_what_fits_the_state() {
        let ids = |p: Phase| choices(&status(p)).into_iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(ids(Phase::Ready), vec!["restart", "log"]);
        assert_eq!(ids(Phase::Missing), vec!["install", "log"]);
        assert_eq!(ids(Phase::Restricted), vec!["trust", "restart", "log"]);
    }
}

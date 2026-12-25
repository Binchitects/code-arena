//! The empty editor. The only group, empty, is the window's welcome: the app's mark and name, "No file is open",
//! Open Folder… and its keys, in the middle. Another empty group says "Drag a tab here, or open a file."

use floem::IntoView;
use floem::reactive::{SignalGet, SignalWith, create_memo};
use floem::views::{Decorators, clip, dyn_container, dyn_stack, h_stack, label, stack, v_stack};

use crate::scenes::{self, Place};
use crate::state::Ui;
use crate::widgets::look;
use crate::window_icon::{MARK_LARGE, mark};

/// VS Code's empty editor: the welcome when its group is the only one, else what a tab can be put here by.
pub(super) fn watermark(ui: Ui) -> impl IntoView {
    let t = ui.colors;
    let only = create_memo(move |_| super::groups::groups(ui).model.with(|m| m.main_len() <= 1));
    let body = dyn_container(
        move || only.get(),
        move |only| {
            if only {
                stack((scenes::layer(ui, Place::Editor), welcome(ui)))
                    .style(|s| s.size_full().items_center().justify_center())
                    .into_any()
            } else {
                label(|| "Drag a tab here, or open a file.")
                    .style(move |s| s.font_size(look::TEXT).color(t.get().desc))
                    .into_any()
            }
        },
    )
    .style(|s| s.size_full().items_center().justify_center().selectable(false));
    // A narrow editor cuts the welcome at its own edges, rather than drawing it over the bar and the pane beside it.
    clip(body).style(|s| s.size_full().min_width(0.0))
}

/// The window's welcome: what is not open, Open Folder…, the keys.
fn welcome(ui: Ui) -> impl IntoView {
    let t = ui.colors;
    let row = move |what: &'static str, keys: &'static str| {
        h_stack((
            label(move || what).style(|s| s.width(170.0).justify_end().font_size(13.0)),
            h_stack((dyn_stack(
                move || {
                    keys.split(' ')
                        .flat_map(|chord| chord.split('+'))
                        .map(str::to_string)
                        .enumerate()
                        .collect::<Vec<_>>()
                },
                |(i, _): &(usize, String)| *i,
                move |(_, k): (usize, String)| {
                    label(move || k.clone()).style(move |s| {
                        let c = t.get();
                        s.font_size(11.0)
                            .padding_horiz(5.0)
                            .padding_vert(2.0)
                            .border(1.0)
                            .border_radius(look::R_SM)
                            .border_color(c.widget_border)
                            .background(c.code)
                    })
                },
            )
            .style(|s| s.flex_row().gap(3.0)),))
            .style(|s| s.width(170.0)),
        ))
        .style(|s| s.gap(12.0).items_center())
    };
    let open = crate::widgets::button(t, "Open Folder...", true, move || {
        if let Some(send) = ui.out.get_untracked() {
            crate::commands::run(ui, &send, crate::open_folder::OPEN_FOLDER);
        }
    });
    // Remote - SSH's way in: a folder of an SSH host's, in a window of its own.
    let ssh = crate::widgets::button(t, "Connect to SSH Host...", false, move || {
        if let Some(send) = ui.out.get_untracked() {
            crate::commands::run(ui, &send, crate::remote::CONNECT);
        }
    });
    v_stack((
        mark(MARK_LARGE),
        label(|| "Code Arena")
            .style(move |s| s.font_size(20.0).font_weight(*crate::widgets::SEMIBOLD).color(t.get().fg)),
        label(|| "No file is open").style(|s| s.font_size(look::TEXT).margin_top(-4.0).margin_bottom(2.0)),
        h_stack((open, ssh)).style(|s| s.gap(look::GAP).margin_bottom(14.0)),
        row("Show All Commands", "Ctrl+Shift+P"),
        row("Go to File", "Ctrl+P"),
        row("Open Folder", "Ctrl+K Ctrl+O"),
        row("Open Recent", "Ctrl+R"),
        row("Find in Files", "Ctrl+Shift+F"),
        row("Toggle Terminal", "Ctrl+`"),
        row("Open Chat", "Ctrl+Alt+I"),
    ))
    // Secondary text, not the theme's watermark grey, which is too faint to read at 13 px.
    .style(move |s| s.gap(10.0).items_center().color(t.get().desc))
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: crate::state::Ui, _send: &crate::state::Send) {}

/// The session's messages that are this part's, taken in; true takes one away from the parts after it.
pub fn take(_ui: crate::state::Ui, _m: &serde_json::Value, _send: &crate::state::Send) -> bool {
    false
}

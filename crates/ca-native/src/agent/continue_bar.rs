//! The bar over the input when the session's last turn was cut off (Code Arena closed before it ended): Continue goes
//! on with it, Not now sets the offer aside. Nothing goes on by itself.

use floem::IntoView;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use floem::style::TextOverflow;
use floem::views::{Decorators, h_stack, label};
use serde_json::{Value, json};

use crate::plan_view::between_turns;
use crate::state::{Send, Ui};
use crate::widgets::{bold, button};

/// Whether the session offers it.
#[derive(Clone, Copy)]
struct Offered(RwSignal<bool>);

impl crate::ext::State for Offered {
    fn new(ui: Ui) -> Self {
        Offered(ui.scope.create_rw_signal(false))
    }
}

/// Short, as the bar is narrow; the thread above it says that Code Arena closed.
const SAID: &str = "The last turn was cut off.";

fn view(ui: Ui, send: Send) -> impl IntoView {
    let (t, offered) = (ui.colors, ui.state::<Offered>().0);
    let words = label(|| SAID).style(move |s| {
        s.font_size(12.0)
            .color(t.get().desc)
            .flex_grow(1.0_f32)
            .flex_basis(0.0)
            .min_width(0.0)
            .line_height(1.3)
            .text_overflow(TextOverflow::Wrap)
    });
    let go_on = send.clone();
    let answers = h_stack((
        button(t, "Continue", false, move || {
            between_turns(ui, &go_on, json!({"type": "turn_continue"}));
        }),
        button(t, "Not now", false, move || send(json!({"type": "turn_continue_dismiss"}))),
    ))
    .style(|s| s.flex_shrink(0.0_f32).gap(6.0));
    h_stack((label(|| "Turn").style(move |s| bold(s).font_size(12.0).flex_shrink(0.0_f32)), words, answers)).style(
        move |s| {
            let hidden = !offered.get() || ui.running.get();
            super::bar(t, s).gap(6.0).items_center().width_full().apply_if(hidden, |s| s.hide())
        },
    )
}

/// What it adds to the window's registries, once at start: its bar over the input.
pub fn register(_ui: Ui, _send: &Send) {
    super::slots::add(super::slots::Slot::Bars, "turn_cut_off", 13, |ui, send| view(ui, send).into_any());
}

/// The session's word on whether its last turn was cut off, taken from `tasks`; and why it could not be gone on with.
pub fn take(ui: Ui, m: &Value, _send: &Send) -> bool {
    match m["type"].as_str().unwrap_or("") {
        "tasks" => {
            let (now, offered) = (m["interrupted"] == true, ui.state::<Offered>().0);
            // Set only when it changed: the bar draws again on every set.
            if offered.with_untracked(|o| *o != now) {
                offered.set(now);
            }
            false
        }
        "turn_continue" => {
            if let Some(e) = m["error"].as_str() {
                crate::widgets::toast::info(ui, e);
            }
            true
        }
        _ => false,
    }
}

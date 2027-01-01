//! The Agent view, drawn as VS Code's chat view: the requests in bubbles on the right, the answers in full width
//! with each step's calls as a line that opens to their cards, the agent's questions as cards, and the input box at
//! the bottom with its toolbar (the mode, the model and the thinking, each a picker; send or stop).
//!
//! Each file here is one part of the view. What a part draws in another's place (a chip in the box, a footer under
//! an answer, a bar over the box) it adds to that place (`slots.rs`), and does not edit the other's file. The
//! thread's items and all they carry are in `model.rs`; the session's messages reach each part through its `take`
//! (`ext.rs`).

use floem::event::{Event, EventListener, EventPropagation};
use floem::keyboard::{Key, NamedKey};
use floem::kurbo::Rect;
use floem::reactive::{SignalGet, create_rw_signal};
use floem::style::{CursorStyle, Style};
use floem::views::{Decorators, stack, v_stack_from_iter};
use floem::{IntoView, View};

use crate::state::{Send, Ui};
use crate::widgets::{Theme, look, pressable};

pub mod actions;
pub mod activity;
pub mod answer;
pub mod ask;
pub mod ask_person;
pub mod attach;
pub mod calls;
pub mod checklist_bar;
pub mod compaction;
pub mod composer;
pub mod continue_bar;
pub mod diffs;
pub mod goal_bar;
pub mod goal_form;
pub mod header;
pub mod job_bar;
pub mod jobs_bar;
pub mod media;
pub mod mentions;
pub mod model_menu;
pub mod pickers;
pub mod pieces;
pub mod plan_bar;
pub mod pr_bar;
pub mod pr_watch_bar;
pub mod question;
pub mod queue;
mod queue_bar;
pub mod quotes;
pub mod rating;
pub mod ring;
pub mod slash;
pub mod slots;
pub mod stream;
pub mod thread;
pub mod timer;
pub mod tools;
pub mod tools_picker;

pub fn view(ui: Ui, send: Send) -> impl IntoView {
    // Where the pill that opened a picker is in the window (its menu is placed over it), and the input, which the
    // keys go back to when the menu closes.
    let anchor = create_rw_signal(Rect::ZERO);
    let (input, back) = composer::input(ui, send.clone(), anchor);
    let mut parts = vec![thread::thread(ui, send.clone()).into_any()];
    parts.extend(bars(ui, &send));
    parts.push(input);
    parts.extend(slots::column(ui, &send, slots::Slot::BoxFoot));
    let column = v_stack_from_iter(parts);
    // The view's place in the window: the menu's layer fills the same.
    let frame = column.id();
    stack((column.style(|s| s.size_full().min_height(0.0)), pickers::menu(ui, send, anchor, frame, back)))
        .style(|s| s.size_full().min_height(0.0))
}

/// A control the chat draws itself (a link, a chip, a card's head): Tab reaches it, Enter and Space press it, and it
/// has the window's focus ring. Its own style may give it another corner.
pub fn control(t: Theme, view: impl IntoView, on: impl Fn() + 'static) -> impl IntoView {
    pressable(view, on)
        .style(move |s| look::focus_ring(s.border_radius(look::R_SM).cursor(CursorStyle::Pointer), &t.get()))
}

/// A control inside a popover, which closes on Escape: the key reaches the control that has the focus and no further.
pub fn escapes(view: impl IntoView, close: impl Fn() + 'static) -> impl IntoView {
    view.into_view().on_event(EventListener::KeyDown, move |e| match e {
        Event::KeyDown(k) if k.key.logical_key == Key::Named(NamedKey::Escape) => {
            close();
            EventPropagation::Stop
        }
        _ => EventPropagation::Continue,
    })
}

/// A bar over the input (the plan's, the goal's, a command's with no time limit): its look.
pub fn bar(t: Theme, s: Style) -> Style {
    let c = t.get();
    s.padding_horiz(10.0).padding_vert(5.0).border_radius(look::R_LG).background(c.widget).font_size(12.0).color(c.fg)
}

/// The bars over the input, as their place holds them: the plan, the goal, the commands running with no time
/// limit, and what other parts add.
fn bars(ui: Ui, send: &Send) -> Option<floem::AnyView> {
    slots::column(ui, send, slots::Slot::Bars).map(|bars| {
        // In the box's column: as wide as it, centred with it.
        let bars = bars.style(|s| s.gap(6.0).padding_horiz(12.0).width_full().max_width(look::COLUMN + 24.0));
        floem::views::container(bars).style(|s| s.width_full().justify_center()).into_any()
    })
}

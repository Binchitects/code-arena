//! Workflow and Coding mode: two layouts of one workbench. Workflow has the chat first and the Automation view
//! shown; Coding is VS Code's. A switch swaps only the layout (where the views are, the groups hidden, the parts'
//! sizes, `Ui::layout_state`): what is open, the draft, the turn, the jobs and the terminals stay as they are. The
//! folder's mode and each mode's layout are kept by the session (`workbench_mode` and `view_layouts` in `state`); the
//! window holds the layouts of the modes not shown, so a switch is made at once, here, and the session told.
//!
//! What every part has (`register`, `take`) is said in `ext.rs`.

use std::collections::HashMap;

use floem::IntoView;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith};
use floem::style::CursorStyle;
use floem::views::{Decorators, h_stack, label};
use serde_json::{Value, json};

use crate::commands::{self, command};
use crate::dock::Dock;
use crate::ext::State;
use crate::icons::icon;
use crate::state::{Send, Ui};
use crate::statusbar::{self, Side};
use crate::widgets::tip::tooltip;

pub const WORKFLOW: &str = "workbench.action.switchToWorkflowMode";
pub const CODING: &str = "workbench.action.switchToCodingMode";
pub const TOGGLE: &str = "workbench.action.toggleWorkbenchMode";

/// The workbench's mode (the permission mode is another thing: `Ui::mode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    Workflow,
    Coding,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Workflow => "workflow",
            Mode::Coding => "coding",
        }
    }

    pub fn parse(v: &Value) -> Option<Mode> {
        match v.as_str()? {
            "workflow" => Some(Mode::Workflow),
            "coding" => Some(Mode::Coding),
            _ => None,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Mode::Workflow => "Workflow",
            Mode::Coding => "Coding",
        }
    }

    fn other(self) -> Mode {
        match self {
            Mode::Workflow => Mode::Coding,
            Mode::Coding => Mode::Workflow,
        }
    }
}

#[derive(Clone, Copy)]
struct Bench {
    now: RwSignal<Mode>,
    /// The layouts of the modes not shown, as `Ui::layout_state` gives them.
    others: RwSignal<HashMap<Mode, Value>>,
    /// The switches this window told the session of and it has not answered yet: every face is told each one, this
    /// window too, so an answer while a later switch is still asked is an old one, not followed.
    asked: RwSignal<u32>,
}

impl State for Bench {
    fn new(ui: Ui) -> Self {
        Bench {
            now: ui.scope.create_rw_signal(Mode::Coding),
            others: ui.scope.create_rw_signal(HashMap::new()),
            asked: ui.scope.create_rw_signal(0),
        }
    }
}

/// The mode shown.
pub fn now(ui: Ui) -> Mode {
    ui.state::<Bench>().now.get_untracked()
}

/// The mode's first layout, with the views that are in the window.
pub fn first_dock(ui: Ui) -> Dock {
    match now(ui) {
        Mode::Workflow => Dock::workflow(&crate::layout::ready()),
        Mode::Coding => Dock::default(),
    }
}

/// The mode switched to, here and at once: the leaving layout kept (for this mode, and by the session under its
/// mode), the coming one put in place. `tell`: the session is told (not when it is the one that said).
fn switch(ui: Ui, to: Mode, send: &Send, tell: bool) {
    let me = ui.state::<Bench>();
    let from = me.now.get_untracked();
    if from == to {
        return;
    }
    if ui.loaded.get_untracked() {
        send(json!({"type": "keep_view_state", "state": ui.view_state()}));
    }
    let leaving = ui.layout_state();
    let mut coming = Value::Null;
    me.others.update(|o| {
        o.insert(from, leaving);
        coming = o.remove(&to).unwrap_or(Value::Null);
    });
    me.now.set(to);
    ui.restore_layout(&coming);
    // A layout kept that draws no content (the chat hidden with no tab, Zen mode) is not left so.
    ui.keep_content_shown();
    if tell {
        me.asked.update(|n| *n += 1);
        send(json!({"type": "workbench_mode", "mode": to.name()}));
    }
}

pub fn register(_ui: Ui, _send: &Send) {
    let is = |m: Mode| move |ui: Ui| now(ui) == m;
    commands::add(
        command(WORKFLOW, "View", "Switch to Workflow Mode", |ui, send| switch(ui, Mode::Workflow, send, true))
            .when(is(Mode::Coding)),
    );
    commands::add(
        command(CODING, "View", "Switch to Coding Mode", |ui, send| switch(ui, Mode::Coding, send, true))
            .when(is(Mode::Workflow)),
    );
    commands::add(command(TOGGLE, "View", "Toggle Workflow and Coding Mode", |ui, send| {
        switch(ui, now(ui).other(), send, true)
    }));
    {
        use crate::menus::{Menu, VIEW, add, item};
        add(Menu::TitleBar(VIEW), item(TOGGLE).title("Workflow or Coding Mode").group("2_parts").order(-3));
    }
    // The visible switch: the mode shown, and a click for the other.
    statusbar::add("status.workbenchMode", Side::Left, 95, |ui, send| {
        let t = ui.colors;
        let me = ui.state::<Bench>();
        let item =
            h_stack((icon("layout", statusbar::ICON), label(move || format!("{} Mode", me.now.with(|m| m.title())))))
                .style(|s| s.gap(4.0).items_center())
                .on_click_stop(move |_| switch(ui, now(ui).other(), &send, true));
        tooltip(item, move || label(move || format!("Switch to {} Mode", me.now.with(|m| m.other().title()))))
            .style(move |s| statusbar::item(t, s).cursor(CursorStyle::Pointer))
            .into_any()
    });
}

pub fn take(ui: Ui, m: &Value, send: &Send) -> bool {
    match m["type"].as_str().unwrap_or("") {
        "state" => {
            let to = Mode::parse(&m["workbench_mode"]).unwrap_or(Mode::Coding);
            let me = ui.state::<Bench>();
            // A switch not answered before this (a reconnect) is answered by it.
            me.asked.set(0);
            if ui.loaded.get_untracked() {
                // Another face chose while this one was away: its layout is the one sent.
                if to != me.now.get_untracked() {
                    me.others.update(|o| {
                        o.insert(to, m["view_state"].clone());
                    });
                    switch(ui, to, send, false);
                }
                return false;
            }
            // The first look: the window's own `restore` puts the mode's layout in place, by the mode set here.
            let others = m["view_layouts"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(k, v)| Some((Mode::parse(&json!(k))?, v.clone())))
                .filter(|(k, _)| *k != to)
                .collect();
            me.others.set(others);
            me.now.set(to);
            if let Some(why) = m["view_state_problem"].as_str() {
                crate::widgets::toast::warning(ui, why);
            }
        }
        "workbench_mode" => {
            let asked = ui.state::<Bench>().asked;
            if asked.get_untracked() > 0 {
                asked.update(|n| *n -= 1);
            }
            // The last answer is the session's mode, followed (it is the one shown, unless another face chose).
            if let Some(to) = Mode::parse(&m["mode"]).filter(|_| asked.get_untracked() == 0) {
                switch(ui, to, send, false);
            }
        }
        _ => {}
    }
    false
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;
    use crate::layout::View;

    fn window() -> (Ui, Send, Rc<RefCell<Vec<Value>>>) {
        let ui = Ui::new();
        let said = Rc::new(RefCell::new(Vec::new()));
        let send: Send = {
            let to = said.clone();
            Rc::new(move |v: Value| to.borrow_mut().push(v))
        };
        register(ui, &send);
        (ui, send, said)
    }

    #[test]
    fn in_workflow_mode_the_chat_takes_the_room_and_the_editors_area_is_there_only_with_a_tab() {
        use crate::dock::{EDITOR, Place};
        let (ui, send, _) = window();
        let state = json!({"type": "state", "workbench_mode": "coding", "view_state": {}, "view_layouts": {}});
        ui.take(&state, &send);
        // Coding: the editor's area is the centre, drawn with no tab (its welcome).
        assert!(!ui.editor_idle() && !ui.hidden(EDITOR));
        assert!(commands::run(ui, &send, TOGGLE));
        let chat = ui.dock.with_untracked(|d| d.group_of(View::Agent)).expect("the chat");
        assert_eq!(ui.dock.with_untracked(|d| d.centre), chat);
        // No tab: the editor's area keeps no room; a file opened shows it, its last tab closed hides it again.
        assert!(ui.editor_idle() && ui.hidden(EDITOR));
        ui.take(&json!({"type": "file", "path": "a.rs", "text": "a", "modified": 1}), &send);
        assert!(!ui.editor_idle() && !ui.hidden(EDITOR));
        ui.close_now("a.rs");
        assert!(ui.editor_idle() && ui.hidden(EDITOR));
        // Nothing of it is kept: the person's own hiding is what the layout keeps.
        assert_eq!(ui.layout_state()["hidden"], json!([]));
        // A layout the person chose is kept as chosen: the editor's area moved to the centre is drawn there, empty.
        crate::layout_commands::move_pane(ui, EDITOR, Place::Centre);
        assert!(!ui.editor_idle() && !ui.hidden(EDITOR));
        let chosen = ui.layout_state();
        assert!(commands::run(ui, &send, TOGGLE));
        assert!(commands::run(ui, &send, TOGGLE));
        assert_eq!(ui.dock.with_untracked(|d| d.centre), EDITOR, "{chosen}");
        // A Workflow layout kept by 1.6 (no centre): the chat is its centre.
        let mut old = chosen.clone();
        old["dock"].as_object_mut().expect("a dock").remove("centre");
        ui.restore_layout(&old);
        assert_eq!(ui.dock.with_untracked(|d| d.centre), chat);
        // Back in Coding mode: as it was, the editor's area the centre.
        assert!(commands::run(ui, &send, TOGGLE));
        assert_eq!(ui.dock.with_untracked(|d| d.centre), EDITOR);
        assert!(!ui.editor_idle());
    }

    #[test]
    fn a_switch_swaps_only_the_layout_and_back_gives_each_modes_own() {
        crate::layout::also_ready(&[View::Automation]);
        let (ui, send, said) = window();
        let state = json!({"type": "state", "workbench_mode": "coding", "view_state": {}, "view_layouts": {}});
        ui.take(&state, &send);
        ui.loaded.set(true);
        assert_eq!(now(ui), Mode::Coding);
        assert_eq!(ui.dock.get_untracked(), Dock::default());
        // Coding's layout changed: the panel hidden, the side bar wider. What is open is the modes' both.
        ui.toggle_group_of(View::Terminal);
        ui.size(2).set(333.0);
        ui.draft.set("next".into());
        let coding = ui.layout_state();
        said.borrow_mut().clear();
        assert!(commands::run(ui, &send, TOGGLE));
        assert_eq!(now(ui), Mode::Workflow);
        // The leaving look kept for coding first, then the session told.
        let told: Vec<Value> = said.borrow().clone();
        assert_eq!(told.len(), 2, "{told:?}");
        assert_eq!(told[0]["type"], "keep_view_state");
        assert_eq!(told[0]["state"]["workbench_mode"], "coding");
        assert_eq!(told[0]["state"]["hidden"], coding["hidden"]);
        assert_eq!(told[1], json!({"type": "workbench_mode", "mode": "workflow"}));
        // Workflow's first layout, nothing hidden, the first sizes; the draft as it was.
        assert_eq!(ui.dock.get_untracked(), Dock::workflow(&crate::layout::ready()));
        assert!(ui.hidden.get_untracked().is_empty());
        assert_eq!(ui.size(2).get_untracked(), crate::dock::first_size(2));
        assert_eq!(ui.draft.get_untracked(), "next");
        assert_eq!(ui.view_state()["workbench_mode"], "workflow");
        // Back: coding's own layout again.
        ui.size(5).set(500.0);
        assert!(commands::run(ui, &send, CODING));
        assert_eq!(now(ui), Mode::Coding);
        let back = ui.layout_state();
        assert_eq!(
            (&back["dock"], &back["hidden"], &back["sizes"]["2"]),
            (&coding["dock"], &coding["hidden"], &json!(333.0))
        );
        assert_eq!(ui.size(5).get_untracked(), crate::dock::first_size(5), "workflow's size not carried over");
        // The session's answers to this window's two switches; then its word that another face chose: switched, the
        // session not told again.
        ui.take(&json!({"type": "workbench_mode", "mode": "workflow"}), &send);
        ui.take(&json!({"type": "workbench_mode", "mode": "coding"}), &send);
        assert_eq!(now(ui), Mode::Coding);
        said.borrow_mut().clear();
        ui.take(&json!({"type": "workbench_mode", "mode": "workflow"}), &send);
        assert_eq!(now(ui), Mode::Workflow);
        assert_eq!(ui.size(5).get_untracked(), 500.0, "workflow's own sizes");
        assert!(said.borrow().iter().all(|m| m["type"] != "workbench_mode"), "{:?}", said.borrow());
        // Back after the session was away, another face having chosen coding: its kept look is the one put in place.
        let kept = Dock::default().docked(View::Search, crate::dock::EDITOR, crate::dock::Side::Bottom).to_json();
        let again =
            json!({"type": "state", "workbench_mode": "coding", "view_state": {"dock": kept, "sizes": {"2": 250.0}}});
        ui.take(&again, &send);
        assert_eq!(now(ui), Mode::Coding);
        assert_eq!((ui.dock.get_untracked().to_json(), ui.size(2).get_untracked()), (kept, 250.0));
        assert!(said.borrow().iter().all(|m| m["type"] != "workbench_mode"), "{:?}", said.borrow());
        crate::layout::also_ready(&[]);
    }

    #[test]
    fn a_switch_in_zen_mode_stays_in_it_and_keeps_each_modes_own_hidden_groups() {
        crate::layout::also_ready(&[View::Automation]);
        let (ui, send, said) = window();
        ui.take(&json!({"type": "state", "workbench_mode": "coding", "view_state": {}, "view_layouts": {}}), &send);
        ui.loaded.set(true);
        ui.toggle_group_of(View::Terminal);
        let panel = ui.dock.with_untracked(crate::layout_commands::panel_group).expect("a panel");
        assert_eq!(ui.layout_state()["hidden"], json!([panel]));
        crate::layout_commands::toggle_zen(ui);
        said.borrow_mut().clear();
        assert!(commands::run(ui, &send, TOGGLE));
        // Still in Zen, every group of workflow's layout hidden; what is kept for workflow is its own (none hidden).
        assert!(crate::layout_commands::in_zen(ui));
        assert_eq!(ui.hidden.get_untracked(), ui.dock.with_untracked(crate::layout_commands::zen_hidden));
        assert_eq!(said.borrow()[0]["state"]["hidden"], json!([panel]), "coding's kept as it was before Zen");
        let flow = ui.view_state();
        assert_eq!((&flow["workbench_mode"], &flow["hidden"]), (&json!("workflow"), &json!([])));
        // Out of Zen, workflow's own; back, coding's.
        crate::layout_commands::toggle_zen(ui);
        assert!(ui.hidden.get_untracked().is_empty());
        assert!(commands::run(ui, &send, CODING));
        assert_eq!(ui.hidden.get_untracked(), [panel].into());
        crate::layout::also_ready(&[]);
    }

    #[test]
    fn the_answer_to_an_older_switch_of_this_window_is_not_followed_and_the_last_one_is() {
        crate::layout::also_ready(&[View::Automation]);
        let (ui, send, said) = window();
        ui.take(&json!({"type": "state", "workbench_mode": "coding", "view_state": {}, "view_layouts": {}}), &send);
        ui.loaded.set(true);
        assert!(commands::run(ui, &send, TOGGLE));
        assert!(commands::run(ui, &send, TOGGLE));
        assert_eq!(now(ui), Mode::Coding);
        said.borrow_mut().clear();
        // The first answer comes while coding is shown again: the layout stays, nothing more is kept.
        ui.take(&json!({"type": "workbench_mode", "mode": "workflow"}), &send);
        assert_eq!(now(ui), Mode::Coding);
        assert!(said.borrow().is_empty(), "{:?}", said.borrow());
        ui.take(&json!({"type": "workbench_mode", "mode": "coding"}), &send);
        assert_eq!(now(ui), Mode::Coding);
        // Then another face's choice is followed.
        ui.take(&json!({"type": "workbench_mode", "mode": "workflow"}), &send);
        assert_eq!(now(ui), Mode::Workflow);
        // A switch the session never answered (it was away): its next `state` answers it.
        assert!(commands::run(ui, &send, CODING));
        ui.take(&json!({"type": "state", "workbench_mode": "coding", "view_state": {}}), &send);
        ui.take(&json!({"type": "workbench_mode", "mode": "workflow"}), &send);
        assert_eq!(now(ui), Mode::Workflow);
        crate::layout::also_ready(&[]);
    }

    #[test]
    fn the_first_look_is_the_folders_mode_with_its_layout_and_a_look_not_used_is_told() {
        crate::layout::also_ready(&[View::Automation]);
        let (ui, send, _) = window();
        let coding = Dock::default().docked(View::Search, crate::dock::EDITOR, crate::dock::Side::Bottom).to_json();
        let state = json!({"type": "state", "workbench_mode": "workflow", "view_state": {"draft": "hi"},
                           "view_layouts": {"coding": {"dock": coding}},
                           "view_state_problem": "The layout kept for this folder could not be used."});
        ui.take(&state, &send);
        assert_eq!(now(ui), Mode::Workflow);
        assert_eq!(ui.dock.get_untracked(), Dock::workflow(&crate::layout::ready()), "workflow's first layout");
        assert_eq!(crate::widgets::toast::count(ui), 1, "told");
        ui.loaded.set(true);
        assert!(commands::run(ui, &send, CODING));
        assert_eq!(ui.dock.get_untracked().to_json(), coding, "coding's kept layout");
        // Reset View Locations: the mode's own first layout.
        assert!(commands::run(ui, &send, WORKFLOW));
        ui.reset_dock();
        assert_eq!(ui.dock.get_untracked(), Dock::workflow(&crate::layout::ready()));
        crate::layout::also_ready(&[]);
    }

    /// Every way into a switch: the mode it starts in, a file open or not, Zen mode, the chat (Workflow's centre) or
    /// the editor's area hidden by the person; then several switches in a row, the second asked before the first's
    /// answer. After each the content is drawn, and a tab can still be closed.
    #[test]
    fn no_switch_of_mode_in_any_state_leaves_the_content_not_drawn() {
        crate::layout::also_ready(&[View::Automation]);
        let mut cells = 0;
        for start in ["coding", "workflow"] {
            for tab in [false, true] {
                for zen in [false, true] {
                    for hide in 0..4 {
                        let (ui, send, _) = window();
                        ui.take(&json!({"type": "state", "workbench_mode": start, "view_state": {}}), &send);
                        ui.loaded.set(true);
                        if tab {
                            ui.take(&json!({"type": "file", "path": "a.rs", "text": "a", "modified": 1}), &send);
                        }
                        // What the person hid in this mode: nothing, the chat's group, the editor's area, both.
                        let chat = ui.dock.with_untracked(|d| d.group_of(View::Agent)).expect("the chat");
                        ui.hidden.update(|h| {
                            if hide & 1 != 0 {
                                h.insert(chat);
                            }
                            if hide & 2 != 0 {
                                h.insert(crate::dock::EDITOR);
                            }
                        });
                        if zen {
                            crate::layout_commands::toggle_zen(ui);
                        }
                        for n in 0..4 {
                            assert!(commands::run(ui, &send, TOGGLE));
                            let at = format!("start {start} tab {tab} zen {zen} hide {hide} after {} switches", n + 1);
                            assert!(ui.content_shown(), "the content is not drawn: {at}");
                            cells += 1;
                        }
                        if tab {
                            ui.close_now("a.rs");
                            assert!(ui.content_shown(), "after the tab closed: start {start} zen {zen} hide {hide}");
                        }
                    }
                }
            }
        }
        assert_eq!(cells, 128);
        crate::layout::also_ready(&[]);
    }

    #[test]
    fn closing_the_last_tab_in_zen_mode_in_workflow_mode_leaves_the_chat_and_a_layout_kept_with_it_hidden_gives_it_back()
     {
        crate::layout::also_ready(&[View::Automation]);
        let (ui, send, _) = window();
        ui.take(&json!({"type": "state", "workbench_mode": "coding", "view_state": {}}), &send);
        ui.loaded.set(true);
        crate::layout_commands::toggle_zen(ui);
        assert!(commands::run(ui, &send, TOGGLE));
        let chat = ui.dock.with_untracked(|d| d.group_of(View::Agent)).expect("the chat");
        assert!(!ui.hidden.get_untracked().contains(&chat), "Zen mode keeps the centre");
        assert!(ui.content_shown());
        // A Workflow layout kept with the chat hidden and no tab: the switch to it shows the chat.
        let mut kept = ui.layout_state();
        kept["hidden"] = json!([chat]);
        assert!(commands::run(ui, &send, CODING));
        ui.state::<Bench>().others.update(|o| {
            o.insert(Mode::Workflow, kept);
        });
        crate::layout_commands::toggle_zen(ui);
        assert!(commands::run(ui, &send, WORKFLOW));
        assert!(ui.content_shown());
        assert!(!ui.hidden(chat));
        crate::layout::also_ready(&[]);
    }
}

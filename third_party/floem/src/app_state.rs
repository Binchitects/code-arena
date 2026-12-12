use std::cell::Cell;
use std::collections::{HashMap, HashSet};

use floem_winit::window::CursorIcon;
use peniko::kurbo::{Point, Size};
use taffy::{AvailableSpace, NodeId};

use crate::{
    context::{DragState, FrameUpdate, InteractionState},
    event::{Event, EventListener},
    id::ViewId,
    inspector::CaptureState,
    menu::Menu,
    responsive::{GridBreakpoints, ScreenSizeBp},
    style::{CursorStyle, Style, StyleClassRef, StyleSelector},
    view_storage::VIEW_STORAGE,
};

/// Encapsulates and owns the global state of the application,
pub struct AppState {
    /// keyboard focus
    pub(crate) focus: Option<ViewId>,
    pub(crate) prev_focus: Option<ViewId>,
    /// when a view is active, it gets mouse event even when the mouse is
    /// not on it
    pub(crate) active: Option<ViewId>,
    pub(crate) root_view_id: ViewId,
    pub(crate) root: Option<NodeId>,
    pub(crate) root_size: Size,
    pub(crate) scale: f64,
    pub(crate) scheduled_updates: Vec<FrameUpdate>,
    pub(crate) request_compute_layout: bool,
    pub(crate) request_paint: bool,
    pub(crate) disabled: HashSet<ViewId>,
    pub(crate) keyboard_navigable: HashSet<ViewId>,
    /// Code Arena: the keyboard navigable views a press does not give the keys (`ViewId::tab_focusable`).
    pub(crate) tab_only: HashSet<ViewId>,
    /// Code Arena: the views asked to give the keys to the first view in them that may take them
    /// (`ViewId::request_focus_within`), resolved once the window is styled (a view just shown may take them).
    pub(crate) focus_within: Vec<ViewId>,
    pub(crate) draggable: HashSet<ViewId>,
    pub(crate) dragging: Option<DragState>,
    pub(crate) drag_start: Option<(ViewId, Point)>,
    pub(crate) dragging_over: HashSet<ViewId>,
    pub(crate) screen_size_bp: ScreenSizeBp,
    pub(crate) grid_bps: GridBreakpoints,
    pub(crate) clicking: HashSet<ViewId>,
    pub(crate) hovered: HashSet<ViewId>,
    /// This keeps track of all views that have an animation,
    /// regardless of the status of the animation
    pub(crate) cursor: Option<CursorStyle>,
    pub(crate) last_cursor: CursorIcon,
    pub(crate) last_cursor_location: Point,
    pub(crate) keyboard_navigation: bool,
    pub(crate) window_menu: HashMap<usize, Box<dyn Fn()>>,
    pub(crate) context_menu: HashMap<usize, Box<dyn Fn()>>,

    /// This is set if we're currently capturing the window for the inspector.
    pub(crate) capture: Option<CaptureState>,
}

impl AppState {
    pub fn new(root_view_id: ViewId) -> Self {
        Self {
            root: None,
            root_view_id,
            focus: None,
            prev_focus: None,
            active: None,
            scale: 1.0,
            root_size: Size::ZERO,
            screen_size_bp: ScreenSizeBp::Xs,
            scheduled_updates: Vec::new(),
            request_paint: false,
            request_compute_layout: false,
            disabled: HashSet::new(),
            keyboard_navigable: HashSet::new(),
            tab_only: HashSet::new(),
            focus_within: Vec::new(),
            draggable: HashSet::new(),
            dragging: None,
            drag_start: None,
            dragging_over: HashSet::new(),
            clicking: HashSet::new(),
            hovered: HashSet::new(),
            cursor: None,
            last_cursor: CursorIcon::Default,
            last_cursor_location: Default::default(),
            keyboard_navigation: false,
            grid_bps: GridBreakpoints::default(),
            window_menu: HashMap::new(),
            context_menu: HashMap::new(),
            capture: None,
        }
    }

    /// This removes a view from the app state.
    pub fn remove_view(&mut self, id: ViewId) {
        let exists = VIEW_STORAGE.with_borrow(|s| s.view_ids.contains_key(id));
        if !exists {
            return;
        }

        let children = id.children();
        for child in children {
            self.remove_view(child);
        }
        let view_state = id.state();

        let cleanup_listener = view_state.borrow().cleanup_listener.clone();
        if let Some(action) = cleanup_listener {
            action();
        }

        let node = view_state.borrow().node;
        drop(view_state);
        {
            let taffy = id.taffy();
            let mut taffy = taffy.borrow_mut();

            let children = taffy.children(node);
            if let Ok(children) = children {
                for child in children {
                    let _ = taffy.remove(child);
                }
            }
            let _ = taffy.remove(node);
        }
        // Code Arena: the layout tree is let go first, as `remove` drops the view and its state, and a view's
        // `Drop` may reach the layout tree.
        id.remove();
        self.disabled.remove(&id);
        self.keyboard_navigable.remove(&id);
        self.tab_only.remove(&id);
        self.draggable.remove(&id);
        self.dragging_over.remove(&id);
        self.clicking.remove(&id);
        self.hovered.remove(&id);
        self.clicking.remove(&id);
        if self.focus == Some(id) {
            self.focus = None;
        }
        if self.prev_focus == Some(id) {
            self.prev_focus = None;
        }

        if self.active == Some(id) {
            self.active = None;
        }
    }

    pub(crate) fn can_focus(&self, id: ViewId) -> bool {
        self.keyboard_navigable.contains(&id) && !self.is_disabled(&id) && !id.is_hidden_recursive()
    }

    /// Code Arena: whether a press on a view gives it the keys.
    pub(crate) fn takes_press_focus(&self, id: ViewId) -> bool {
        self.keyboard_navigable.contains(&id) && !self.tab_only.contains(&id)
    }

    pub fn is_hovered(&self, id: &ViewId) -> bool {
        self.hovered.contains(id)
    }

    pub fn is_disabled(&self, id: &ViewId) -> bool {
        self.disabled.contains(id)
    }

    pub fn is_focused(&self, id: &ViewId) -> bool {
        self.focus.map(|f| &f == id).unwrap_or(false)
    }

    pub fn is_active(&self, id: &ViewId) -> bool {
        self.active.map(|a| &a == id).unwrap_or(false)
    }

    pub fn is_clicking(&self, id: &ViewId) -> bool {
        self.clicking.contains(id)
    }

    pub fn is_dragging(&self) -> bool {
        self.dragging
            .as_ref()
            .map(|d| d.released_at.is_none())
            .unwrap_or(false)
    }

    pub fn set_root_size(&mut self, size: Size) {
        self.root_size = size;
        self.compute_layout();
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn compute_style(
        &mut self,
        view_id: ViewId,
        view_style: Option<Style>,
        view_interact_state: InteractionState,
        view_class: Option<StyleClassRef>,
        context: &Style,
    ) -> bool {
        let screen_size_bp = self.screen_size_bp;
        let view_state = view_id.state();
        let request_new_frame = view_state.borrow_mut().compute_style(
            view_style,
            view_interact_state,
            screen_size_bp,
            view_class,
            context,
        );
        request_new_frame
    }

    pub fn compute_layout(&mut self) {
        if let Some(root) = self.root {
            let _ = self.root_view_id.taffy().borrow_mut().compute_layout(
                root,
                taffy::prelude::Size {
                    width: AvailableSpace::Definite((self.root_size.width / self.scale) as f32),
                    height: AvailableSpace::Definite((self.root_size.height / self.scale) as f32),
                },
            );
        }
    }

    /// Requests that the style pass will run for `id` on the next frame, and ensures new frame is
    /// scheduled to happen.
    pub fn schedule_style(&mut self, id: ViewId) {
        self.scheduled_updates.push(FrameUpdate::Style(id));
    }

    /// Requests that the layout pass will run for `id` on the next frame, and ensures new frame is
    /// scheduled to happen.
    pub fn schedule_layout(&mut self, id: ViewId) {
        self.scheduled_updates.push(FrameUpdate::Layout(id));
    }

    /// Requests that the paint pass will run for `id` on the next frame, and ensures new frame is
    /// scheduled to happen.
    pub fn schedule_paint(&mut self, id: ViewId) {
        self.scheduled_updates.push(FrameUpdate::Paint(id));
    }

    /// Requests that `compute_layout` will run for `_id` and all direct and indirect children.
    pub fn request_compute_layout_recursive(&mut self, _id: ViewId) {
        self.request_compute_layout = true;
    }

    // `Id` is unused currently, but could be used to calculate damage regions.
    pub fn request_paint(&mut self, _id: ViewId) {
        self.request_paint = true;
    }

    pub(crate) fn update_active(&mut self, id: ViewId) {
        if self.active.is_some() {
            // the first update_active wins, so if there's active set,
            // don't do anything.
            return;
        }
        self.active = Some(id);

        // To apply the styles of the Active selector
        if self.has_style_for_sel(id, StyleSelector::Active) {
            id.request_style();
        }
    }

    pub(crate) fn update_screen_size_bp(&mut self, size: Size) {
        let bp = self.grid_bps.get_width_bp(size.width);
        self.screen_size_bp = bp;
    }

    pub(crate) fn clear_focus(&mut self) {
        if let Some(old_id) = self.focus {
            // To remove the styles applied by the Focus selector
            if self.has_style_for_sel(old_id, StyleSelector::Focus)
                || self.has_style_for_sel(old_id, StyleSelector::FocusVisible)
            {
                old_id.request_style();
            }
        }

        if self.focus.is_some() {
            self.prev_focus = self.focus;
        }
        self.focus = None;
    }

    pub(crate) fn update_focus(&mut self, id: ViewId, keyboard_navigation: bool) {
        if self.focus.is_some() {
            return;
        }

        self.focus = Some(id);
        self.keyboard_navigation = keyboard_navigation;

        if self.has_style_for_sel(id, StyleSelector::Focus)
            || self.has_style_for_sel(id, StyleSelector::FocusVisible)
        {
            id.request_style();
        }
    }

    pub(crate) fn has_style_for_sel(&mut self, id: ViewId, selector_kind: StyleSelector) -> bool {
        let view_state = id.state();
        let view_state = view_state.borrow();

        view_state.has_style_selectors.has(selector_kind)
            || (selector_kind == StyleSelector::Dragging && view_state.dragging_style.is_some())
    }

    pub(crate) fn update_context_menu(&mut self, menu: &mut Menu) {
        if let Some(action) = menu.item.action.take() {
            self.context_menu.insert(menu.item.id as usize, action);
        }
        for child in menu.children.iter_mut() {
            match child {
                crate::menu::MenuEntry::Separator => {}
                crate::menu::MenuEntry::Item(item) => {
                    if let Some(action) = item.action.take() {
                        self.context_menu.insert(item.id as usize, action);
                    }
                }
                crate::menu::MenuEntry::SubMenu(m) => {
                    self.update_context_menu(m);
                }
            }
        }
    }

    /// Code Arena: each view asked for with `ViewId::request_focus_within`, in turn: the first view in it (itself
    /// first, then its children in order, depth first) that may take the keys gets them; what is hidden is passed
    /// over whole. None may: the view that has them gives them up (to the window).
    pub(crate) fn resolve_focus_within(&mut self) {
        for id in std::mem::take(&mut self.focus_within) {
            let mut todo = if id.is_hidden_recursive() { Vec::new() } else { vec![id] };
            let mut found = None;
            while let Some(v) = todo.pop() {
                if v.style_has_hidden() {
                    continue;
                }
                if self.can_focus(v) {
                    found = Some(v);
                    break;
                }
                todo.extend(v.children().into_iter().rev());
            }
            if self.focus != found {
                let old = self.focus;
                match found {
                    Some(new) => {
                        // A key asked for it (Tab out of the box, F6): its ring shows, as with Tab's own move,
                        // whatever the last press of the pointer left.
                        self.focus = Some(new);
                        self.keyboard_navigation = true;
                    }
                    None => self.clear_focus(),
                }
                self.focus_changed(old, self.focus);
            }
        }
    }

    /// Code Arena: this window given the keys (`yes`) or left: the view that has them (`action::focused_view`) is
    /// the one this window keeps them in, or none once it lost them. Floem keeps them per window, and a window gone
    /// back to does not change its own (Alt+Tab, a press on the view that has them).
    pub(crate) fn window_focused(&self, yes: bool) {
        FOCUSED.with(|f| {
            if yes {
                f.set(self.focus);
            } else if f.get().is_some() && f.get() == self.focus {
                f.set(None);
            }
        });
    }

    pub(crate) fn focus_changed(&mut self, old: Option<ViewId>, new: Option<ViewId>) {
        // Code Arena: which view has the keys, for the app to ask (`action::focused_view`).
        FOCUSED.with(|f| match new {
            Some(id) => f.set(Some(id)),
            None if f.get() == old => f.set(None),
            None => {}
        });
        if let Some(id) = new {
            // To apply the styles of the Focus selector
            if self.has_style_for_sel(id, StyleSelector::Focus)
                || self.has_style_for_sel(id, StyleSelector::FocusVisible)
            {
                id.request_style_recursive();
            }
            id.apply_event(&EventListener::FocusGained, &Event::FocusGained);
            id.scroll_to(None);
        }

        if let Some(old_id) = old {
            // To remove the styles applied by the Focus selector
            if self.has_style_for_sel(old_id, StyleSelector::Focus)
                || self.has_style_for_sel(old_id, StyleSelector::FocusVisible)
            {
                old_id.request_style_recursive();
            }
            old_id.apply_event(&EventListener::FocusLost, &Event::FocusLost);
        }
    }
}

thread_local! {
    /// Code Arena: the view that was last given the keys in any of the app's windows (none once it lost them).
    pub(crate) static FOCUSED: Cell<Option<ViewId>> = const { Cell::new(None) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Style;

    // Code Arena: a button is on Tab's way but a press leaves the keys with the part it is in.
    #[test]
    fn a_press_gives_no_keys_to_a_view_only_tab_reaches() {
        let root = ViewId::new();
        let (part, button) = (node(Some(root)), node(Some(root)));
        let mut state = AppState::new(root);
        state.keyboard_navigable.extend([part, button]);
        state.tab_only.insert(button);
        assert!(state.takes_press_focus(part) && !state.takes_press_focus(button));
        assert!(state.can_focus(button));
    }

    /// A view under `parent` (none: a root), with no view drawn for it: enough for the focus to walk.
    fn node(parent: Option<ViewId>) -> ViewId {
        let id = ViewId::new();
        if let Some(p) = parent {
            id.set_parent(p);
            let mut kids = p.children();
            kids.push(id);
            p.set_children_ids(kids);
        }
        id
    }

    #[test]
    fn the_keys_go_to_the_first_view_within_that_takes_them_past_what_is_hidden() {
        // root ─ part ─┬─ hidden ─ input_a
        //              ├─ group ─ input_b
        //              └─ input_c
        let root = node(None);
        let part = node(Some(root));
        let hidden = node(Some(part));
        let input_a = node(Some(hidden));
        let group = node(Some(part));
        let input_b = node(Some(group));
        let input_c = node(Some(part));
        hidden.state().borrow_mut().combined_style = Style::new().hide();
        let mut state = AppState::new(root);
        state.keyboard_navigation = false;
        state.keyboard_navigable.extend([input_a, input_b, input_c]);

        state.focus_within.push(part);
        state.resolve_focus_within();
        assert_eq!(state.focus, Some(input_b), "the hidden one passed over, depth first");
        assert!(state.keyboard_navigation, "its ring shows after a press of the pointer too");
        assert_eq!(FOCUSED.with(Cell::get), Some(input_b));
        assert!(state.focus_within.is_empty());

        // Its first one disabled: the next in order.
        state.disabled.insert(input_b);
        state.focus_within.push(part);
        state.resolve_focus_within();
        assert_eq!(state.focus, Some(input_c));

        // Nothing within takes them: the view that had them gives them up.
        state.focus_within.push(group);
        state.resolve_focus_within();
        assert_eq!(state.focus, None);
        assert_eq!(FOCUSED.with(Cell::get), None);
    }

    #[test]
    fn the_view_with_the_keys_is_the_one_of_the_window_gone_back_to() {
        let (main, other) = (node(None), node(None));
        let (in_main, in_other) = (node(Some(main)), node(Some(other)));
        let mut main_state = AppState::new(main);
        let mut other_state = AppState::new(other);
        main_state.focus = Some(in_main);
        other_state.focus = Some(in_other);
        // The keys in the other window's view (it was given them last).
        FOCUSED.with(|f| f.set(Some(in_other)));
        // Alt+Tab back to the main window, whose view had them all along: it has them again.
        other_state.window_focused(false);
        main_state.window_focused(true);
        assert_eq!(FOCUSED.with(Cell::get), Some(in_main));
        // The main window left for another app: no view of the app has them. A window left after another was given
        // them does not take them from it.
        main_state.window_focused(false);
        assert_eq!(FOCUSED.with(Cell::get), None);
        other_state.window_focused(true);
        main_state.window_focused(false);
        assert_eq!(FOCUSED.with(Cell::get), Some(in_other));
    }

    /// A view that, as it is dropped, reaches the view storage and the layout tree, and says it was dropped.
    struct Reaching {
        id: ViewId,
        dropped: std::rc::Rc<Cell<bool>>,
    }

    impl crate::View for Reaching {
        fn id(&self) -> ViewId {
            self.id
        }
    }

    impl Drop for Reaching {
        fn drop(&mut self) {
            let other = ViewId::new();
            let _ = self.id.children();
            let _ = self.id.parent();
            let _ = self.id.state();
            other.remove();
            let taffy = self.id.taffy();
            let node = taffy.borrow_mut().new_leaf(Default::default()).unwrap();
            let _ = taffy.borrow_mut().remove(node);
            self.dropped.set(true);
        }
    }

    // Code Arena: a removed view is let go, with its state, child list and parent, not kept for ever; a view whose
    // `Drop` reaches the storage or the layout tree is dropped without a panic.
    #[test]
    fn a_removed_tree_leaves_nothing_in_the_view_storage() {
        use crate::views::{container, Decorators};
        use crate::{IntoView, View};

        let root = ViewId::new();
        let mut state = AppState::new(root);
        root.set_children_ids(Vec::new());
        let _ = root.state();
        let before = ViewId::memdiag_stats();
        let dropped = std::rc::Rc::new(Cell::new(false));
        let leaf = Reaching {
            id: ViewId::new(),
            dropped: dropped.clone(),
        };
        let leaf_id = leaf.id;
        let inner = container(leaf).style(|s| s.width(10.0));
        let inner_id = inner.id();
        let outer = container(inner);
        let outer_id = outer.id();
        root.set_children(vec![outer.into_view()]);
        let _ = leaf_id.state();
        let ids = [outer_id, inner_id, leaf_id];
        assert!(ViewId::memdiag_stats()[1] > before[1], "the views are kept while they are there");

        state.remove_view(outer_id);

        assert!(dropped.get(), "the view was dropped as it was removed");
        assert!(root.children().is_empty());
        VIEW_STORAGE.with_borrow(|s| {
            for id in ids {
                assert!(!s.view_ids.contains_key(id));
                assert!(!s.views.contains_key(id), "the view of {id:?}");
                assert!(!s.states.contains_key(id), "the state of {id:?}");
                assert!(!s.children.contains_key(id), "the child list of {id:?}");
                assert!(!s.parent.contains_key(id), "the parent of {id:?}");
                assert!(!s.root.contains_key(id), "the root of {id:?}");
            }
        });
        for id in ids {
            assert!(id.children().is_empty());
            assert_eq!(id.parent(), None);
        }
        let after = ViewId::memdiag_stats();
        assert_eq!(after[..5], before[..5], "ids, views, states, child lists and parents back to before");
        assert_eq!(after[5], before[5], "the layout nodes too");
        assert_eq!(ViewId::memdiag_purge_stale(), [0; 4], "nothing left for a purge");
    }
}

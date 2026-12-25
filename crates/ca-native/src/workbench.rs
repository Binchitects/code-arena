//! VS Code's workbench, region by region at its sizes: the 35 px title bar (the menu, the command center, the layout
//! buttons, the window's buttons), the 48 px activity bar, the side bars with their 35 px titles, the editor group,
//! the panel with its tabs, and the 22 px status bar. Each part is resized by its sash.

use std::cell::Cell;

use floem::action::{minimize_window, toggle_window_maximized};
use floem::event::{Event, EventListener};
use floem::keyboard::{Key, Modifiers, NamedKey};
use floem::peniko::Color;
use floem::reactive::{SignalGet, SignalUpdate, SignalWith};
use floem::style::Position;
use floem::views::{
    Decorators, container, drag_resize_window_area, drag_window_area, dyn_container, dyn_stack, empty, h_stack,
    h_stack_from_iter, label, stack, stack_from_iter, v_stack_from_iter,
};
use floem::window::ResizeDirection;
use floem::{IntoView, ViewId};

use crate::icons::icon;
use crate::layout::View;
use crate::menus::Row;
use crate::state::{Send, Ui};
use crate::widgets::{UI_FONT, action_lit, line};

const MENUS: [&str; 8] = ["File", "Edit", "Selection", "View", "Go", "Run", "Terminal", "Help"];

pub fn view(ui: Ui, send: Send) -> impl IntoView {
    let t = ui.colors;
    let keys = send.clone();
    let (moves, types) = (send.clone(), send.clone());
    // The activity bar, the title bar and the status bar are hidden in Zen mode and full screen (`layout_commands`).
    let bars = move |s: floem::style::Style| s.apply_if(!crate::layout_commands::bars_shown(ui), |s| s.hide());
    let activity = container(crate::activity_bar::view(ui, send.clone())).style(move |s| bars(s.height_full()));
    let body = h_stack((activity, crate::docking::tree(ui, send.clone())))
        .style(|s| s.flex_grow(1.0_f32).flex_basis(0.0).min_height(0.0).width_full());
    // The title bar, the parts' banners under it (`layers.rs`; none: no row), the views, the status bar.
    let title = container(title_bar(ui, send.clone()))
        .style(move |s| s.width_full().apply_if(!crate::layout_commands::title_bar_shown(ui), |s| s.hide()));
    let mut rows = vec![title.into_any()];
    rows.extend(crate::layers::views(ui, &send, crate::layers::Place::Banner));
    rows.push(body.into_any());
    rows.push(container(status_bar(ui, send.clone())).style(move |s| bars(s.width_full())).into_any());
    // Over them: the window's own layers, then the parts', then the strips the window is resized by.
    let mut all = vec![
        v_stack_from_iter(rows).style(|s| s.size_full()).into_any(),
        menu_overlay(ui, send.clone()).into_any(),
        crate::docking::overlay(ui).into_any(),
        crate::docking::ghost(ui).into_any(),
        crate::palette::view(ui, send.clone()).into_any(),
    ];
    all.extend(crate::layers::views(ui, &send, crate::layers::Place::Over));
    all.push(resize_edges().into_any());
    // The root sees every pointer move first, so a tooltip goes once the pointer leaves its part (`widgets/tip.rs`).
    crate::widgets::tip::window(ui.colors, stack_from_iter(all))
        .on_resize(move |r| {
            ui.window.set((r.width(), r.height()));
            // Once the parts are laid out at the window's new size, they are fitted into it.
            crate::docking::fit_soon(ui);
        })
        .on_event_cont(EventListener::PointerMove, move |e| {
            if let Event::PointerMove(p) = e {
                ui.pointer.set((p.pos.x, p.pos.y));
                crate::notify::used(ui, &moves);
            }
        })
        // A key let go, not one pressed: what is typed in an editor or a box never comes here as it is pressed.
        .on_event_cont(EventListener::KeyUp, move |_| {
            crate::scenes::typed(ui);
            crate::notify::used(ui, &types);
        })
        .on_event_cont(EventListener::PointerDown, move |e| {
            if let Event::PointerDown(p) = e {
                ui.pressed_at(p.pos);
            }
        })
        .on_event_cont(EventListener::KeyDown, move |e| {
            if let Event::KeyDown(k) = e {
                key_down(ui, &keys, k, false);
            }
        })
        .style(move |s| {
            let c = t.get();
            rooted(s, &c)
                .color(c.fg)
                .background(c.editor_bg)
                .apply(crate::accessibility::rings(ui, floem::style::Style::new()))
        })
}

/// What the root of every window of the app has but its own colours: the app's font and what lies below in every view
/// ([`hovers`]). A window without it has Floem's own: a box's hint in a grey of one part in eight, which nobody reads.
pub(crate) fn rooted(s: floem::style::Style, c: &crate::colors::Colors) -> floem::style::Style {
    s.size_full().font_family(UI_FONT.clone()).font_size(13.0).apply(hovers(c))
}

/// VS Code's placeholders, in place of Floem's own light ones (for a window's root; the tooltips are
/// `widgets/tip.rs`'s).
pub(crate) fn hovers(c: &crate::colors::Colors) -> floem::style::Style {
    let c = *c;
    floem::style::Style::new()
        .class(floem::views::PlaceholderTextClass, |s| s.color(c.placeholder).font_size(13.0))
        .apply(scrollbars(&c))
}

/// The scroll bars for every scroll view below a window's root, in place of Floem's 16 px light grey ones: a slim
/// slider with round ends, a little in from the edge (VS Code's is square and flush, `docs/plan.md`), in
/// scrollbarSlider.background, lighter under the pointer and while dragged, over no track.
/// Only the slider's own class is styled, never the scroll view's hover, so moving the pointer in or out of a long
/// list does not restyle everything in it.
///
/// A scroll view may also be made smaller than what it holds, as VS Code's (overflow hidden) are: Taffy gives a flex
/// item at least its content's size unless told otherwise, so a scroll view without its own minimum grew as tall
/// as its rows, was cut off by the part around it, and never scrolled (the Explorer's).
pub(crate) fn scrollbars(c: &crate::colors::Colors) -> floem::style::Style {
    use floem::views::scroll::{Handle, HorizontalInset, ScrollClass, ScrollCustomStyle, Track, VerticalInset};
    let c = *c;
    floem::style::Style::new()
        .class(ScrollClass, |s| {
            s.min_width(0.0).min_height(0.0).set(VerticalInset, SCROLLBAR_INSET).set(HorizontalInset, SCROLLBAR_INSET)
        })
        .apply_custom(
            ScrollCustomStyle::new().handle_thickness(SCROLLBAR).handle_rounded(true).handle_background(c.scrollbar),
        )
        .class(Handle, |s| s.hover(|s| s.background(c.scrollbar_hover)).active(|s| s.background(c.scrollbar_active)))
        .class(Track, |s| s.background(Color::TRANSPARENT).hover(|s| s.background(Color::TRANSPARENT)))
}

/// The editor's own: VS Code's 14 px square slider, flush over the overview ruler it is a part of (Floem has one
/// thickness for both bars).
pub(crate) fn editor_scrollbar(s: floem::views::scroll::ScrollCustomStyle) -> floem::views::scroll::ScrollCustomStyle {
    s.handle_thickness(crate::decor::RULER)
        .handle_rounded(false)
        .handle_border_radius(0.0)
        .vertical_track_inset(0.0)
        .horizontal_track_inset(0.0)
}

/// A scroll bar's thickness in lists and trees (the editor's is the overview ruler's), and how far it stands from
/// the edge: together VS Code's 10 px, so what leaves room for a bar still does.
pub(crate) const SCROLLBAR: f64 = 8.0;
pub(crate) const SCROLLBAR_INSET: f64 = 2.0;

/// The ids of the workbench's own commands that other parts name (VS Code's, and the old Code Arena's where only it
/// has the command).
pub const SAVE: &str = "workbench.action.files.save";
pub const CLOSE_EDITOR: &str = "workbench.action.closeActiveEditor";
pub const QUICK_OPEN: &str = "workbench.action.quickOpen";
pub const SHOW_COMMANDS: &str = "workbench.action.showCommands";
pub const TOGGLE_PRIMARY: &str = "workbench.action.toggleSidebarVisibility";
pub const TOGGLE_SECONDARY: &str = "workbench.action.toggleAuxiliaryBar";
pub const TOGGLE_PANEL: &str = "workbench.action.togglePanel";
pub const SHOW_EXPLORER: &str = "workbench.view.explorer";
pub const SHOW_SEARCH: &str = "workbench.view.search";
pub const SHOW_CHANGES: &str = "codeArena.view.changes";
pub const SHOW_OUTLINE: &str = "outline.focus";
pub const SHOW_AGENT: &str = "workbench.action.chat.open";
pub const FOCUS_TERMINAL: &str = "workbench.action.terminal.focus";
pub const TOGGLE_TERMINAL: &str = "workbench.action.terminal.toggleTerminal";
pub const NEW_TERMINAL: &str = "workbench.action.terminal.new";
pub const KILL_TERMINAL: &str = "workbench.action.terminal.kill";
pub const CLEAR_TERMINAL: &str = "workbench.action.terminal.clear";
pub const SELECT_THEME: &str = "workbench.action.selectTheme";
pub const ABOUT: &str = "workbench.action.showAboutDialog";
pub const RESET_VIEWS: &str = "workbench.action.resetViewLocations";
pub const FIND: &str = "actions.find";
pub const QUIT: &str = "workbench.action.quit";

/// The command that puts a view in a window of its own.
pub fn float_command(v: View) -> String {
    format!("codeArena.view.float.{}", v.id())
}

/// The workbench's own commands, menus and status bar items: what the window began with, in the order the palette
/// lists them. Each view's "Show" and "Float" are there only while the view is.
pub fn register(_ui: Ui, _send: &Send) {
    use crate::commands::{add, command};
    use crate::palette::{Mode, open};
    add(command(SAVE, "File", "Save", |ui, send| ui.save(send)).keys("Ctrl+S"));
    add(command(CLOSE_EDITOR, "View", "Close Editor", |ui, _| {
        if let Some(p) = ui.active.get_untracked() {
            ui.close(&p);
        }
    })
    .keys("Ctrl+W"));
    add(command(QUICK_OPEN, "", "Go to File…", |ui, send| open(ui, send, Mode::Files)).keys("Ctrl+P"));
    let toggle = |v: View| move |ui: Ui, _: &Send| ui.toggle_group_of(v);
    let reveal = |v: View| move |ui: Ui, _: &Send| ui.reveal(v);
    add(command(TOGGLE_PRIMARY, "View", "Toggle Primary Side Bar Visibility", toggle(View::Files)).keys("Ctrl+B"));
    add(command(TOGGLE_SECONDARY, "View", "Toggle Secondary Side Bar Visibility", toggle(View::Agent))
        .keys("Ctrl+Alt+B"));
    add(command(TOGGLE_PANEL, "View", "Toggle Panel Visibility", toggle(View::Terminal)).keys("Ctrl+J"));
    add(command(SHOW_EXPLORER, "View", "Show Explorer", reveal(View::Files)).keys("Ctrl+Shift+E"));
    add(command(SHOW_SEARCH, "View", "Show Search", reveal(View::Search)).keys("Ctrl+Shift+F"));
    add(command(SHOW_CHANGES, "View", "Show the Agent's Changes", reveal(View::Changes)));
    add(command(SHOW_OUTLINE, "View", "Show Outline", reveal(View::Outline)));
    add(command(FOCUS_TERMINAL, "Terminal", "Focus Terminal", reveal(View::Terminal)).keys("Ctrl+`"));
    add(command(NEW_TERMINAL, "Terminal", "Create New Terminal", |ui, send| {
        ui.reveal(View::Terminal);
        crate::terminal::new_terminal(ui, send);
    })
    .keys("Ctrl+Shift+`"));
    add(command(KILL_TERMINAL, "Terminal", "Kill the Active Terminal Instance", crate::terminal::kill));
    add(command(CLEAR_TERMINAL, "Terminal", "Clear", crate::terminal::clear));
    add(command(SHOW_AGENT, "View", "Show Agent", reveal(View::Agent)).keys("Ctrl+Alt+I"));
    add(command(SELECT_THEME, "Preferences", "Color Theme", |ui, send| open(ui, send, Mode::Themes))
        .keys("Ctrl+K Ctrl+T"));
    add(command(ABOUT, "Help", "About", |ui, _| ui.message.set(format!("Code Arena {}", env!("CARGO_PKG_VERSION")))));
    // The dock's own commands, as Visual Studio's Window menu has them.
    add(command(RESET_VIEWS, "View", "Reset View Locations", |ui, _| ui.reset_dock()));
    for v in crate::layout::VIEWS {
        add(command(&float_command(v), "View", &format!("Float {}", v.title()), move |ui, _| ui.float(v))
            .when(move |ui| ui.available(v)));
    }
    // Each view the window did not begin with: shown by its command and its key, once it is there.
    for v in crate::layout::VIEWS.into_iter().filter(|v| !v.command().is_empty()) {
        let mut show = command(v.command(), "View", &format!("Show {}", v.title()), reveal(v));
        if !v.keys().is_empty() {
            show = show.keys(v.keys());
        }
        add(show.when(move |ui| ui.available(v)));
    }
    // Commands of a key or of a menu only: not in the palette.
    add(command(SHOW_COMMANDS, "View", "Show All Commands", |ui, send| open(ui, send, Mode::Commands))
        .keys("Ctrl+Shift+P")
        .keys("F1")
        .hidden());
    add(command(FIND, "", "Find", |ui, _| crate::editor::find_show(ui)).keys("Ctrl+F").hidden());
    // After Focus Terminal, so the key they share is this one's: it hides the terminal when it is the view shown.
    add(command(TOGGLE_TERMINAL, "View", "Toggle Terminal", |ui, _| ui.toggle_view(View::Terminal))
        .keys("Ctrl+`")
        .hidden());
    add(command(QUIT, "File", "Exit", |_, _| floem::quit_app()).hidden());
    register_menus();
    register_status();
}

/// The title bar's menus as the window began with them. What is not there yet is dimmed.
fn register_menus() {
    use crate::menus::{EDIT, FILE, GO, HELP, Menu, RUN, SELECTION, TERMINAL, VIEW, add, item, soon};
    let bar = Menu::TitleBar;
    add(bar(FILE), item(SAVE).group("1_save"));
    add(bar(FILE), item(CLOSE_EDITOR).group("2_close"));
    add(bar(FILE), item(QUIT).group("3_exit"));
    add(bar(EDIT), soon("Undo", "Ctrl+Z").group("1_undo"));
    add(bar(EDIT), soon("Redo", "Ctrl+Y").group("1_undo"));
    add(bar(EDIT), soon("Find", "Ctrl+F").group("2_find"));
    add(bar(SELECTION), soon("Select All", "Ctrl+A"));
    // The views: the ones the window began with under the names its menu gave them, the others under their own.
    for (n, v) in crate::layout::VIEWS.into_iter().enumerate() {
        let (command, title) = match v {
            View::Files => (SHOW_EXPLORER, "Explorer"),
            View::Search => (SHOW_SEARCH, "Search"),
            View::Changes => (SHOW_CHANGES, "Changes"),
            View::Outline => (SHOW_OUTLINE, "Outline"),
            View::Agent => (SHOW_AGENT, "Chat"),
            View::Terminal => (FOCUS_TERMINAL, "Terminal"),
            other => (other.command(), other.title()),
        };
        add(bar(VIEW), item(command).title(title).group("1_views").order(n as i32).when(move |ui| ui.available(v)));
    }
    add(bar(VIEW), item(TOGGLE_PRIMARY).title("Primary Side Bar").group("2_parts").order(1));
    add(bar(VIEW), item(TOGGLE_SECONDARY).title("Secondary Side Bar").group("2_parts").order(2));
    add(bar(VIEW), item(TOGGLE_PANEL).title("Panel").group("2_parts").order(3));
    add(bar(VIEW), item(RESET_VIEWS).group("3_reset"));
    add(bar(GO), item(QUICK_OPEN).title("Go to File...").group("3_file_nav"));
    add(bar(RUN), soon("Start Debugging", "F5"));
    add(bar(TERMINAL), soon("New Terminal", "Ctrl+Shift+`"));
    add(bar(HELP), item(ABOUT));
}

/// A key that came to the root of one of the app's windows (the main one, an editor group's or a floating view's:
/// `other`) with no view there to take it: the tooltip goes, and the workbench's keys work. A key pad's key is
/// taken by its own name (Ctrl+Numpad0 is not Ctrl+0).
pub(crate) fn key_down(ui: Ui, send: &Send, k: &floem::keyboard::KeyEvent, other: bool) {
    let pad = crate::accessibility::numpad(&k.key.logical_key, k.key.location);
    key_in(ui, send, pad.as_ref().unwrap_or(&k.key.logical_key), k.modifiers, other);
}

thread_local! {
    /// The view that had the keys in the window (not the main one) the quick input was opened from, given them back
    /// when it closes by a key from there, or when that window is gone back to after it closed (`give_held_back`).
    static HELD: Cell<Option<ViewId>> = const { Cell::new(None) };
}

/// Whether the palette or a quick pick (both in the main window) is open.
fn asking(ui: Ui) -> bool {
    ui.quick.with_untracked(Option::is_some) || crate::widgets::quick::is_open(ui)
}

/// The window `window` come to the front: once the quick input opened from it is closed (in the main window, which
/// had the keys), the view of it that had them before has them again. The view given them, if any.
pub(crate) fn give_held_back(ui: Ui, window: Option<floem::window::WindowId>) -> Option<ViewId> {
    if asking(ui) {
        return None;
    }
    let view = HELD.with(Cell::get).filter(|v| v.window_id() == window)?;
    HELD.with(|h| h.set(None));
    view.request_focus();
    Some(view)
}

/// `key_down` once the key is named. The palette and the quick pick are in the main window: one opened by a key in
/// another window brings the main window to the front. Not every system lets an app do so (Wayland does not), so
/// that window's view gives up the keys, and what comes to its root while the quick input is open is the quick
/// input's, as if typed in its box; once that closes it, the view has the keys again.
pub(crate) fn key_in(ui: Ui, send: &Send, k: &Key, m: Modifiers, other: bool) {
    crate::widgets::tip::hide();
    if other && asking(ui) {
        if crate::widgets::quick::is_open(ui) {
            crate::widgets::quick::key(ui, k, m);
        } else {
            crate::palette::key(ui, send, k, m);
        }
        if !asking(ui)
            && let Some(view) = HELD.with(Cell::take)
        {
            view.request_focus();
        }
        return;
    }
    key(ui, send, k, m);
    if other && asking(ui) {
        HELD.with(|h| h.set(floem::action::focused_view()));
        floem::action::clear_app_focus();
        crate::layout_commands::focus_main_window();
    }
}

/// VS Code's keys for the workbench: the command a key (or a chord of two) is bound to runs; Escape, bound to
/// none, closes what is open over the window.
pub(crate) fn key(ui: Ui, send: &Send, key: &Key, m: Modifiers) {
    crate::layout_commands::key_seen(ui, key, m);
    if crate::layout_commands::zen_escape(ui, key, m) {
        return;
    }
    // An editing command's key does nothing where no editor has the keys (the editor runs it itself).
    if crate::editor::editing::editor_only(key, m) {
        return;
    }
    if crate::commands::press(ui, send, key, m) != crate::commands::Pressed::Free {
        return;
    }
    if matches!(key, Key::Named(NamedKey::Escape)) {
        ui.menu.set(None);
        ui.context.set(None);
        // A drag given up: the view stays where it was.
        ui.drag.set(None);
    }
}

/// The title bar's background and text: titleBar.active* while the window has the keys, titleBar.inactive* while
/// another window has them.
fn title_colors(c: &crate::colors::Colors, active: bool) -> (Color, Color) {
    if active { (c.title_bg, c.title_fg) } else { (c.title_inactive_bg, c.title_inactive_fg) }
}

fn title_bar(ui: Ui, send: Send) -> impl IntoView {
    let t = ui.colors;
    // Whether the window has the keys, for the title bar's colours.
    let active = floem::reactive::create_rw_signal(true);
    let menus = h_stack((dyn_stack(
        || MENUS.into_iter().enumerate().collect::<Vec<_>>(),
        |(n, _)| *n,
        move |(n, name)| {
            label(move || name)
                .on_move(move |p| crate::layout_commands::title_at(n, p.x))
                .on_click_stop(move |_| ui.menu.update(|m| *m = if *m == Some(n) { None } else { Some(n) }))
                .on_event_cont(EventListener::PointerEnter, move |_| {
                    if ui.menu.get_untracked().is_some() {
                        ui.menu.set(Some(n));
                    }
                })
                .style(move |s| {
                    let c = t.get();
                    let open = ui.menu.get() == Some(n);
                    s.padding_horiz(8.0)
                        .height(crate::widgets::look::H_MD)
                        .items_center()
                        .border_radius(crate::widgets::look::R_MD)
                        .font_size(13.0)
                        .selectable(false)
                        .hover(|s| s.background(c.toolbar_hover))
                        .apply_if(open, |s| s.background(c.toolbar_hover))
                })
        },
    )
    .style(|s| s.flex_row().items_center()),));
    let command_center = h_stack((
        icon("search", 16.0),
        label(move || {
            let name = ui.folder.get().rsplit('/').next().unwrap_or("").to_string();
            match crate::remote::host(ui) {
                Some(h) => format!("{name} [SSH: {h}]"),
                None => name,
            }
        })
        .style(|s| s.font_size(12.0)),
    ))
    // VS Code's command center: a click is Quick Open.
    .on_click_stop(move |_| crate::palette::open(ui, &send, crate::palette::Mode::Files))
    .style(move |s| {
        let c = t.get();
        s.gap(6.0)
            .items_center()
            .justify_center()
            .height(crate::widgets::look::H_MD)
            .width_pct(38.0)
            .max_width(600.0)
            .min_width(160.0)
            .border(1.0)
            .border_color(c.command_border)
            .border_radius(crate::widgets::look::R_MD)
            .background(c.command_bg)
            .color(c.command_fg)
            .selectable(false)
            .hover(|s| s.background(c.command_hover))
    });
    // VS Code's layout buttons: the groups holding the Explorer, the Terminal and the Agent shown or hidden.
    let toggle = move |on: &'static str, off: &'static str, v: View| {
        action_lit(t, move || if ui.group_shown(v) { on } else { off }, move || ui.toggle_group_of(v))
    };
    let layout_buttons = h_stack((
        toggle("layout-sidebar-left", "layout-sidebar-left-off", View::Files),
        toggle("layout-panel", "layout-panel-off", View::Terminal),
        toggle("layout-sidebar-right", "layout-sidebar-right-off", View::Agent),
    ))
    .style(|s| s.gap(2.0).items_center().padding_right(8.0));
    let window = |name: &'static str, close: bool, on: std::rc::Rc<dyn Fn()>| {
        container(icon(name, 16.0)).on_click_stop(move |_| on()).style(move |s| {
            let c = t.get();
            let fg = title_colors(&c, active.get()).1;
            s.width(46.0).height_full().items_center().justify_center().color(fg).hover(move |s| {
                if close {
                    s.background(Color::rgb8(0xE8, 0x11, 0x23)).color(Color::WHITE)
                } else {
                    s.background(c.toolbar_hover)
                }
            })
        })
    };
    h_stack((
        container(crate::window_icon::mark(crate::window_icon::MARK_SMALL))
            .style(|s| s.width(35.0).height_full().items_center().justify_center()),
        menus,
        drag_window_area(empty()).style(|s| s.flex_grow(1.0_f32).height_full()),
        command_center,
        drag_window_area(empty()).style(|s| s.flex_grow(1.0_f32).height_full()),
        layout_buttons,
        window("chrome-minimize", false, std::rc::Rc::new(minimize_window)),
        window("chrome-maximize", false, std::rc::Rc::new(toggle_window_maximized)),
        // As File > Exit: what is not saved is kept aside or asked about first (`save.rs`). While the PET is shown,
        // the window is hidden instead and the IDE goes on.
        window(
            "chrome-close",
            true,
            std::rc::Rc::new(move || match ui.out.get_untracked() {
                _ if crate::pet::hides_main(ui) => {}
                Some(send) => {
                    crate::commands::run(ui, &send, QUIT);
                }
                None => floem::quit_app(),
            }),
        ),
    ))
    .on_event_cont(EventListener::WindowGotFocus, move |_| active.set(true))
    .on_event_cont(EventListener::WindowLostFocus, move |_| active.set(false))
    .style(move |s| {
        let c = t.get();
        let (bg, fg) = title_colors(&c, active.get());
        line(s, c.title_border, 'b').height(35.0).width_full().items_center().background(bg).color(fg)
    })
}

/// The open menu, under its title, and a layer behind it that closes it on a click elsewhere. It has the keys while
/// it is open (`layout_commands::menu_key`: the arrows, Enter, Left and Right to the menus beside it).
fn menu_overlay(ui: Ui, send: Send) -> impl IntoView {
    let t = ui.colors;
    let lit = ui.scope.create_rw_signal(None::<usize>);
    dyn_container(
        move || ui.menu.get(),
        move |open| {
            let Some(n) = open else {
                crate::layout_commands::menu_closed(ui);
                return empty().into_any();
            };
            if lit.get_untracked().is_some() {
                lit.set(None);
            }
            let send = send.clone();
            let keys = send.clone();
            let shown = crate::menus::rows(ui, crate::menus::Menu::TitleBar(n));
            let live: Vec<bool> = shown.iter().map(|r| matches!(r, Row::Entry { command: Some(_), .. })).collect();
            // Where the menu's title is, as laid out (before that: the icon's 35 and the titles before it, each its
            // text and 16 of padding).
            let left = crate::layout_commands::title_x(n)
                .unwrap_or_else(|| 35.0 + MENUS[..n].iter().map(|m| m.len() as f64 * 7.4 + 16.0).sum::<f64>());
            let rows = crate::menus::rows(ui, crate::menus::Menu::TitleBar(n));
            let items = dyn_stack(
                move || rows.clone().into_iter().enumerate().collect::<Vec<_>>(),
                |(i, _)| *i,
                move |(i, row): (usize, Row)| {
                    let send = send.clone();
                    let Row::Entry { title, keys, command, .. } = row else {
                        return empty()
                            .style(move |s| {
                                s.height(1.0).margin_vert(4.0).margin_horiz(0.0).background(t.get().menu_separator)
                            })
                            .into_any();
                    };
                    let live = command.is_some();
                    h_stack((
                        label(move || title.clone()).style(|s| s.flex_grow(1.0_f32)),
                        label(move || keys.clone()).style(|s| s.padding_left(30.0)),
                    ))
                    .on_click_stop(move |_| {
                        if let Some(id) = &command {
                            ui.menu.set(None);
                            crate::commands::run(ui, &send, id);
                        }
                    })
                    .style(move |s| {
                        let c = t.get();
                        let s = s
                            .height(crate::widgets::look::ROW_MENU)
                            .items_center()
                            .padding_left(26.0)
                            .padding_right(20.0)
                            .border_radius(crate::widgets::look::R_SM)
                            .margin_horiz(4.0);
                        if live {
                            s.color(c.menu_fg)
                                .hover(|s| s.background(c.menu_selected).color(c.menu_selected_fg))
                                .apply_if(lit.get() == Some(i), |s| {
                                    s.background(c.menu_selected).color(c.menu_selected_fg)
                                })
                        } else {
                            s.color(crate::widgets::mix(c.menu_fg, c.menu_bg, 0.6))
                        }
                    })
                    .into_any()
                },
            )
            .style(move |s| {
                let c = t.get();
                s.flex_col()
                    .position(Position::Absolute)
                    .inset_left(left)
                    .inset_top(31.0)
                    .min_width(220.0)
                    .padding_vert(4.0)
                    .border(1.0)
                    .border_color(c.menu_border)
                    .border_radius(crate::widgets::look::R_LG)
                    .background(c.menu_bg)
                    .apply(crate::widgets::look::lift(Default::default(), &c, crate::widgets::look::Lift::Menu))
                    .font_size(13.0)
                    .selectable(false)
            });
            // Over the window while the menu is open, as VS Code's menu bar: a click on another menu's title opens
            // that one, the pointer going onto one switches to it, a click on its own title or anywhere else closes
            // it.
            let catcher = empty()
                .on_event_stop(EventListener::PointerDown, move |e| {
                    let Event::PointerDown(p) = e else { return };
                    let open = ui.menu.get_untracked();
                    match title_under(p.pos.x, p.pos.y) {
                        Some(m) if open != Some(m) => ui.menu.set(Some(m)),
                        _ => ui.menu.set(None),
                    }
                })
                .on_event_cont(EventListener::PointerMove, move |e| {
                    if let Event::PointerMove(p) = e
                        && let Some(m) = title_under(p.pos.x, p.pos.y)
                        && ui.menu.get_untracked().is_some_and(|open| open != m)
                    {
                        ui.menu.set(Some(m));
                    }
                })
                .style(|s| s.size_full());
            let layer = stack((catcher, items))
                .keyboard_navigable()
                .on_event_stop(EventListener::KeyDown, move |e| {
                    let Event::KeyDown(k) = e else { return };
                    use crate::layout_commands::MenuKey;
                    match crate::layout_commands::menu_key(&live, lit.get_untracked(), &k.key.logical_key) {
                        MenuKey::Lit(to) => lit.set(to),
                        MenuKey::Switch(by) => {
                            ui.menu.set(Some((n as isize + by).rem_euclid(MENUS.len() as isize) as usize))
                        }
                        MenuKey::Run(row) => {
                            // The command run says where the keys go.
                            crate::layout_commands::menu_keys_kept();
                            ui.menu.set(None);
                            if let Some(Row::Entry { command: Some(id), .. }) = shown.get(row) {
                                crate::commands::run(ui, &keys, id);
                            }
                        }
                        MenuKey::Close => ui.menu.set(None),
                        MenuKey::Nothing => {}
                    }
                })
                .style(|s| s.position(Position::Absolute).inset(0.0).size_full());
            // It has the keys while it is open (by a click too: the click took them from the editor), and gives
            // them back when it closes.
            crate::layout_commands::menu_took_keys();
            let id = floem::View::id(&layer);
            floem::action::exec_after(std::time::Duration::ZERO, move |_| id.request_focus());
            layer.into_any()
        },
    )
    .style(move |s| {
        s.position(Position::Absolute).inset(0.0).apply_if(ui.menu.with(|m| m.is_none()), |s| s.hide()).z_index(100)
    })
}

/// The title bar menu whose title is at `x`, `y` across the window (none: no title is there). A title spans from
/// where it is laid out to where the next begins; the last, its text and padding.
fn title_under(x: f64, y: f64) -> Option<usize> {
    let starts: Vec<Option<f64>> = (0..MENUS.len()).map(crate::layout_commands::title_x).collect();
    title_at_point(&starts, x, y)
}

fn title_at_point(starts: &[Option<f64>], x: f64, y: f64) -> Option<usize> {
    if !(0.0..30.0).contains(&y) {
        return None;
    }
    let n = starts.iter().rposition(|s| s.is_some_and(|s| s <= x))?;
    let end = match starts.get(n + 1).copied().flatten() {
        Some(next) => next,
        None => starts[n]? + MENUS[n].len() as f64 * 7.4 + 16.0,
    };
    (x < end).then_some(n)
}

/// The window's edges: it has no frame of the system's, so it is resized by these (each a strip of its own, so the
/// rest of the window gets its clicks).
fn resize_edges() -> impl IntoView {
    let edge = |d: ResizeDirection, f: fn(floem::style::Style) -> floem::style::Style| {
        drag_resize_window_area(d, empty()).style(move |s| f(s.position(Position::Absolute).z_index(200)))
    };
    (
        edge(ResizeDirection::North, |s| s.inset_top(0.0).inset_left(0.0).width_full().height(3.0)),
        edge(ResizeDirection::South, |s| s.inset_bottom(0.0).inset_left(0.0).width_full().height(3.0)),
        edge(ResizeDirection::West, |s| s.inset_left(0.0).inset_top(0.0).height_full().width(3.0)),
        edge(ResizeDirection::East, |s| s.inset_right(0.0).inset_top(0.0).height_full().width(3.0)),
        edge(ResizeDirection::SouthEast, |s| s.inset_right(0.0).inset_bottom(0.0).width(8.0).height(8.0)),
    )
}

/// The status bar's items as the window began with them (see `statusbar.rs` for the priorities).
fn register_status() {
    use crate::statusbar::{Side, add, item};
    add("status.remote", Side::Left, 90, |ui, _| {
        let t = ui.colors;
        container(icon("remote", crate::statusbar::ICON))
            .style(move |s| {
                let c = t.get();
                s.height_full().padding_horiz(10.0).items_center().background(c.remote_bg).color(c.remote_fg)
            })
            .into_any()
    });
    add("status.branch", Side::Left, 100, |ui, _| {
        let t = ui.colors;
        h_stack((icon("git-branch", crate::statusbar::ICON), label(move || ui.branch.get())))
            .style(move |s| item(t, s).apply_if(ui.branch.with(|b| b.is_empty()), |s| s.hide()))
            .into_any()
    });
    add("status.problems", Side::Left, 120, |ui, _| {
        let t = ui.colors;
        h_stack((
            icon("error", crate::statusbar::ICON),
            label(|| "0"),
            icon("warning", crate::statusbar::ICON),
            label(|| "0"),
        ))
        .style(move |s| item(t, s))
        .into_any()
    });
    add("status.message", Side::Left, 170, |ui, _| {
        let t = ui.colors;
        label(move || ui.message.get())
            .style(move |s| item(t, s).apply_if(ui.message.with(|m| m.is_empty()), |s| s.hide()))
            .into_any()
    });
    add("status.selection", Side::Right, 200, |ui, send| {
        let t = ui.colors;
        label(move || {
            let (l, c) = ui.caret.get();
            format!("Ln {l}, Col {c}")
        })
        .on_click_stop(move |_| crate::palette::open(ui, &send, crate::palette::Mode::Line))
        .style(move |s| item(t, s).apply_if(!crate::editor::kinds::text_shown(ui), |s| s.hide()))
        .into_any()
    });
    add("status.encoding", Side::Right, 220, |ui, _| {
        let t = ui.colors;
        label(|| "UTF-8")
            .style(move |s| item(t, s).apply_if(!crate::editor::kinds::text_shown(ui), |s| s.hide()))
            .into_any()
    });
    add("status.model", Side::Right, 291, |ui, _| {
        let t = ui.colors;
        h_stack((
            dyn_container(move || ui.running.get(), |r| icon(if r { "loading" } else { "sparkle" }, 16.0)),
            label(move || ui.model.get()),
        ))
        .style(move |s| item(t, s))
        .into_any()
    });
}

/// The status bar: the left items, the room between, the right items, as their registry has them at start.
fn status_bar(ui: Ui, send: Send) -> impl IntoView {
    use crate::statusbar::{Side, items};
    let t = ui.colors;
    let side = |side: Side| {
        let send = send.clone();
        let mut all = items(side);
        // The right side is laid out from the window's edge (see `status_side`), so its last item comes first.
        if side == Side::Right {
            all.reverse();
        }
        h_stack_from_iter(all.into_iter().map(move |i| (i.view)(ui, send.clone()))).style(move |s| status_side(s, side))
    };
    // While a session is debugged, VS Code's debugging colours.
    let debugging = crate::debug::toolbar::now(ui);
    let debugging = floem::reactive::create_memo(move |_| debugging.with(Option::is_some));
    h_stack((side(Side::Left), side(Side::Right))).style(move |s| {
        let c = t.get();
        let on = debugging.get();
        line(status_row(s), c.status_border, 't')
            .font_size(12.0)
            .background(if on { c.status_debugging_bg } else { c.status_bg })
            .color(if on { c.status_debugging_fg } else { c.status_fg })
            .selectable(false)
    })
}

/// The status bar's row: 22 px, as wide as the window and never wider.
fn status_row(s: floem::style::Style) -> floem::style::Style {
    s.height(22.0).width_full().min_width(0.0).items_center()
}

/// A side of the status bar, as VS Code lays its out (`.left-items` and `.right-items`): the left one takes the room
/// left over, the right one is laid out from the window's edge, and the items that do not fit wrap onto a line under
/// the bar, out of the window, whole. In one row of all the items, those that did not fit ran past the window's
/// edge, cut in two, and the right side's last (the notifications bell) was never seen in a narrow window or at a
/// large scale.
fn status_side(s: floem::style::Style, side: crate::statusbar::Side) -> floem::style::Style {
    use floem::style::{AlignContent, FlexDirection, FlexWrap};
    let s = s.height_full().min_width(0.0).flex_wrap(FlexWrap::Wrap).align_content(Some(AlignContent::FlexStart));
    match side {
        crate::statusbar::Side::Left => s.flex_grow(1.0_f32),
        crate::statusbar::Side::Right => s.flex_direction(FlexDirection::RowReverse),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_palette_opened_from_another_window_takes_the_keys_typed_there() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        crate::ext::register(ui, &send);
        let (none, ctrl_shift) = (Modifiers::empty(), Modifiers::CONTROL | Modifiers::SHIFT);
        let typed = |c: &str| Key::Character(c.into());
        // Ctrl+Shift+P in a floating view's window: the palette, on the commands.
        key_in(ui, &send, &typed("P"), ctrl_shift, true);
        assert_eq!(ui.quick.get_untracked(), Some(crate::palette::Mode::Files));
        assert_eq!(ui.quick_text.get_untracked(), ">");
        // What is typed there next is the palette's (the main window may not have come to the front), not a key of
        // the workbench's ("a" is none; Backspace is the text's).
        key_in(ui, &send, &typed("t"), none, true);
        key_in(ui, &send, &typed("o"), none, true);
        key_in(ui, &send, &Key::Named(NamedKey::Backspace), none, true);
        key_in(ui, &send, &Key::Named(NamedKey::Space), none, true);
        assert_eq!(ui.quick_text.get_untracked(), ">t ");
        // Escape closes it.
        key_in(ui, &send, &Key::Named(NamedKey::Escape), none, true);
        assert_eq!(ui.quick.get_untracked(), None);
        // With it closed, a key there is the workbench's again: Ctrl+Shift+P opens it.
        key_in(ui, &send, &typed("P"), ctrl_shift, true);
        assert!(ui.quick.get_untracked().is_some());
        crate::palette::close(ui);
    }

    #[test]
    fn the_view_that_had_the_keys_has_them_again_when_its_window_is_gone_back_to_once_the_palette_closed() {
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        crate::ext::register(ui, &send);
        // Search's box had the keys in its floating window when Ctrl+Shift+P was pressed there.
        let view = ViewId::new();
        HELD.with(|h| h.set(Some(view)));
        crate::palette::open(ui, &send, crate::palette::Mode::Commands);
        // Its window gone back to while the palette is still open: the palette keeps the keys from there.
        assert_eq!(give_held_back(ui, view.window_id()), None);
        // Closed in the main window, then another window gone back to: not that one's.
        crate::palette::close(ui);
        assert_eq!(give_held_back(ui, Some(floem::window::WindowId::from(7_u64))), None);
        // Its own window gone back to: the box has the keys again, once.
        assert_eq!(give_held_back(ui, view.window_id()), Some(view));
        assert_eq!(give_held_back(ui, view.window_id()), None);
    }

    #[test]
    fn a_quick_pick_opened_from_another_window_is_chosen_from_there() {
        use crate::widgets::quick;
        let ui = Ui::new();
        let send: Send = std::rc::Rc::new(|_| {});
        let got = std::rc::Rc::new(std::cell::RefCell::new(None));
        let to = got.clone();
        quick::pick("Move View")
            .items(vec![quick::item("search", "Search"), quick::item("files", "Explorer")])
            .open(ui, move |item| *to.borrow_mut() = Some(item.map(|i| i.id)));
        let none = Modifiers::empty();
        key_in(ui, &send, &Key::Named(NamedKey::ArrowDown), none, true);
        key_in(ui, &send, &Key::Named(NamedKey::Enter), none, true);
        assert_eq!(*got.borrow(), Some(Some("files".to_string())), "the second row, taken by the keys from there");
        assert!(!quick::is_open(ui));
        // Escape from there cancels one.
        let to = got.clone();
        quick::pick("Move View").items(vec![quick::item("search", "Search")]).open(ui, move |item| {
            *to.borrow_mut() = Some(item.map(|i| i.id));
        });
        key_in(ui, &send, &Key::Character("x".into()), none, true);
        key_in(ui, &send, &Key::Named(NamedKey::Escape), none, true);
        assert_eq!(*got.borrow(), Some(None));
        assert!(!quick::is_open(ui));
    }

    #[test]
    fn the_title_under_the_pointer_spans_to_the_next_and_the_last_to_its_text() {
        let starts =
            [Some(40.0), Some(80.0), Some(120.0), Some(200.0), Some(240.0), Some(280.0), Some(320.0), Some(390.0)];
        assert_eq!(title_at_point(&starts, 85.0, 15.0), Some(1));
        assert_eq!(title_at_point(&starts, 39.0, 15.0), None);
        assert_eq!(title_at_point(&starts, 400.0, 15.0), Some(7));
        assert_eq!(title_at_point(&starts, 460.0, 15.0), None, "past Help");
        assert_eq!(title_at_point(&starts, 85.0, 200.0), None, "below the title bar");
        assert_eq!(title_at_point(&[None; 8], 85.0, 15.0), None, "not laid out yet");
    }

    #[test]
    fn the_title_bar_dims_while_another_window_has_the_keys() {
        let hex = |s| crate::colors::hex(s).expect("a hex colour");
        let modern = crate::colors::Colors::of(&ca_themes::chosen(&ca_themes::built_in(), "dark-modern", true));
        assert_eq!(title_colors(&modern, true), (hex("#181818"), hex("#CCCCCC")));
        assert_eq!(title_colors(&modern, false), (hex("#1F1F1F"), hex("#9D9D9D")));
        // A theme without them: the active background, and the text at VS Code's 60 %.
        let bare = ca_themes::Theme { id: "x".into(), json: serde_json::json!({"type": "dark", "colors": {}}) };
        let bare = crate::colors::Colors::of(&bare);
        assert_eq!(title_colors(&bare, false), (bare.title_bg, hex("#CCCCCC99")));
    }

    #[test]
    fn a_scroll_bar_below_the_root_is_slim_and_round_and_not_floems() {
        use floem::peniko::Brush;
        use floem::style::{Background, Style, StyleSelector};
        use floem::unit::Px;
        use floem::views::scroll::{
            Handle, HorizontalInset, Rounded, ScrollClass, ScrollCustomStyle, Thickness, Track, VerticalInset,
        };
        let c = crate::colors::Colors::of(&ca_themes::chosen(&ca_themes::built_in(), "dark-modern", true));
        // Floem's theme as it styles the bars (floem theme.rs), which the window keeps under its root.
        let floem = Style::new()
            .apply_custom(
                ScrollCustomStyle::new()
                    .handle_border_radius(4.0)
                    .handle_background(Color::rgba8(166, 166, 166, 140))
                    .handle_thickness(16.0)
                    .handle_rounded(false),
            )
            .class(Handle, |s| {
                s.active(|s| s.background(Color::rgb8(166, 166, 166)))
                    .hover(|s| s.background(Color::rgb8(184, 184, 184)))
            })
            .class(Track, |s| s.hover(|s| s.background(Color::rgba8(166, 166, 166, 30))));
        // A scroll view's style below the root: Floem's, then what the root gives every view below it.
        let below = |own: Style| floem.clone().apply(hovers(&c)).apply(own);
        let bar = |own: Style, at: &[StyleSelector]| below(own).apply_class(Handle).apply_selectors(at);
        let track = |at: &[StyleSelector]| below(Style::new()).apply_class(Track).apply_selectors(at);
        let fill = |s: &Style| s.get(Background);
        let still = bar(Style::new(), &[]);
        assert_eq!(still.get(Thickness), Px(SCROLLBAR));
        assert_eq!((SCROLLBAR, SCROLLBAR_INSET), (8.0, 2.0), "within the 10 px VS Code's list bars take");
        assert!(still.get(Rounded), "round ends");
        let view = below(Style::new()).apply_class(ScrollClass);
        assert_eq!((view.get(VerticalInset), view.get(HorizontalInset)), (Px(2.0), Px(2.0)), "in from the edge");
        assert_eq!(fill(&still), Some(Brush::Solid(c.scrollbar)));
        assert_eq!(c.scrollbar, crate::colors::hex("#79797966").expect("a hex colour"), "scrollbarSlider.background");
        let hovered = bar(Style::new(), &[StyleSelector::Hover]);
        assert_eq!(fill(&hovered), Some(Brush::Solid(c.scrollbar_hover)));
        let dragged = bar(Style::new(), &[StyleSelector::Active]);
        assert_eq!(fill(&dragged), Some(Brush::Solid(c.scrollbar_active)));
        assert_eq!(
            c.scrollbar_active,
            crate::colors::hex("#BFBFBF66").expect("a hex colour"),
            "scrollbarSlider.activeBackground"
        );
        // No track is drawn, under the pointer or not.
        for at in [&[][..], &[StyleSelector::Hover]] {
            assert_eq!(fill(&track(at)), Some(Brush::Solid(Color::TRANSPARENT)));
        }
        // The editor's own, over its overview ruler, is thicker and keeps the colours.
        let ruler = Style::from(editor_scrollbar(ScrollCustomStyle::new()));
        let editor = bar(ruler.clone(), &[]);
        assert_eq!(editor.get(Thickness), Px(14.0));
        assert!(!editor.get(Rounded), "square over the ruler");
        // The scroll view's own style over the class the root gives every scroll view (inset 2).
        let flush = below(Style::new()).apply_class(ScrollClass).apply(ruler);
        assert_eq!((flush.get(VerticalInset), flush.get(HorizontalInset)), (Px(0.0), Px(0.0)), "flush");
        assert_eq!(fill(&editor), Some(Brush::Solid(c.scrollbar)));
        // Not one selector on the scroll view itself: moving the pointer over it restyles nothing below it.
        assert!(!format!("{:?}", hovers(&c).apply_class(ScrollClass)).contains("Hover"));
    }

    #[test]
    fn a_status_bar_with_more_items_than_room_drops_whole_items_and_keeps_the_last() {
        use crate::statusbar::Side;
        use floem::style::Style;
        use floem::taffy::prelude::{FlexDirection, NodeId, Size, TaffyMaxContent, TaffyTree, length};
        // A window 300 px wide; the bar under its parts, with 5 items of 60 px on the left and 4 on the right.
        let laid = |row: Style, side: &dyn Fn(Style, Side) -> Style| {
            let mut t: TaffyTree<()> = TaffyTree::new();
            let mut item = || {
                let s = floem::taffy::Style {
                    size: Size { width: length(60.0_f32), height: length(22.0_f32) },
                    ..Default::default()
                };
                t.new_leaf(s).expect("laid out by Taffy")
            };
            let left: Vec<NodeId> = (0..5).map(|_| item()).collect();
            let right: Vec<NodeId> = (0..4).map(|_| item()).collect();
            let l =
                t.new_with_children(side(Style::new(), Side::Left).to_taffy_style(), &left).expect("laid out by Taffy");
            let r = t
                .new_with_children(side(Style::new(), Side::Right).to_taffy_style(), &right)
                .expect("laid out by Taffy");
            let bar = t.new_with_children(row.to_taffy_style(), &[l, r]).expect("laid out by Taffy");
            let parts = t
                .new_leaf(floem::taffy::Style {
                    size: Size { width: length(300.0_f32), height: length(100.0_f32) },
                    ..Default::default()
                })
                .expect("laid out by Taffy");
            // As the window's root holds them: a stack (a row) with the column of rows in it, `size_full`.
            let rows = t
                .new_with_children(Style::new().flex_col().size_full().to_taffy_style(), &[parts, bar])
                .expect("laid out by Taffy");
            let window = floem::taffy::Style {
                flex_direction: FlexDirection::Row,
                size: Size { width: length(300.0_f32), height: length(122.0_f32) },
                ..Default::default()
            };
            let window = t.new_with_children(window, &[rows]).expect("laid out by Taffy");
            t.compute_layout(window, Size::MAX_CONTENT).expect("laid out by Taffy");
            let at = |n: NodeId, parent: NodeId| {
                let (p, o) =
                    (t.layout(parent).expect("laid out by Taffy").location, t.layout(n).expect("laid out by Taffy"));
                (p.x + o.location.x, o.location.y, o.size.width)
            };
            // The items on the bar's line (the others wrapped under it, out of the window): those within the
            // window, those past its edge, and whether the right side's last (the bell, put first) is within it.
            let on_bar = |n: &NodeId, p: NodeId| Some(at(*n, p)).filter(|(_, y, _)| *y < 22.0);
            let within = |(x, _, w): &(f32, f32, f32)| *x >= 0.0 && x + w <= 300.0;
            let all: Vec<_> =
                left.iter().filter_map(|n| on_bar(n, l)).chain(right.iter().filter_map(|n| on_bar(n, r))).collect();
            let bell = |n: &NodeId| on_bar(n, r).is_some_and(|i| within(&i));
            (
                all.iter().filter(|i| within(i)).count(),
                all.iter().filter(|i| !within(i)).count(),
                bell(&right[0]) || bell(&right[3]),
            )
        };
        // Before: one row of all the items, as wide as they are: the right side's ran past the window's edge.
        let floem = laid(Style::new().height(22.0).width_full().items_center(), &|s, _| s.height_full());
        let ours = laid(status_row(Style::new()), &status_side);
        println!(
            "status bar in a 300 px window, 9 items of 60 px: {floem:?} before, {ours:?} now (items within the window, past its edge, bell shown)"
        );
        assert_eq!(floem, (5, 4, false));
        // Now as many as fit, whole, the bell among them; none past the edge.
        assert!((4..9).contains(&ours.0));
        assert_eq!(ours.1, 0);
        assert!(ours.2);
    }

    #[test]
    fn a_boxs_hint_has_the_themes_colour_in_every_window_and_each_windows_root_is_made_here() {
        use floem::style::{Style, TextColor};
        use floem::views::PlaceholderTextClass;
        for id in ["dark-modern", "light-modern"] {
            let c = crate::colors::Colors::of(&ca_themes::chosen(&ca_themes::built_in(), id, true));
            let hint = rooted(Style::new(), &c).apply_class(PlaceholderTextClass).get(TextColor);
            assert_eq!(hint, Some(c.placeholder), "{id}");
        }
        // The PET's window had Floem's own hint: each file that makes a window styles its root by this.
        let made = concat!("floem::new_", "window(");
        let mut files = 0;
        let mut folders = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(folder) = folders.pop() {
            for f in std::fs::read_dir(folder).expect("a folder of sources").flatten().map(|f| f.path()) {
                if f.is_dir() {
                    folders.push(f);
                } else if std::fs::read_to_string(&f).is_ok_and(|t| t.contains(made)) {
                    files += 1;
                    let text = std::fs::read_to_string(&f).expect("a source");
                    assert!(text.contains("workbench::rooted("), "{}", f.display());
                }
            }
        }
        assert_eq!(files, 3, "the PET, a view and an editor of its own");
    }

    #[test]
    fn a_scroll_view_in_a_column_is_as_tall_as_the_column_and_not_as_its_rows() {
        use floem::style::{Style, StyleClass};
        use floem::taffy::prelude::{FlexDirection, Size, TaffyMaxContent, TaffyTree, length};
        use floem::views::scroll::ScrollClass;
        let c = crate::colors::Colors::of(&ca_themes::chosen(&ca_themes::built_in(), "dark-modern", true));
        // The Explorer's: a column 100 px tall, and in it a scroll view that takes what is left, over 50 rows of 22.
        let laid = |root: Style| {
            let view = root.clone().apply_classes_from_context(&[ScrollClass::class_ref()], &root);
            let view = view.apply(Style::new().flex_grow(1.0_f32).flex_basis(0.0).width_full()).to_taffy_style();
            let mut t: TaffyTree<()> = TaffyTree::new();
            let rows = t
                .new_leaf(floem::taffy::Style {
                    size: Size { width: length(200.0_f32), height: length(1100.0_f32) },
                    ..Default::default()
                })
                .expect("laid out by Taffy");
            let scroll = t.new_with_children(view, &[rows]).expect("laid out by Taffy");
            let column = floem::taffy::Style {
                flex_direction: FlexDirection::Column,
                size: Size { width: length(200.0_f32), height: length(100.0_f32) },
                ..Default::default()
            };
            let column = t.new_with_children(column, &[scroll]).expect("laid out by Taffy");
            t.compute_layout(column, Size::MAX_CONTENT).expect("laid out by Taffy");
            t.layout(scroll).expect("laid out by Taffy").size.height
        };
        let floem = laid(Style::new());
        let ours = laid(hovers(&c));
        println!(
            "scroll view in a 100 px column over 1100 px of rows: {floem} px under Floem's style, {ours} px under the window's"
        );
        // Floem's own: as tall as its rows, cut off by the column, and nothing to scroll.
        assert_eq!(floem, 1100.0);
        // The window's: the column's height, and the rest scrolls.
        assert_eq!(ours, 100.0);
    }
}

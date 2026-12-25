# floem 0.2.0, patched

Floem 0.2.0 as crates.io ships it (only its `src`, `Cargo.toml` and `LICENSE` are kept), used through
`[patch.crates-io]` in the root `Cargo.toml`. The changes listed here are the only ones; each is marked in the source
with a comment starting "Code Arena:". The first two stop a timer that kept the window repainting while nothing
changed (each repaint draws the whole window): drawn off-screen by the CPU renderer, an idle window used 6% of a core,
and two thirds of one once the Search view's box had been shown; now it uses none, and a focused caret 1%.

- `src/views/editor/mod.rs`: an editor's caret blinks only while its view has the keyboard focus (`CursorInfo` gets
  a `focused` signal, set from the editor's `editor_view_focused` and `editor_view_focus_lost` triggers, and a
  `stop()` that draws the caret still and drops its pending blink). Every editor used to blink from the moment it
  was made, hidden or not typed in: the Find and Replace boxes, the chat's box, each editor group. A blink's timer,
  come due, is handled by `blinked()`, which arms the next only if the caret was not stopped as it changed (a caret
  set not to blink is stopped right then, and used to be armed again).
- `src/views/text_input.rs`: a text box asks for its caret's next blink only while it has the focus, and only when
  none is pending (`ask_for_blink()`, called at the end of each paint). Every paint of every text box on screen
  used to ask for one, focused or not, so the repaints echoed forever and grew with each box shown. And its
  placeholder is laid out again when its style changes: it kept the colour of the theme it was first drawn in.
- `src/window_handle.rs`: a press ends any hold on the pointer left from an earlier press. A view takes the pointer
  on a press (`request_active`) and that is applied after the event, so when a release came in the same batch the
  hold outlived it, and every later press went to that view alone: clicks on the activity bar were lost two out of
  four, and the window's root (the tooltip's watcher) never saw them.
- `src/window.rs`, `src/app_handle.rs`, `src/lib.rs`: `on_close_requested(decide)`, asked about each window's close
  request (the system's close button, Alt+F4, the window manager's Close); the window closes only when it says so.
  Floem closed the window at once, and the app ended only when no window was left (never on macOS): Code Arena's
  main window now takes the request through its own Exit, which asks about unsaved changes and running work, lets the
  session end what it started, and then quits the whole app.
- `src/window.rs`, `src/app_handle.rs`: `WindowConfig::min_size`, the least inner size a window may be made
  (winit's `with_min_inner_size`), and `WindowConfig::least_size` to read it back (the app's tests check its own).
  Floem's `WindowConfig` had no way to set it, so the window could be made as narrow as the system allows, narrower
  than its parts at their least.
- `src/view_state.rs`: a style or animation set for an entry its view's stack does not have is let go. A view that
  is gone has the shared stale state, whose stacks are empty, and a removed subtree's effects still run until its
  scope is disposed after the removal: an editor's cleanup in the same removal set a signal that an already removed
  view's style read, and indexing the empty stack panicked, so switching from Workflow back to Coding mode with the
  editor's lines offered in the chat box closed the window.
- `src/id.rs`: a view that is gone is the stale view (`ViewId::view`), as its state is already the stale state.
  `remove` leaves the view in the storage's `views`, so an update sent to it before it went was applied to it after:
  a group's title (a `dyn_container`) built its child again in a scope disposed with the dock's old tree and read a
  signal disposed with it, so switching from Coding to Workflow mode while a command ran closed the window.
- `src/action.rs`: `timers_armed()`, the number of timers `exec_after` has armed on this thread, so the app's tests
  can count the timers a part of the window keeps running. And `run_timers()`, which runs the ones no event loop
  has taken, so a test can try what a timer does once its view has gone.
- `src/id.rs`, `src/update.rs`, `src/app_state.rs`, `src/window_handle.rs`: `ViewId::request_focus_within()`, the
  keys given to the first view in a subtree that may take them (as Tab would move them there; none may: the view
  that had them gives them up). It is resolved once the window is styled, so a part shown in the same turn may take
  them, and its focus ring shows (a key asked for it). Floem could give the keys only to a view named, and a part
  of the dock (F6, Focus into Panel) holds views of every kind.
- `src/app_state.rs`, `src/action.rs`, `src/window_handle.rs`: `action::focused_view()`, the view that has the keys
  in the window of the app that has them, so the app can tell which part of the dock F6 goes on from. Floem kept it
  per window, out of reach; it is that window's again when the window is gone back to (`AppState::window_focused`).
- `src/app_handle.rs`: a window opened at a position has its frame there on macOS too (`set_outer_position` once it
  is built), as on the other systems and as `outer_position` reads it back; winit put the content there, so a window
  opened again where it was rose by its title bar each time.
- `src/window_tracking.rs`, `src/window_id.rs`: `WindowIdExt::all_monitor_bounds()`, every monitor connected now,
  so a window is put back only where a screen still is.
- `src/window_id.rs`: `WindowIdExt::focus()`, a window brought to the front with the keys (winit's `focus_window`):
  a key in a floating view's window that opens the palette in the main window gives the main window the keys.
  `action::focus_window()` acts only on the window whose event is being handled.

- `src/action.rs`, `src/window_handle.rs`, `src/app_handle.rs`: `action::after_paint(then)`, run on the timer once
  a window has painted the frame it asked for (at once when the updates are done and no window asked for one). The
  app takes the session's messages a slice at a time, the next slice on a timer armed by the one before or when the
  next message came; that timer came due while the slice was laid out, and the message's call came before the
  frame, so slice after slice was laid out with no frame painted and no key typed meanwhile drawn (a long answer
  streamed held a key for its whole length, about 90 ms; a terminal's output as it began, 120-180 ms).
- `src/views/scroll.rs`: `Scroll::on_scroll_by(moved)`, told of each move of the viewport with whether the person
  made it (their wheel or touchpad, the scroll bar dragged or its track pressed) or the app did (a scroll to, a view
  panned to as it takes the keys, a clamp to a new size: everything else). Floem told only where the viewport went,
  and a press on the scroll bar is not passed on to the app, so the chat's thread took every move up for the person
  reading back and stopped following its end: when an Edit box in it took the keys, when it was clamped to a height
  told late, when its scroll view was built again at its top (its dock group showing another view and it again).
  Only the wheel and the scroll bar are marked the person's: a key or a selection dragged past an edge that comes to
  scroll a view must move it within `by_person`, or it is told as the app's (and a followed thread goes back to its
  end). `src/views/scroll.rs`'s tests pin which moves are told as whose.

- `src/profiler.rs`, `src/inspector.rs`, `src/animate.rs`, `src/views/editor/text.rs`: the compiler's warnings, with
  no change in behaviour: `flex_grow(1.0_f32)` (the literal's type was a fallback the compiler is phasing out), `Cow<'_, [FamilyOwned]>`
  (an elided lifetime was hidden in the return type), and the extension-mode pass's `elapsed` is bound where it is read, not assigned over.
- `src/window_handle.rs`: a window that closes has its views removed, so their cleanup listeners run, before its
  scope is disposed (`close_tree`). Floem disposed the scope alone, so what a view had told the app of itself stayed
  with its signals gone: an editor window closed just as it was given the keys left its editor named as its group's,
  and the timer that gave the keys read it and closed the app.
- `src/window_handle.rs`, `src/id.rs`: a message for a view that was removed and has no window left is dropped
  (`route_central_messages`, split from the window for its test). With a closed window's views now removed, what was
  still sent to them was kept and gone through on every update: about ten messages more for each window closed.
- `src/app_handle.rs`: a window closed before its GPU was ready is passed over when the GPU answers. Floem
  unwrapped it: the PET turned off and on again before its window was made ended the app.
- `src/id.rs`, `src/update.rs`, `src/app_state.rs`, `src/context.rs`, `src/window_handle.rs`:
  `ViewId::tab_focusable()`, a view Tab reaches (and Enter and Space press, as any `keyboard_navigable` one) that a
  press of the pointer does not give the keys, and `asked_tab_focus()` for the app's tests. With
  `keyboard_navigable` a clicked button took the keys from the terminal, the tree or the box it sat in.
- `src/window.rs`, `src/app_handle.rs`: `WindowConfig::app_id` (Wayland's app_id and X11's WM_CLASS, by winit's
  `with_name`), `WindowConfig::identity` to read it back, and on Windows the window icon given to the taskbar too
  (`with_taskbar_icon`), which Floem left at the system's default.
- `src/dock_icon.rs`, `src/window.rs`, `src/app_handle.rs`, `src/lib.rs`, `Cargo.toml`: `WindowConfig::dock_icon`
  (and `has_dock_icon` to read it back), a PNG set as the program's picture in the macOS Dock
  (`setApplicationIconImage:`, by `objc2` 0.4.1, which floem-winit already uses) once the first window is made.
  winit's window icon does nothing on macOS.
- `src/window.rs`, `src/app_handle.rs`, `src/window_handle.rs`, `src/app.rs`: `WindowConfig::aside(Aside)` and
  `Application::aside()`, for the PET's window: it comes with no entry in the task bar and without taking the keys
  (`with_skip_taskbar` on Windows, no Dock picture and no menu bar on macOS, on X11 what the caller writes on the window
  before it is shown), at a place computed from the first monitor when it has none, and the processor draws it. With a
  graphics card its process held 550 MB and the driver's threads woke some 110 times a second while nothing was drawn.
- `src/context.rs`, `src/renderer.rs`: a window for which no graphics adapter is found is drawn by the processor, where
  Floem panicked before it tried. When that fails as well the program ends with a line that says why and with
  `renderer::NO_GRAPHICS` (97).
- `src/window_id.rs`, `src/app.rs`, `src/app_handle.rs`: a size asked for by the program (`set_content_size`) that the
  system gives at once is told to the window as a size it was given. On Wayland no event comes for it, and what was
  drawn at the old size was stretched over the new one.
- `src/action.rs`: `current_root()`, the root view of the window that is being handled now, so that a dialog can be
  sized from the window it is asked in.
- `src/window.rs`, `src/app_handle.rs`: `WindowConfig::by_processor(true)`: the processor draws this window, while the
  program's others keep the graphics card. For the PET inside the IDE: a small still window needs no surface of the
  driver's own, which is made and thrown away each time the PET is shown and hidden.

Drop this folder and the `[patch.crates-io]` entry once Floem itself behaves the same.

## CODE_ARENA_MEMDIAG

`ViewId::memdiag_stats` counts what the view storage holds (view ids, views, states, child lists, parents and the
layout nodes), and `ViewId::memdiag_purge_stale` lets go of what `remove` leaves of removed views, so the diagnostic
can say how much that was. Neither is called unless CODE_ARENA_MEMDIAG=1.

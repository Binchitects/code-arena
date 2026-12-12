//! A memory diagnostic, off unless CODE_ARENA_MEMDIAG=1: once a second the window prints one line of JSON to stderr
//! (`MEMDIAG {...}`) with the process's resident size, glibc's in-use and free bytes (`mallinfo2`), the counts of
//! what the window holds (views, reactive signals and scopes, text layouts, the renderer's glyph and picture caches,
//! the chat's drawn steps, the pictures and diagrams kept) and how much text was laid out. Off, each counter is one
//! relaxed load and nothing is made or kept.
//!
//! Commands are read each second from the file named by CODE_ARENA_MEMDIAG_CMD (default `/tmp/code-arena-memdiag.cmd`),
//! and the file is removed once read: `trim` calls `malloc_trim(0)` and prints what it gave back, `purge` lets go of what removed views left in the
//! view storage, `probe` measures what a layout and a paragraph's view take, `shape` drops
//! cosmic-text's shaped-run cache (what that cache held is the in-use bytes it prints), `both` does the two.
//! CODE_ARENA_MEMDIAG_TRIM=1 does `trim` and `shape` itself, once, as the thread is cleared.

use crate::state::Ui;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};

use ca_settings::env::{MEMDIAG as VAR, MEMDIAG_CMD as CMD_VAR, MEMDIAG_TRIM as TRIM_VAR};

/// 0: not read yet, 1: off, 2: on.
static MODE: AtomicU8 = AtomicU8::new(0);

/// How often the thread was asked to let steps go (`trim`), and how often that was refused as the person is not
/// reading its end.
pub static TRIM_CALLS: AtomicU64 = AtomicU64::new(0);
pub static TRIM_UNPINNED: AtomicU64 = AtomicU64::new(0);

pub fn enabled() -> bool {
    match MODE.load(Relaxed) {
        0 => set(ca_settings::env::Env::from_process().get(VAR) == Some("1")),
        m => m == 2,
    }
}

/// Turns the counters on or off (once at start; a test).
pub fn set(on: bool) -> bool {
    MODE.store(if on { 2 } else { 1 }, Relaxed);
    floem_renderer::memdiag::ON.store(on, Relaxed);
    on
}

/// Counts one more of `c`, if on.
pub fn bump(c: &AtomicU64) {
    if enabled() {
        c.fetch_add(1, Relaxed);
    }
}

#[derive(Clone, Copy, Default, Debug)]
pub struct Heap {
    /// Bytes in use by the program (`uordblks` and `hblkhd`), and free in the heap (`fordblks`).
    pub in_use: usize,
    pub free: usize,
    /// The heap's size from the system (`arena`).
    pub arena: usize,
}

/// glibc's account of its heap (zeros where it is not glibc).
pub fn heap() -> Heap {
    let (in_use, free, arena) = floem_renderer::memdiag::heap();
    Heap { in_use, free, arena }
}

/// Gives the heap's free pages back to the system; false where it cannot.
pub fn trim_heap() -> bool {
    floem_renderer::memdiag::trim_heap()
}

/// The resident and anonymous resident kilobytes of the process (0: unknown).
pub fn rss_kb() -> (u64, u64) {
    let field = |text: &str, key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|r| r.trim_start_matches(':').split_whitespace().next()?.parse::<u64>().ok())
            .unwrap_or(0)
    };
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    (field(&status, "VmRSS"), field(&status, "RssAnon"))
}

/// Drops cosmic-text's cache of shaped runs; the runs it held.
pub fn drop_shape_cache() {
    let mut fs = floem::text::FONT_SYSTEM.lock();
    drop(std::mem::take(&mut fs.shape_run_cache));
}

fn kb(n: usize) -> u64 {
    (n / 1024) as u64
}

/// The line of counters for the window now.
pub fn line(ui: Ui, since: std::time::Instant) -> Value {
    use floem_renderer::memdiag as r;
    let h = heap();
    let (rss, anon) = rss_kb();
    let [view_ids, views, view_states, child_lists, parents, nodes] = floem::ViewId::memdiag_stats();
    let (signals, scopes, children, contexts, pending, ids_made) = floem::reactive::memdiag_stats();
    let (items, items_bytes, drawn, drawn_bytes, drawn_views) = crate::agent::thread::memdiag(ui);
    let (pictures, picture_bytes) = crate::agent::media::memdiag(ui);
    let (diagrams, diagram_bytes) = crate::diagrams::memdiag(ui);
    json!({
        "t": since.elapsed().as_secs(),
        "rss_kb": rss, "anon_kb": anon,
        "heap_in_use_kb": kb(h.in_use), "heap_free_kb": kb(h.free), "heap_arena_kb": kb(h.arena),
        "views": view_ids, "views_kept": views, "view_states_kept": view_states, "child_lists_kept": child_lists,
        "parents_kept": parents, "layout_nodes": nodes,
        "signals": signals, "scopes": scopes, "scope_children": children, "contexts": contexts,
        "effects_pending": pending, "ids_made": ids_made,
        "layouts": r::LAYOUTS_LIVE.load(Relaxed), "layouts_made": r::LAYOUTS_MADE.load(Relaxed),
        "shaped_texts": r::SET_TEXTS.load(Relaxed), "shaped_kb": r::SET_TEXT_BYTES.load(Relaxed) / 1024,
        "wraps": r::SET_SIZES.load(Relaxed),
        "glyph_cache": r::GLYPH_ENTRIES.load(Relaxed), "glyph_cache_kb": r::GLYPH_BYTES.load(Relaxed) / 1024,
        "image_cache": r::IMAGE_ENTRIES.load(Relaxed), "image_cache_kb": r::IMAGE_BYTES.load(Relaxed) / 1024,
        "items": items, "items_kb": items_bytes / 1024, "drawn_items": drawn, "drawn_kb": drawn_bytes / 1024,
        "drawn_views": drawn_views, "trim_calls": TRIM_CALLS.load(Relaxed), "trim_unpinned": TRIM_UNPINNED.load(Relaxed),
        "pictures": pictures, "pictures_kb": picture_bytes / 1024, "diagrams": diagrams, "diagrams_kb": diagram_bytes / 1024,
    })
}

/// What the heap holds more for each of `n` things made by `make` (kept in a list until the end), in bytes.
fn per<T>(n: usize, make: impl Fn() -> T) -> (f64, Vec<T>) {
    let before = heap().in_use;
    let kept: Vec<T> = (0..n).map(|_| make()).collect();
    ((heap().in_use as f64 - before as f64) / n as f64, kept)
}

/// What a text layout (shaped, wrapped, and cloned) and a paragraph's view take, by the text's length, as this
/// window's fonts and theme make them.
fn probe(ui: Ui) -> Value {
    use floem::reactive::SignalGet;
    let mut by_length = Vec::new();
    for len in [15usize, 80, 600, 4000] {
        let words =
            "the build step reads each file once and keeps a small table ".repeat(len / 60 + 1)[..len].to_string();
        let (laid, kept) = per(100, || crate::prose::memdiag_layout(ui, &words, 600.0));
        let (cloned, copies) = per(100, || kept[0].clone());
        drop((kept, copies));
        let n0 = floem::ViewId::memdiag_stats();
        let r0 = floem::reactive::memdiag_stats();
        let l0 = floem_renderer::memdiag::LAYOUTS_LIVE.load(Relaxed);
        let (view, views) = per(100, || crate::prose::memdiag_prose(ui, &words));
        let n1 = floem::ViewId::memdiag_stats();
        let r1 = floem::reactive::memdiag_stats();
        let l1 = floem_renderer::memdiag::LAYOUTS_LIVE.load(Relaxed);
        let _ = ui.colors.get_untracked();
        by_length.push(json!({
            "chars": len, "layout_shaped_and_wrapped_bytes": laid as u64, "layout_clone_bytes": cloned as u64,
            "paragraph_view_bytes": view as u64, "views_each": (n1[0] - n0[0]) as f64 / 100.0,
            "signals_each": (r1.0 - r0.0) as f64 / 100.0, "layouts_each": (l1 - l0) as f64 / 100.0,
        }));
        drop(views);
    }
    // The parts a paragraph's view is made of, one by one.
    use floem::IntoView;
    use floem::reactive::{SignalTrack, create_effect, create_rw_signal};
    use floem::views::{Decorators, empty, label, rich_text};
    let sample = crate::prose::memdiag_layout(ui, "fifteen letters", 600.0);
    let (a, _va) = per(200, || empty().into_any());
    let (b, _vb) = per(200, || empty().style(|s| s.width_full()).into_any());
    let (c, _vc) = per(200, || label(|| "x").into_any());
    let (d, _vd) = per(200, || {
        rich_text({
            let l = sample.clone();
            move || l.clone()
        })
        .into_any()
    });
    let (e, _ve) = per(200, || create_rw_signal(String::new()));
    let tracked = create_rw_signal(0);
    let (f, _vf) = per(200, || create_effect(move |_| tracked.track()));
    let (g, _vg) = per(200, floem::text::TextLayout::new);
    let parts = json!({"empty_view": a as u64, "empty_view_with_style_closure": b as u64, "label": c as u64,
        "rich_text_15_chars": d as u64, "signal": e as u64, "effect": f as u64, "empty_text_layout": g as u64});
    json!({"command": "probe", "by_length": by_length, "parts": parts})
}

/// Runs a command, and says what it gave back: `trim`, `shape`, `purge` (the removed views' leftovers), `both`, or
/// `probe`, what a layout and a paragraph's view take.
pub fn command(ui: Ui, what: &str) -> Value {
    if what == "probe" {
        return probe(ui);
    }
    if what == "purge" {
        let (before, rss) = (heap().in_use, rss_kb().0);
        let [views, states, children, parents] = floem::ViewId::memdiag_purge_stale();
        let after = heap().in_use;
        return json!({"command": "purge", "views": views, "states": states, "children": children, "parents": parents,
            "freed_kb": kb(before.saturating_sub(after)), "rss_kb": rss});
    }
    let (before, rss_before) = (heap(), rss_kb().0);
    let shaped = matches!(what, "shape" | "both");
    if shaped {
        drop_shape_cache();
    }
    let mid = heap();
    let trimmed = matches!(what, "trim" | "both") && trim_heap();
    let (after, rss_after) = (heap(), rss_kb().0);
    json!({
        "command": what,
        "shape_cache_in_use_kb": kb(before.in_use.saturating_sub(mid.in_use)),
        "trim_ran": trimmed,
        "heap_in_use_kb": [kb(before.in_use), kb(after.in_use)],
        "heap_free_kb": [kb(before.free), kb(mid.free), kb(after.free)],
        "rss_kb": [rss_before, rss_after],
        "rss_returned_kb": rss_before as i64 - rss_after as i64,
    })
}

fn print(v: &Value) {
    eprintln!("MEMDIAG {v}");
}

/// Starts the once-a-second line, if on. Called once, with the window's state.
pub fn start(ui: Ui) {
    if !enabled() {
        return;
    }
    let since = std::time::Instant::now();
    let env = ca_settings::env::Env::from_process();
    let cmd = env.get(CMD_VAR).unwrap_or("/tmp/code-arena-memdiag.cmd").to_string();
    let on_clear = env.get(TRIM_VAR) == Some("1");
    schedule(ui, since, cmd, on_clear, std::rc::Rc::default());
}

fn schedule(
    ui: Ui,
    since: std::time::Instant,
    cmd: String,
    on_clear: bool,
    had_items: std::rc::Rc<std::cell::Cell<bool>>,
) {
    floem::action::exec_after(std::time::Duration::from_secs(1), move |_| {
        if let Ok(what) = std::fs::read_to_string(&cmd) {
            let _ = std::fs::remove_file(&cmd);
            print(&command(ui, what.trim()));
        }
        let now = line(ui, since);
        print(&now);
        let items = now["items"].as_u64().unwrap_or(0) > 0;
        if on_clear && had_items.get() && !items {
            print(&command(ui, "both"));
        }
        had_items.set(items);
        schedule(ui, since, cmd, on_clear, had_items);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use floem::reactive::{Scope, SignalGet, SignalUpdate};
    use floem::text::{AttrsList, TextLayout};

    #[test]
    fn the_counters_count_views_signals_layouts_and_the_heap_and_a_command_says_what_it_gave_back() {
        set(true);
        let ui = Ui::new();
        // A thread's own counts are exact: the views and the signals of this test's thread.
        let (v0, s0) = (floem::ViewId::memdiag_stats(), floem::reactive::memdiag_stats());
        let ids: Vec<_> = (0..3).map(|_| floem::ViewId::new()).collect();
        let scope = Scope::new();
        let signals: Vec<_> = (0..5).map(|n| scope.create_rw_signal(n)).collect();
        signals[0].set(7);
        assert_eq!(signals[0].get_untracked(), 7);
        let (v1, s1) = (floem::ViewId::memdiag_stats(), floem::reactive::memdiag_stats());
        assert_eq!(v1[0], v0[0] + 3);
        assert_eq!(s1.0, s0.0 + 5);
        assert!(s1.5 >= s0.5 + 6, "the ids made: the signals and the scope");
        scope.dispose();
        assert_eq!(floem::reactive::memdiag_stats().0, s0.0, "a disposed scope lets its signals go");
        ids[0].remove();
        assert_eq!(floem::ViewId::memdiag_stats()[0], v0[0] + 2);

        // Layouts are counted by all threads of the test run: at least these.
        let made = floem_renderer::memdiag::LAYOUTS_MADE.load(Relaxed);
        let shaped = floem_renderer::memdiag::SET_TEXTS.load(Relaxed);
        let mut a = TextLayout::new();
        // (An empty text: shaping a word wants a font, which a machine without fonts has none of.)
        a.set_text("", AttrsList::new(floem::text::Attrs::new()));
        let b = a.clone();
        assert!(floem_renderer::memdiag::LAYOUTS_LIVE.load(Relaxed) >= 2);
        assert!(floem_renderer::memdiag::LAYOUTS_MADE.load(Relaxed) >= made + 2);
        assert!(floem_renderer::memdiag::SET_TEXTS.load(Relaxed) > shaped);
        drop(b);

        // The line has every counter, and the heap is seen where glibc is.
        let v = line(ui, std::time::Instant::now());
        for key in [
            "rss_kb",
            "heap_in_use_kb",
            "views",
            "signals",
            "scopes",
            "layouts",
            "glyph_cache",
            "drawn_kb",
            "pictures",
            "diagrams",
        ] {
            assert!(v[key].is_number(), "{key} in {v}");
        }
        if cfg!(all(target_os = "linux", target_env = "gnu")) {
            assert!(heap().in_use > 0 && v["rss_kb"].as_u64() > Some(0));
            // A block freed in the middle of the heap is given back by a trim of it (or there was nothing to give).
            let keep: Vec<Vec<u8>> = (0..200).map(|n| vec![n as u8; 100_000]).collect();
            drop(keep);
            let c = command(ui, "both");
            assert_eq!(c["command"], "both");
            assert!(c["heap_free_kb"].is_array());
        }
    }
}

//! Code Arena: counters for CODE_ARENA_MEMDIAG (crates/ca-native/src/memdiag.rs). Off, each is one relaxed load of
//! `ON`; nothing is kept or changed in what is drawn.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::Relaxed};

/// Whether the counters count: set once at start, before any text is laid out.
pub static ON: AtomicBool = AtomicBool::new(false);
/// Text layouts alive now, and made (new or cloned) in all.
pub static LAYOUTS_LIVE: AtomicI64 = AtomicI64::new(0);
pub static LAYOUTS_MADE: AtomicU64 = AtomicU64::new(0);
/// `set_text` calls and the bytes of text they shaped, in all (the same text laid out again counts again).
pub static SET_TEXTS: AtomicU64 = AtomicU64::new(0);
pub static SET_TEXT_BYTES: AtomicU64 = AtomicU64::new(0);
/// `set_size` calls (a wrap again).
pub static SET_SIZES: AtomicU64 = AtomicU64::new(0);
/// What a renderer keeps by what it drew (glyph images, pictures): entries and bytes, as of its last frame.
pub static GLYPH_ENTRIES: AtomicI64 = AtomicI64::new(0);
pub static GLYPH_BYTES: AtomicI64 = AtomicI64::new(0);
pub static IMAGE_ENTRIES: AtomicI64 = AtomicI64::new(0);
pub static IMAGE_BYTES: AtomicI64 = AtomicI64::new(0);

pub fn on() -> bool {
    ON.load(Relaxed)
}

/// Held by each text layout: counts it while it lives (only if it was made with the counters on).
#[derive(Debug)]
pub struct Live(bool);

impl Live {
    pub fn new() -> Live {
        let counted = on();
        if counted {
            LAYOUTS_LIVE.fetch_add(1, Relaxed);
            LAYOUTS_MADE.fetch_add(1, Relaxed);
        }
        Live(counted)
    }
}

impl Default for Live {
    fn default() -> Self {
        Live::new()
    }
}

impl Clone for Live {
    fn clone(&self) -> Self {
        Live::new()
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        if self.0 {
            LAYOUTS_LIVE.fetch_sub(1, Relaxed);
        }
    }
}

pub fn shaped(bytes: usize) {
    if on() {
        SET_TEXTS.fetch_add(1, Relaxed);
        SET_TEXT_BYTES.fetch_add(bytes as u64, Relaxed);
    }
}

pub fn wrapped() {
    if on() {
        SET_SIZES.fetch_add(1, Relaxed);
    }
}

/// glibc's account of its heap: bytes in use (`uordblks` and `hblkhd`), free in the heap (`fordblks`), and the heap's
/// size from the system (`arena`). Zeros where it is not glibc.
pub fn heap() -> (usize, usize, usize) {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        #[repr(C)]
        struct Mallinfo2 {
            arena: usize,
            ordblks: usize,
            smblks: usize,
            hblks: usize,
            hblkhd: usize,
            usmblks: usize,
            fsmblks: usize,
            uordblks: usize,
            fordblks: usize,
            keepcost: usize,
        }
        extern "C" {
            fn mallinfo2() -> Mallinfo2;
        }
        // SAFETY: a plain read of the allocator's counters.
        let m = unsafe { mallinfo2() };
        (m.uordblks + m.hblkhd, m.fordblks, m.arena)
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    (0, 0, 0)
}

/// Gives the heap's free pages back to the system (`malloc_trim(0)`); false where that cannot be done.
pub fn trim_heap() -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        // SAFETY: the allocator's own call.
        unsafe { malloc_trim(0) != 0 }
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    false
}

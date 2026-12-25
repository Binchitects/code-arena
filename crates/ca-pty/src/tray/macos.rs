//! The icon in macOS' menu bar. AppKit is the first thread's alone, so that thread runs AppKit's loop ([`ready`],
//! [`run`], [`leave`]), and what other threads ask is handed to it through the system's main queue.
//!
//! Written without a Mac to look at: what a person sees of it is not proven.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{ClassType, DeclaredClass, class, declare_class, msg_send, msg_send_id, mutability, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSImage, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength,
};
use objc2_foundation::{MainThreadMarker, NSData, NSPoint, NSSize, NSString};

use super::{Ear, Heard, Item, Shown};

/// How large the picture is in the bar, in its points (Apple's own are 18).
const SIDE: f64 = 18.0;

/// AppKit's loop runs, or is about to: only then does the main queue's work get done.
static RUNS: AtomicBool = AtomicBool::new(false);
/// [`run`] came back.
static OVER: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// Prepares AppKit: no Dock picture, no menu bar of our own. False when this is not the program's first thread:
/// then there is no loop and no icon.
pub fn ready() -> bool {
    let Some(first) = MainThreadMarker::new() else { return false };
    NSApplication::sharedApplication(first).setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    RUNS.store(true, Ordering::Release);
    true
}

/// Runs AppKit's loop on the first thread, after [`ready`], until [`leave`].
pub fn run() {
    let Some(first) = MainThreadMarker::new() else { return };
    // SAFETY: on the first thread, which the marker proves.
    #[allow(unsafe_code)]
    unsafe {
        NSApplication::sharedApplication(first).run();
    }
    RUNS.store(false, Ordering::Release);
    *OVER.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
    OVER.1.notify_all();
}

/// Takes the icons away and ends [`run`]; comes back once it has ended. From any thread but the first; also before
/// `run` began, which then ends at once.
pub fn leave() {
    on_first(|_| {
        let left: Vec<Held> = SHOWN.with(|s| s.borrow_mut().drain().map(|(_, held)| held).collect());
        left.iter().for_each(Held::remove);
    });
    // Asked again until it is heard: a loop that is only just starting may forget that it was stopped.
    let mut over = OVER.0.lock().unwrap_or_else(PoisonError::into_inner);
    while !*over {
        on_first(stop);
        over = OVER.1.wait_timeout(over, Duration::from_millis(250)).unwrap_or_else(PoisonError::into_inner).0;
    }
}

fn stop(first: MainThreadMarker) {
    let app = NSApplication::sharedApplication(first);
    app.stop(None);
    // The loop looks whether it was stopped after an event only: it is given one that means nothing.
    const APPLICATION_DEFINED: usize = 15;
    // SAFETY: NSEvent's documented constructor with its own argument types (no graphics context), on the first
    // thread, and the event posted to the application itself.
    #[allow(unsafe_code)]
    unsafe {
        let event: Option<Retained<AnyObject>> = msg_send_id![
            class!(NSEvent),
            otherEventWithType: APPLICATION_DEFINED,
            location: NSPoint::new(0.0, 0.0),
            modifierFlags: 0usize,
            timestamp: 0.0f64,
            windowNumber: 0isize,
            context: None::<&AnyObject>,
            subtype: 0i16,
            data1: 0isize,
            data2: 0isize
        ];
        if let Some(event) = event {
            let _: () = msg_send![&*app, postEvent: &*event, atStart: true];
        }
    }
}

/// The system's queue for the first thread.
#[repr(C)]
struct Queue {
    _its: [u8; 0],
}

// SAFETY: libdispatch's, in the library every program is linked with; the names and the signature are its header's.
#[allow(unsafe_code)]
unsafe extern "C" {
    static _dispatch_main_q: Queue;
    fn dispatch_async_f(queue: *const Queue, context: *mut c_void, work: extern "C" fn(*mut c_void));
}

type Work = Box<dyn FnOnce(MainThreadMarker) + Send>;

/// Does this on the first thread once its loop comes to it.
fn on_first(work: impl FnOnce(MainThreadMarker) + Send + 'static) {
    extern "C" fn done(context: *mut c_void) {
        // SAFETY: the pointer `on_first` made of a box, given back once.
        #[allow(unsafe_code)]
        let work = unsafe { Box::from_raw(context.cast::<Work>()) };
        if let Some(first) = MainThreadMarker::new() {
            work(first);
        }
    }
    let work: Box<Work> = Box::new(Box::new(work));
    // SAFETY: the queue is the system's and lives as long as the program; `done` takes the box back, once.
    #[allow(unsafe_code)]
    unsafe {
        dispatch_async_f(&raw const _dispatch_main_q, Box::into_raw(work).cast(), done);
    }
}

/// The icon; it goes when this is dropped.
#[derive(Debug)]
pub struct Icon {
    number: u64,
    seen: Arc<AtomicBool>,
}

impl Icon {
    /// It appears as soon as the first thread comes to it, and [`Heard::Seen`] says so.
    pub fn new(shown: Shown, heard: Ear) -> Result<Icon, String> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        if !RUNS.load(Ordering::Acquire) {
            return Err("AppKit's loop does not run on the program's first thread".into());
        }
        let icon = Icon { number: NEXT.fetch_add(1, Ordering::Relaxed), seen: Arc::default() };
        let (number, seen) = (icon.number, icon.seen.clone());
        on_first(move |first| {
            let held = Held::new(first, heard.clone());
            held.show(first, &shown, None);
            SHOWN.with(|s| s.borrow_mut().insert(number, Held { shown, ..held }));
            seen.store(true, Ordering::Relaxed);
            heard(Heard::Seen(true));
        });
        Ok(icon)
    }

    pub fn set(&self, shown: Shown) {
        let number = self.number;
        on_first(move |first| {
            // Taken out while AppKit is called: nothing is borrowed then.
            let Some(held) = SHOWN.with(|s| s.borrow_mut().remove(&number)) else { return };
            held.show(first, &shown, Some(&held.shown));
            SHOWN.with(|s| s.borrow_mut().insert(number, Held { shown, ..held }));
        });
    }

    pub fn seen(&self) -> bool {
        self.seen.load(Ordering::Relaxed)
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        let number = self.number;
        self.seen.store(false, Ordering::Relaxed);
        on_first(move |_| {
            let held = SHOWN.with(|s| s.borrow_mut().remove(&number));
            held.iter().for_each(Held::remove);
        });
    }
}

thread_local! {
    /// The icons, on the first thread only.
    static SHOWN: RefCell<HashMap<u64, Held>> = RefCell::new(HashMap::new());
}

struct Held {
    item: Retained<NSStatusItem>,
    pressed: Retained<Pressed>,
    shown: Shown,
}

impl Held {
    fn new(first: MainThreadMarker, heard: Ear) -> Held {
        // SAFETY: on the first thread, which the marker proves; the length is AppKit's own word for "as wide as what
        // is in it".
        #[allow(unsafe_code)]
        let item = unsafe { NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength) };
        Held { item, pressed: Pressed::new(first, heard), shown: Shown::default() }
    }

    /// Shows this; what is as `before` is left as it is, so that an open menu is not taken from under the pointer.
    fn show(&self, first: MainThreadMarker, shown: &Shown, before: Option<&Shown>) {
        let words = NSString::from_str(&shown.words);
        // SAFETY: on the first thread, which the marker proves; each call has AppKit's own types, and the menu, the
        // picture and the words are kept by those they are given to.
        #[allow(unsafe_code)]
        unsafe {
            if let Some(button) = self.item.button(first) {
                let drawn = (&shown.pictures, &shown.words);
                if before.is_none_or(|b| (&b.pictures, &b.words) != drawn) {
                    let picture = shown
                        .pictures
                        .first()
                        .and_then(|p| NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&p.bytes)));
                    if let Some(picture) = picture {
                        picture.setSize(NSSize::new(SIDE, SIDE));
                        // One colour with alpha: the bar colours it, light or dark.
                        picture.setTemplate(true);
                        picture.setAccessibilityDescription(Some(&words));
                        button.setImage(Some(&picture));
                    }
                    button.setToolTip(Some(&words));
                }
            }
            if before.is_none_or(|b| b.items != shown.items) {
                self.item.setMenu(Some(&self.menu(first, &shown.items)));
            }
        }
    }

    fn menu(&self, first: MainThreadMarker, items: &[Item]) -> Retained<NSMenu> {
        let menu = NSMenu::new(first);
        // SAFETY: as in `show`. The target lives as long as the icon, and a row holds its own name, so that a menu
        // still open while a new one is made says what was read in it.
        #[allow(unsafe_code)]
        unsafe {
            menu.setAutoenablesItems(false);
            for item in items {
                let Item::Row { id, text, on, ticked } = item else {
                    menu.addItem(&NSMenuItem::separatorItem(first));
                    continue;
                };
                let row = NSMenuItem::initWithTitle_action_keyEquivalent(
                    first.alloc(),
                    &NSString::from_str(text),
                    Some(sel!(chosen:)),
                    &NSString::from_str(""),
                );
                row.setTarget(Some(&self.pressed));
                row.setRepresentedObject(Some(&NSString::from_str(id)));
                row.setEnabled(*on);
                // Its type (NSInteger) stands under a feature of the bindings that nothing else here needs.
                let _: () = msg_send![&*row, setState: isize::from(*ticked == Some(true))];
                menu.addItem(&row);
            }
        }
        menu
    }

    fn remove(&self) {
        // SAFETY: only reached on the first thread (`SHOWN` is that thread's), with an item of this bar.
        #[allow(unsafe_code)]
        unsafe {
            NSStatusBar::systemStatusBar().removeStatusItem(&self.item);
        }
    }
}

declare_class!(
    /// What AppKit tells of a chosen row.
    struct Pressed;

    // SAFETY: NSObject asks nothing of those below it, the class is used on the first thread only, as its mutability
    // says, and it has no Drop of its own.
    unsafe impl ClassType for Pressed {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "CodeArenaTrayMenu";
    }

    impl DeclaredClass for Pressed {
        type Ivars = Ear;
    }

    unsafe impl Pressed {
        #[method(chosen:)]
        fn chosen(&self, row: &NSMenuItem) {
            // SAFETY: a row of `Held::menu`, whose object is always the text put there.
            let id = unsafe { row.representedObject().map(|o| Retained::cast::<NSString>(o)) };
            if let Some(id) = id {
                (self.ivars())(Heard::Chosen(id.to_string()));
            }
        }
    }
);

impl Pressed {
    fn new(first: MainThreadMarker, heard: Ear) -> Retained<Pressed> {
        let this = first.alloc::<Pressed>().set_ivars(heard);
        // SAFETY: NSObject's own init, on an object just made whose fields are set.
        #[allow(unsafe_code)]
        unsafe {
            msg_send_id![super(this), init]
        }
    }
}

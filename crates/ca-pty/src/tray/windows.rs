//! The icon in Windows' notification area: a window nobody sees, on a thread of its own, which the taskbar tells of
//! presses, and a menu made anew each time it is opened.
//!
//! Written without a Windows desktop to look at: it is compiled, and what a person sees of it is not proven.

use std::cell::{Cell, RefCell};
use std::ptr::null_mut;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::ThreadId;
use std::time::Duration;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETFOCUS, NIM_SETVERSION,
    NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow,
    DispatchMessageW, EndMenu, GetMessageTime, GetMessageW, GetSystemMetrics, HICON, KillTimer, MF_CHECKED, MF_GRAYED,
    MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SM_CXSMICON,
    SM_MENUDROPALIGNMENT, SetForegroundWindow, SetTimer, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTALIGN, TPM_RIGHTBUTTON,
    TrackPopupMenu, TranslateMessage, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_NULL, WM_TIMER, WNDCLASSEXW,
};

use super::{Ear, Heard, Item, Shown, label, nearest, tip};

/// The taskbar's word about the icon, a new [`Shown`], and the end.
const FROM_ICON: u32 = WM_APP + 1;
const CHANGED: u32 = WM_APP + 2;
const LEAVE: u32 = WM_APP + 3;
/// The icon was chosen with the keyboard (`NIN_KEYSELECT`, which windows-sys does not name).
const KEY_SELECT: u32 = NIN_SELECT + 1;
/// The one icon of the window.
const ID: u32 = 1;
/// The taskbar may be busy or not there yet (just after the login): it is asked again so often, so far apart. After
/// that only its own word (`TaskbarCreated`) brings the icon.
const TRIES: u32 = 5;
const AGAIN_MS: u32 = 2000;
const TIMER: usize = 1;

/// The icon; it goes when this is dropped.
pub struct Icon {
    /// The window, as a number: a pointer is not given to another thread, and only its messages are used.
    window: isize,
    asked: Arc<Mutex<Shown>>,
    seen: Arc<AtomicBool>,
    thread: ThreadId,
    gone: mpsc::Receiver<()>,
}

impl std::fmt::Debug for Icon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Icon").field("seen", &self.seen()).finish_non_exhaustive()
    }
}

impl Icon {
    /// Comes back once the taskbar was asked for the first time. A taskbar that is not there is no error.
    pub fn new(shown: Shown, heard: Ear) -> Result<Icon, String> {
        let asked = Arc::new(Mutex::new(shown));
        let seen = Arc::new(AtomicBool::new(false));
        let (say, said) = mpsc::channel();
        let (end, gone) = mpsc::channel();
        let (theirs, seen_there) = (asked.clone(), seen.clone());
        let thread = std::thread::Builder::new()
            .name("tray".into())
            .spawn(move || {
                run(theirs, seen_there, heard, &say);
                let _ = end.send(());
            })
            .map_err(|e| e.to_string())?;
        let window = said.recv().map_err(|_| "the tray's thread ended".to_string())??;
        Ok(Icon { window, asked, seen, thread: thread.thread().id(), gone })
    }

    pub fn set(&self, shown: Shown) {
        *self.asked.lock().unwrap_or_else(PoisonError::into_inner) = shown;
        self.post(CHANGED);
    }

    pub fn seen(&self) -> bool {
        self.seen.load(Ordering::Relaxed)
    }

    fn post(&self, message: u32) {
        // SAFETY: a message with no pointers in it. To a window that is gone it fails, and nothing is left to do.
        #[allow(unsafe_code)]
        unsafe {
            PostMessageW(self.window as HWND, message, 0, 0);
        }
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        self.post(LEAVE);
        // The icon would stay until the pointer passes over it if the program ended first. Not waited for on the
        // tray's own thread, nor for ever when what is heard there waits for us.
        if std::thread::current().id() != self.thread {
            let _ = self.gone.recv_timeout(Duration::from_secs(2));
        }
    }
}

/// What the window's thread keeps. The window's procedure is called again from within a menu: nothing here is
/// borrowed while Windows is called.
struct Held {
    window: Cell<HWND>,
    asked: Arc<Mutex<Shown>>,
    seen: Arc<AtomicBool>,
    heard: Ear,
    icon: Cell<HICON>,
    /// The taskbar's word that it was made anew (Explorer was started again).
    taskbar: u32,
    tries: Cell<u32>,
    menu: Cell<bool>,
    leaving: Cell<bool>,
    key: Cell<Option<i32>>,
}

thread_local! {
    static HELD: RefCell<Option<Rc<Held>>> = const { RefCell::new(None) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn run(asked: Arc<Mutex<Shown>>, seen: Arc<AtomicBool>, heard: Ear, say: &mpsc::Sender<Result<isize, String>>) {
    sharp();
    let (class, word) = (wide("CodeArenaTray"), wide("TaskbarCreated"));
    // SAFETY: the names are NUL-ended and live for the calls; the class's procedure is `told`, which has the
    // signature Windows asks for and lives as long as the program; all else that is a pointer is null, which these
    // calls allow. A class that is there already (a second icon) is used as it is.
    #[allow(unsafe_code)]
    let (window, taskbar) = unsafe {
        let program = GetModuleHandleW(std::ptr::null());
        let made = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(told),
            hInstance: program,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&made);
        // An ordinary window that is never shown: one for messages alone does not hear `TaskbarCreated`.
        let window = CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            program,
            null_mut(),
        );
        (window, RegisterWindowMessageW(word.as_ptr()))
    };
    if window.is_null() {
        let _ = say.send(Err(std::io::Error::last_os_error().to_string()));
        return;
    }
    let held = Rc::new(Held {
        window: Cell::new(window),
        asked,
        seen,
        heard,
        icon: Cell::new(null_mut()),
        taskbar,
        tries: Cell::new(0),
        menu: Cell::new(false),
        leaving: Cell::new(false),
        key: Cell::new(None),
    });
    HELD.with(|h| *h.borrow_mut() = Some(held.clone()));
    held.add();
    let _ = say.send(Ok(window as isize));
    // SAFETY: the message is written by GetMessageW before it is read, and lives for the calls.
    #[allow(unsafe_code)]
    unsafe {
        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    HELD.with(|h| *h.borrow_mut() = None);
}

/// Asks for this thread's sizes and pictures in the screen's own points, not in ones made larger and blurred after.
/// Windows 10 has the call since 1607; without it the icon is only softer.
fn sharp() {
    const PER_MONITOR_AWARE_V2: isize = -4;
    let user = wide("user32.dll");
    // SAFETY: both names are NUL-ended; the function found has this signature (a handle taken and given back) by its
    // documentation, and user32 stays loaded.
    #[allow(unsafe_code)]
    unsafe {
        if let Some(found) =
            GetProcAddress(GetModuleHandleW(user.as_ptr()), c"SetThreadDpiAwarenessContext".as_ptr().cast())
        {
            let set: unsafe extern "system" fn(isize) -> isize = std::mem::transmute(found);
            set(PER_MONITOR_AWARE_V2);
        }
    }
}

/// The window's procedure.
#[allow(unsafe_code)]
unsafe extern "system" fn told(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let held = HELD.with(|h| h.borrow().clone());
    if held.is_some_and(|held| held.hear(message, w, l)) {
        return 0;
    }
    // SAFETY: what Windows gave is passed on as it came.
    unsafe { DefWindowProcW(window, message, w, l) }
}

impl Held {
    /// One message; false when it is not ours.
    fn hear(&self, message: u32, w: WPARAM, l: LPARAM) -> bool {
        match message {
            FROM_ICON => match l as u32 & 0xffff {
                NIN_SELECT => (self.heard)(Heard::Pressed),
                KEY_SELECT => self.key(),
                // Where the icon is, in two halves of 16 bits that may be below zero (a screen to the left).
                WM_CONTEXTMENU => {
                    self.open(i32::from(w as u16 as i16), i32::from((w >> 16) as u16 as i16));
                }
                _ => {}
            },
            CHANGED => self.change(),
            LEAVE => self.leave(),
            WM_TIMER if w == TIMER => {
                self.stop_timer();
                self.add();
            }
            WM_DESTROY => {
                self.remove();
                // SAFETY: ends this thread's own loop; no pointers.
                #[allow(unsafe_code)]
                unsafe {
                    PostQuitMessage(0);
                }
            }
            // The taskbar is new: it knows no icon of ours.
            m if m == self.taskbar && m != 0 => {
                self.tries.set(0);
                self.see(false);
                self.add();
            }
            _ => return false,
        }
        true
    }

    /// Enter on the icon says it twice.
    fn key(&self) {
        // SAFETY: no pointers; the time of the message at hand.
        #[allow(unsafe_code)]
        let now = unsafe { GetMessageTime() };
        let again = self.key.replace(Some(now)).is_some_and(|before| (0..500).contains(&now.wrapping_sub(before)));
        if !again {
            (self.heard)(Heard::Pressed);
        }
    }

    fn see(&self, seen: bool) {
        if self.seen.swap(seen, Ordering::Relaxed) != seen {
            (self.heard)(Heard::Seen(seen));
        }
    }

    /// The icon as it is asked for now, its picture made anew and the one before given back.
    fn about(&self) -> NOTIFYICONDATAW {
        let (picture, words) = {
            let asked = self.asked.lock().unwrap_or_else(PoisonError::into_inner);
            // SAFETY: a size of the system's; no pointers.
            #[allow(unsafe_code)]
            let want = unsafe { GetSystemMetrics(SM_CXSMICON) };
            (nearest(&asked.pictures, u32::try_from(want).unwrap_or(16)).cloned(), tip(&asked.words))
        };
        if let Some(picture) = picture {
            let side = picture.px as usize;
            let mut points = picture.bytes;
            points.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
            // One bit a point, in rows of whole 16: all "drawn", since the alpha says what is empty.
            let mask = vec![0u8; side.div_ceil(16) * 2 * side];
            // SAFETY: the mask and the points have the sizes that `side` says (`nearest` looked at the points) and
            // live for the call, which copies them.
            #[allow(unsafe_code)]
            let made =
                unsafe { CreateIcon(null_mut(), side as i32, side as i32, 1, 32, mask.as_ptr(), points.as_ptr()) };
            if !made.is_null() {
                self.no_icon(self.icon.replace(made));
            }
        }
        // SAFETY: all zeroes is a valid one: numbers, null handles and empty texts.
        #[allow(unsafe_code)]
        let mut about: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        about.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        about.hWnd = self.window.get();
        about.uID = ID;
        about.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        about.uCallbackMessage = FROM_ICON;
        about.hIcon = self.icon.get();
        about.szTip = words;
        about
    }

    /// The taskbar copies the picture: ours is given back once it has another.
    fn no_icon(&self, icon: HICON) {
        if !icon.is_null() {
            // SAFETY: one that CreateIcon made and nothing uses any longer.
            #[allow(unsafe_code)]
            unsafe {
                DestroyIcon(icon);
            }
        }
    }

    fn notify(&self, what: u32, about: &NOTIFYICONDATAW) -> bool {
        // SAFETY: the structure says its own size, lives for the call and names our window.
        #[allow(unsafe_code)]
        unsafe {
            Shell_NotifyIconW(what, about) != 0
        }
    }

    fn add(&self) {
        let mut about = self.about();
        // A busy taskbar may have added it and answered too late: then changing it works.
        let there = self.notify(NIM_ADD, &about) || self.notify(NIM_MODIFY, &about);
        if there {
            // To be said each time it is added.
            about.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            self.notify(NIM_SETVERSION, &about);
        } else if self.tries.get() < TRIES {
            self.tries.set(self.tries.get() + 1);
            // SAFETY: our own window, no function given.
            #[allow(unsafe_code)]
            unsafe {
                SetTimer(self.window.get(), TIMER, AGAIN_MS, None);
            }
        }
        self.see(there);
    }

    fn stop_timer(&self) {
        // SAFETY: our own window's timer; one that is not there is no error that matters.
        #[allow(unsafe_code)]
        unsafe {
            KillTimer(self.window.get(), TIMER);
        }
    }

    fn change(&self) {
        // Not there: it takes what is asked for then when it is added.
        if self.seen.load(Ordering::Relaxed) && !self.notify(NIM_MODIFY, &self.about()) {
            self.see(false);
        }
    }

    fn remove(&self) {
        self.stop_timer();
        // SAFETY: as in `about`.
        #[allow(unsafe_code)]
        let mut about: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        about.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        about.hWnd = self.window.get();
        about.uID = ID;
        self.notify(NIM_DELETE, &about);
        self.no_icon(self.icon.replace(null_mut()));
        self.seen.store(false, Ordering::Relaxed);
    }

    fn leave(&self) {
        self.leaving.set(true);
        // SAFETY: an open menu of this thread is closed; `open` then comes back and takes the window away. Else it
        // is taken away here, on the thread that made it.
        #[allow(unsafe_code)]
        unsafe {
            if self.menu.get() {
                EndMenu();
            } else {
                DestroyWindow(self.window.get());
            }
        }
    }

    /// The menu at this place of the screen, until a row is chosen or it is left.
    fn open(&self, x: i32, y: i32) {
        if self.menu.replace(true) {
            return;
        }
        let items = self.asked.lock().unwrap_or_else(PoisonError::into_inner).items.clone();
        // SAFETY: the menu is made, filled, shown and destroyed here on the window's own thread; each text is
        // NUL-ended and copied by the call it is given to. The window is brought to the front first, and sent an
        // empty message after: without the two a press beside the menu would not close it.
        #[allow(unsafe_code)]
        let chosen = unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                self.menu.set(false);
                return;
            }
            for (n, item) in items.iter().enumerate() {
                match item {
                    Item::Line => AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null()),
                    Item::Row { text, on, ticked, .. } => {
                        let grey = if *on { 0 } else { MF_GRAYED };
                        let tick = if *ticked == Some(true) { MF_CHECKED } else { 0 };
                        AppendMenuW(menu, MF_STRING | grey | tick, n + 1, label(text).as_ptr())
                    }
                };
            }
            SetForegroundWindow(self.window.get());
            // Where menus open to the left (a setting of the person's), this one does too.
            let side = if GetSystemMetrics(SM_MENUDROPALIGNMENT) != 0 { TPM_RIGHTALIGN } else { 0 };
            let how = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | side;
            let chosen = TrackPopupMenu(menu, how, x, y, 0, self.window.get(), std::ptr::null());
            PostMessageW(self.window.get(), WM_NULL, 0, 0);
            DestroyMenu(menu);
            chosen
        };
        self.menu.set(false);
        if self.leaving.get() {
            return self.leave();
        }
        // The rows as they were shown, whatever is asked for since.
        match usize::try_from(chosen).ok().and_then(|n| n.checked_sub(1)).and_then(|n| items.get(n)) {
            Some(Item::Row { id, .. }) => (self.heard)(Heard::Chosen(id.clone())),
            // Left with the keyboard: the taskbar takes the keys back.
            _ => {
                self.notify(NIM_SETFOCUS, &self.about());
            }
        }
    }
}

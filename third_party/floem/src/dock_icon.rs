//! Code Arena: the picture of the running program in the macOS Dock. winit's `set_window_icon` does nothing there, and
//! a program that is not inside an app bundle gets the system's picture for a command-line program.

use std::ffi::c_void;

use objc2::rc::{Allocated, Id};
use objc2::runtime::NSObject;
use objc2::{class, msg_send, msg_send_id};

/// Sets it from a PNG file's bytes. To be called on the main thread once the event loop is running: winit panics when
/// the shared application was made before its own.
pub(crate) fn set(png: &[u8]) {
    // SAFETY: documented AppKit and Foundation methods with their own argument types, on the main thread;
    // `dataWithBytes:length:` copies the bytes.
    unsafe {
        let data: Option<Id<NSObject>> = msg_send_id![
            class!(NSData),
            dataWithBytes: png.as_ptr().cast::<c_void>(),
            length: png.len()
        ];
        let Some(data) = data else { return };
        let image: Option<Allocated<NSObject>> = msg_send_id![class!(NSImage), alloc];
        let image: Option<Id<NSObject>> = msg_send_id![image, initWithData: &*data];
        let app: Option<Id<NSObject>> = msg_send_id![class!(NSApplication), sharedApplication];
        if let (Some(app), Some(image)) = (app, image) {
            let _: () = msg_send![&app, setApplicationIconImage: &*image];
        }
    }
}

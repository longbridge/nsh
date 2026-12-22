//! Whether a keyboard with keys is attached or connected
//! (`hardwareKeyboard()`): GameController's `GCKeyboard`, which knows every
//! one UIKit takes keys from. The framework is loaded on first use
//! (`dlopen`), as WebKit is.

use std::sync::OnceLock;

use objc2::{
    msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject},
};
use objc2_foundation::NSString;

/// The framework's handle, never closed; 0 when it does not load.
fn framework() -> usize {
    static HANDLE: OnceLock<usize> = OnceLock::new();
    *HANDLE.get_or_init(|| {
        let path = c"/System/Library/Frameworks/GameController.framework/GameController";
        // SAFETY: loads a system framework; the handle is never closed.
        let handle = unsafe { libc::dlopen(path.as_ptr(), libc::RTLD_LAZY) };
        if handle.is_null() {
            log::error!("cannot load GameController");
        }
        handle as usize
    })
}

/// Whether one is there now.
pub(crate) fn connected() -> bool {
    if framework() == 0 {
        return false;
    }
    let Some(class) = AnyClass::get(c"GCKeyboard") else {
        return false;
    };
    // SAFETY: `GCKeyboard`'s documented class property (iOS 14+): the
    // keyboards connected as one, nil without any.
    let keyboard: Option<Retained<AnyObject>> = unsafe { msg_send![class, coalescedKeyboard] };
    keyboard.is_some()
}

/// The notifications of one coming and going.
pub(crate) fn notifications() -> Vec<&'static NSString> {
    let framework = framework();
    if framework == 0 {
        return Vec::new();
    }
    [
        c"GCKeyboardDidConnectNotification",
        c"GCKeyboardDidDisconnectNotification",
    ]
    .into_iter()
    .filter_map(|name| {
        // SAFETY: the framework's exported `NSString *const`s: each symbol is
        // a pointer to an immortal string, or null when it has none.
        unsafe {
            let symbol = libc::dlsym(framework as *mut libc::c_void, name.as_ptr());
            symbol
                .cast::<Option<&'static NSString>>()
                .as_ref()
                .copied()?
        }
    })
    .collect()
}

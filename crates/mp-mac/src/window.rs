//! Reopen from the Dock. Hiding on close is done by the app with egui viewport
//! commands; see the crate documentation.

use std::cell::RefCell;

use objc2::runtime::{AnyObject, Bool, Imp, Sel};
use objc2::sel;

thread_local! {
    static REOPEN: RefCell<Option<Box<dyn Fn() + Send>>> = const { RefCell::new(None) };
}

/// Calls `reopen` when the user clicks the Dock icon or opens the app again,
/// whether or not the window is visible. Main thread only. A second call
/// replaces the handler.
pub fn install_reopen_handler(reopen: Box<dyn Fn() + Send>) -> Result<(), String> {
    type Method = unsafe extern "C-unwind" fn(&AnyObject, Sel, &AnyObject, Bool) -> Bool;
    // SAFETY: an `Imp` is a type-erased method pointer.
    let imp = unsafe { std::mem::transmute::<Method, Imp>(should_handle_reopen) };
    let types = if cfg!(target_arch = "aarch64") {
        c"B@:@B"
    } else {
        c"c@:@c"
    };
    crate::delegate::add_method(
        sel!(applicationShouldHandleReopen:hasVisibleWindows:),
        imp,
        types,
    )?;
    REOPEN.set(Some(reopen));
    Ok(())
}

unsafe extern "C-unwind" fn should_handle_reopen(
    _delegate: &AnyObject,
    _cmd: Sel,
    _app: &AnyObject,
    _has_visible_windows: Bool,
) -> Bool {
    REOPEN.with_borrow(|reopen| {
        if let Some(reopen) = reopen {
            reopen();
        }
    });
    // Let AppKit also do its default, which restores a minimised window.
    Bool::YES
}

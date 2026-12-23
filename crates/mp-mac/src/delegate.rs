//! Adds methods to winit's application delegate. winit owns the delegate and
//! implements neither the Dock menu nor reopen, and replacing the delegate
//! would break its event loop, so the methods are added to its class.

use std::ffi::CStr;

use objc2::ffi;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{MainThreadMarker, msg_send};
use objc2_app_kit::NSApplication;

/// `imp` must be an `extern "C-unwind"` method matching `types`.
///
/// Adding the same `imp` twice is fine. A method someone else already provides
/// is an error: a later winit that implements it must not be silently shadowed.
pub(crate) fn add_method(selector: Sel, imp: Imp, types: &CStr) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("must be called on the main thread")?;
    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: `-[NSApplication delegate]` returns an object or nil.
    let delegate: Option<Retained<AnyObject>> = unsafe { msg_send![&*app, delegate] };
    let delegate = delegate.ok_or("no application delegate yet: install after winit starts")?;
    let class: &AnyClass = delegate.class();
    if let Some(existing) = class.instance_method(selector) {
        return if existing.implementation() as usize == imp as usize {
            Ok(())
        } else {
            Err(format!("{class:?} already implements {selector:?}"))
        };
    }
    // SAFETY: the class is registered and alive, and the caller guarantees that
    // `imp` matches the type encoding.
    let added = unsafe {
        ffi::class_addMethod(
            std::ptr::from_ref(class).cast_mut(),
            selector,
            imp,
            types.as_ptr(),
        )
    };
    if added.as_bool() {
        Ok(())
    } else {
        Err(format!("could not add {selector:?} to {class:?}"))
    }
}

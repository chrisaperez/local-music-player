//! The traffic lights at (16, 18), which eframe cannot set, and sRGB colour
//! matching of the Metal layer (wgpu 30 already tags it on each configure; this
//! keeps it so if that changes). Plain Objective-C runtime calls, so no extra
//! dependency.

use std::ffi::{CStr, c_char, c_void};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};

type Id = *mut c_void;
type Sel = *const c_void;

#[derive(Clone, Copy, Default)]
#[repr(C)]
struct Frame {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[link(name = "objc")]
unsafe extern "C" {
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGColorSpaceSRGB: *const c_void;
    fn CGColorSpaceCreateWithName(name: *const c_void) -> *mut c_void;
}

fn sel(name: &CStr) -> Sel {
    // SAFETY: a NUL-terminated name.
    unsafe { sel_registerName(name.as_ptr()) }
}

/// `objc_msgSend` typed as the method being called. On arm64 every signature,
/// struct returns included, goes through this one symbol.
macro_rules! send {
    ($obj:expr, $sel:expr $(, $arg:expr => $ty:ty)* ; $ret:ty) => {{
        let f: unsafe extern "C" fn(Id, Sel $(, $ty)*) -> $ret =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        f($obj, $sel $(, $arg)*)
    }};
}

fn view(window: &impl HasWindowHandle) -> Option<Id> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::AppKit(handle) => Some(handle.ns_view.as_ptr()),
        _ => None,
    }
}

/// Puts the close button's top left corner 16 from the left and 18 from the
/// top. AppKit moves it back on resize, so call every frame; it does nothing
/// when already there. Main thread only.
#[cfg(target_arch = "aarch64")]
pub fn place_traffic_lights(window: &impl HasWindowHandle) {
    let Some(view) = view(window) else { return };
    // SAFETY: main thread, a live NSView from the window handle, and the
    // documented signatures of the AppKit methods.
    unsafe {
        let window: Id = send!(view, sel(c"window"); Id);
        if window.is_null() {
            return;
        }
        let button =
            |kind: usize| -> Id { send!(window, sel(c"standardWindowButton:"), kind => usize; Id) };
        let (close, mini) = (button(0), button(1));
        if close.is_null() || mini.is_null() {
            return;
        }
        let container: Id = send!(close, sel(c"superview"); Id);
        let titlebar: Id = send!(container, sel(c"superview"); Id);
        if titlebar.is_null() {
            return;
        }
        let close_frame: Frame = send!(close, sel(c"frame"); Frame);
        let mini_frame: Frame = send!(mini, sel(c"frame"); Frame);
        let spacing = mini_frame.x - close_frame.x;
        let window_frame: Frame = send!(window, sel(c"frame"); Frame);
        let height = close_frame.height + 2.0 * 18.0;
        let mut bar: Frame = send!(titlebar, sel(c"frame"); Frame);
        if bar.height == height && close_frame.x == 16.0 {
            return;
        }
        bar.height = height;
        bar.y = window_frame.height - height;
        send!(titlebar, sel(c"setFrame:"), bar => Frame; ());
        for kind in 0..3 {
            let b = button(kind);
            if b.is_null() {
                continue;
            }
            let mut frame: Frame = send!(b, sel(c"frame"); Frame);
            frame.x = 16.0 + kind as f64 * spacing;
            frame.y = 18.0;
            send!(b, sel(c"setFrameOrigin:"), frame.x => f64, frame.y => f64; ());
        }
    }
}

#[cfg(not(target_arch = "aarch64"))]
pub fn place_traffic_lights(_window: &impl HasWindowHandle) {}

/// Tags the window's Metal layers as sRGB, the space the theme colours are
/// written in. Returns whether a layer was found. Main thread only.
pub fn match_srgb(window: &impl HasWindowHandle) -> bool {
    let Some(view) = view(window) else {
        return false;
    };
    // SAFETY: main thread, a live NSView, documented signatures. The colour
    // space is retained by the layer; ours is deliberately kept.
    unsafe {
        let space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        let root: Id = send!(view, sel(c"layer"); Id);
        if root.is_null() || space.is_null() {
            return false;
        }
        let set = sel(c"setColorspace:");
        let apply = |layer: Id| -> bool {
            let responds: bool = send!(layer, sel(c"respondsToSelector:"), set => Sel; bool);
            if responds {
                send!(layer, set, space => *mut c_void; ());
            }
            responds
        };
        let mut found = apply(root);
        let layers: Id = send!(root, sel(c"sublayers"); Id);
        if !layers.is_null() {
            let count: usize = send!(layers, sel(c"count"); usize);
            for i in 0..count {
                let layer: Id = send!(layers, sel(c"objectAtIndex:"), i => usize; Id);
                found |= apply(layer);
            }
        }
        found
    }
}

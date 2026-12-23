//! The system's light or dark setting.

use std::cell::{OnceCell, RefCell};
use std::ffi::c_void;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::NSApplication;
use objc2_foundation::{
    NSKeyValueObservingOptions, NSObject, NSObjectNSKeyValueObserverRegistration, NSString,
    NSUserDefaults, ns_string,
};

/// The setting in System Settings, ignoring any theme the app forces on its own
/// window.
pub fn system_is_dark() -> bool {
    NSUserDefaults::standardUserDefaults()
        .stringForKey(ns_string!("AppleInterfaceStyle"))
        .is_some_and(|style| style.to_string() == "Dark")
}

type Changed = Box<dyn Fn(bool) + Send>;

thread_local! {
    static CHANGED: RefCell<Option<Changed>> = const { RefCell::new(None) };
    static OBSERVER: OnceCell<Retained<AppearanceObserver>> = const { OnceCell::new() };
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and there is no Drop.
    #[unsafe(super(NSObject))]
    #[name = "MPAppearanceObserver"]
    #[thread_kind = MainThreadOnly]
    struct AppearanceObserver;

    impl AppearanceObserver {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observed(
            &self,
            _key_path: Option<&NSString>,
            _object: Option<&AnyObject>,
            _change: Option<&AnyObject>,
            _context: *mut c_void,
        ) {
            CHANGED.with_borrow(|changed| {
                if let Some(changed) = changed {
                    changed(system_is_dark());
                }
            });
        }
    }
);

/// Calls `changed` on the main thread, with [`system_is_dark`], whenever the
/// application's appearance changes. Main thread only. A second call replaces
/// the callback.
///
/// It watches `NSApplication.effectiveAppearance`, which follows the system as
/// long as nothing sets an appearance on the application itself (egui's theme
/// commands only set the window's).
pub fn watch(changed: Box<dyn Fn(bool) + Send>) -> Result<(), String> {
    let mtm = MainThreadMarker::new().ok_or("must be called on the main thread")?;
    CHANGED.set(Some(changed));
    OBSERVER.with(|cell| {
        cell.get_or_init(|| {
            // SAFETY: plain NSObject initialiser.
            let observer: Retained<AppearanceObserver> =
                unsafe { msg_send![AppearanceObserver::alloc(mtm), init] };
            let app = NSApplication::sharedApplication(mtm);
            // SAFETY: the observer implements the callback and lives as long as
            // the main thread.
            unsafe {
                app.addObserver_forKeyPath_options_context(
                    &observer,
                    ns_string!("effectiveAppearance"),
                    NSKeyValueObservingOptions::empty(),
                    std::ptr::null_mut(),
                );
            }
            observer
        });
    });
    Ok(())
}

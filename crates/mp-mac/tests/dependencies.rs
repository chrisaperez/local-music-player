//! Proves the macOS crates build and link. Shows nothing and touches nothing.

use objc2::ClassType;
use objc2_app_kit::{NSApplication, NSMenu};
use objc2_foundation::NSString;

#[test]
fn objective_c_calls_work() {
    assert_eq!(NSString::from_str("Play").to_string(), "Play");
    assert_eq!(NSApplication::class().name(), c"NSApplication");
    assert_eq!(NSMenu::class().name(), c"NSMenu");
}

#[test]
fn dialog_and_trash_handles_build() {
    let _dialog = rfd::FileDialog::new().set_title("Choose your music folder");
    let _trash = trash::TrashContext::default();
}

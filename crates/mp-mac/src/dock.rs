//! The Dock right-click menu: current track, Play/Pause, Next, Previous.
//! AppKit adds its own items (Options, Show All Windows, Hide, Quit) below.

use std::cell::OnceCell;
use std::sync::Mutex;

use mp_core::PlayerCmd;
use mp_core::channel::Sender;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Imp, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{NSMenu, NSMenuItem};
use objc2_foundation::{NSObject, NSString};

struct State {
    commands: Option<Sender<PlayerCmd>>,
    label: Option<String>,
    playing: bool,
}

static STATE: Mutex<State> = Mutex::new(State {
    commands: None,
    label: None,
    playing: false,
});

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn send(command: PlayerCmd) {
    if let Some(commands) = &state().commands {
        // Fails only while quitting.
        let _ = commands.send(command);
    }
}

// One selector per item: AppKit does not promise that a Dock menu's action gets
// the menu item as its sender.
define_class!(
    // SAFETY: NSObject has no subclassing requirements and there is no Drop.
    #[unsafe(super(NSObject))]
    #[name = "MPDockTarget"]
    #[thread_kind = MainThreadOnly]
    struct DockTarget;

    impl DockTarget {
        #[unsafe(method(mpPlayPause:))]
        fn play_pause(&self, _sender: Option<&AnyObject>) {
            send(PlayerCmd::Toggle);
        }

        #[unsafe(method(mpNext:))]
        fn next(&self, _sender: Option<&AnyObject>) {
            send(PlayerCmd::Next);
        }

        #[unsafe(method(mpPrevious:))]
        fn previous(&self, _sender: Option<&AnyObject>) {
            send(PlayerCmd::Prev);
        }
    }
);

thread_local! {
    // Menu items hold their target weakly, so it lives here.
    static TARGET: OnceCell<Retained<DockTarget>> = const { OnceCell::new() };
}

/// Main thread only, after winit has started.
pub fn install(commands: Sender<PlayerCmd>) -> Result<(), String> {
    type Method = unsafe extern "C-unwind" fn(&AnyObject, Sel, &AnyObject) -> *mut NSMenu;
    // SAFETY: an `Imp` is a type-erased method pointer.
    let imp = unsafe { std::mem::transmute::<Method, Imp>(application_dock_menu) };
    crate::delegate::add_method(sel!(applicationDockMenu:), imp, c"@@:@")?;
    state().commands = Some(commands);
    Ok(())
}

/// What the menu shows the next time it opens. Pass `None` as the title when
/// nothing is loaded. Cheap; call it on every state change.
pub fn update(title: Option<&str>, artist: Option<&str>, playing: bool) {
    let label = title.map(|title| match artist {
        Some(artist) if !artist.is_empty() => format!("{title} \u{2014} {artist}"),
        _ => title.to_owned(),
    });
    let mut state = state();
    state.label = label;
    state.playing = playing;
}

unsafe extern "C-unwind" fn application_dock_menu(
    _delegate: &AnyObject,
    _cmd: Sel,
    _app: &AnyObject,
) -> *mut NSMenu {
    match MainThreadMarker::new() {
        Some(mtm) => Retained::autorelease_return(build_menu(mtm)),
        None => std::ptr::null_mut(),
    }
}

fn build_menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let (label, playing) = {
        let state = state();
        (state.label.clone(), state.playing)
    };
    let target = TARGET.with(|cell| {
        cell.get_or_init(|| {
            // SAFETY: plain NSObject initialiser.
            unsafe { msg_send![DockTarget::alloc(mtm), init] }
        })
        .clone()
    });
    let menu = NSMenu::new(mtm);
    // Without this AppKit re-enables the disabled track line.
    menu.setAutoenablesItems(false);
    if let Some(label) = label {
        let item = item(mtm, &label, None);
        item.setEnabled(false);
        menu.addItem(&item);
        menu.addItem(&NSMenuItem::separatorItem(mtm));
    }
    let toggle = if playing { "Pause" } else { "Play" };
    for (title, action) in [
        (toggle, sel!(mpPlayPause:)),
        ("Next", sel!(mpNext:)),
        ("Previous", sel!(mpPrevious:)),
    ] {
        let item = item(mtm, title, Some(action));
        // SAFETY: `target` implements each of these actions and outlives the menu.
        unsafe { item.setTarget(Some(&target)) };
        menu.addItem(&item);
    }
    menu
}

fn item(mtm: MainThreadMarker, title: &str, action: Option<Sel>) -> Retained<NSMenuItem> {
    // SAFETY: the action, when given, is one `DockTarget` implements.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            action,
            &NSString::new(),
        )
    }
}

//! Native open dialogs, as sheets on the app's window.
//!
//! rfd's blocking calls would run a nested event loop inside winit's, so these
//! return at once and report the choice later, on a background thread.

use std::future::Future;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

use objc2::MainThreadMarker;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use rfd::AsyncFileDialog;

/// Chooses one folder. `parent` is `eframe::Frame` or anything with a window
/// handle. Main thread only; `done` runs on another thread, with `None` if the
/// user cancelled.
pub fn pick_folder<W: HasWindowHandle + HasDisplayHandle + ?Sized>(
    parent: &W,
    title: &str,
    done: impl FnOnce(Option<PathBuf>) + Send + 'static,
) {
    let choice = dialog(parent, title).pick_folder();
    when_ready(choice, |folder| {
        done(folder.map(|f| f.path().to_owned()));
    });
}

/// Chooses one file with one of `extensions` (without dots). See
/// [`pick_folder`] for the threads.
pub fn pick_file<W: HasWindowHandle + HasDisplayHandle + ?Sized>(
    parent: &W,
    title: &str,
    extensions: &[&str],
    done: impl FnOnce(Option<PathBuf>) + Send + 'static,
) {
    let choice = dialog(parent, title)
        .add_filter(title, extensions)
        .pick_file();
    when_ready(choice, |file| done(file.map(|f| f.path().to_owned())));
}

/// Like [`pick_file`] for several files; empty if the user cancelled.
pub fn pick_files<W: HasWindowHandle + HasDisplayHandle + ?Sized>(
    parent: &W,
    title: &str,
    extensions: &[&str],
    done: impl FnOnce(Vec<PathBuf>) + Send + 'static,
) {
    let choice = dialog(parent, title)
        .add_filter(title, extensions)
        .pick_files();
    when_ready(choice, |files| {
        let files = files.unwrap_or_default();
        done(files.iter().map(|f| f.path().to_owned()).collect());
    });
}

fn dialog<W: HasWindowHandle + HasDisplayHandle + ?Sized>(
    parent: &W,
    title: &str,
) -> AsyncFileDialog {
    // rfd assumes the main thread without checking.
    assert!(
        MainThreadMarker::new().is_some(),
        "dialogs must be opened on the main thread"
    );
    AsyncFileDialog::new().set_title(title).set_parent(parent)
}

/// A minimal executor: one thread per open dialog.
fn when_ready<T: 'static>(
    future: impl Future<Output = T> + Send + 'static,
    done: impl FnOnce(T) + Send + 'static,
) {
    struct Unpark(Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    thread::spawn(move || {
        let waker = Waker::from(Arc::new(Unpark(thread::current())));
        let mut context = Context::from_waker(&waker);
        let mut future = pin!(future);
        loop {
            if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
                return done(value);
            }
            thread::park();
        }
    });
}

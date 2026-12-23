//! Queue and transport logic on its own thread. It runs without the UI, so tracks advance while the
//! window is hidden.
//!
//! # Building it
//!
//! ```ignore
//! let player = mp_player::spawn(mp_player::PlayerDeps {
//!     output: Box::new(mp_audio::Engine::new()?),
//!     recommender: Box::new(recommender),      // mp_core::recommend
//!     sink: Box::new(store.clone()),           // Store is a PlaySink and cheap to clone
//!     clock: Box::new(mp_core::SystemClock),
//!     random: Box::new(mp_core::SystemRandom),
//!     on_change: Box::new(move || ctx.request_repaint()),
//! });
//! ```
//!
//! `on_change` runs on the player thread and must not block or call back into
//! the handle's [`PlayerHandle::shutdown`]. It fires after the snapshot changed:
//! on state changes, and about four times a second while playing. While paused
//! or stopped the thread sleeps until a command or an audio event arrives.
//!
//! # Startup
//!
//! The player starts empty and knows no tracks. Send, in this order:
//!
//! 1. `SetVolume(settings.volume)`, `SetShuffle`, `SetRepeat`,
//!    `SetNormalization`, `SetAutoplay`
//! 2. `LibraryChanged(library)`, and again after every scan or import. Ids
//!    that are not in the latest library are ignored by `PlayList`,
//!    `AddToQueue` and `PlayNext`.
//!
//! # Persisting settings
//!
//! Commands are asynchronous, and the first snapshots still hold the defaults,
//! so do not save settings by watching the snapshot. Save when the user
//! changes something, as `persistPlayerPrefs` does: the value you send with
//! `SetVolume` (linear gain), `SetShuffle`, `SetAutoplay` and
//! `SetNormalization`. For the repeat button send
//! `SetRepeat(snapshot.repeat.cycled())` and save that value.
//!
//! # Using the handle
//!
//! * [`PlayerHandle::send`] for the UI; [`PlayerHandle::commands`] gives media
//!   keys and the Dock menu their own sender.
//! * [`PlayerHandle::snapshot`] is a copy, including the whole of up next, so
//!   take it once per frame or per change. Up next is not truncated (the
//!   JavaScript shows the first 60).
//! * [`PlayerHandle::events`]: `TrackFailed` means "show a toast"; the player
//!   has already moved on. Every receiver shares one queue, so read it in one
//!   place.
//! * The player does not publish Now Playing; do that from the snapshot.
//!
//! # Shutdown
//!
//! On quit (`App::on_exit`) call [`PlayerHandle::shutdown`]. It sends
//! `Shutdown` and joins the thread, so the current play is recorded before the
//! process exits. Dropping the handle does the same.

mod autoplay;
mod playlog;
mod queue;
#[cfg(test)]
mod tests;
mod worker;

use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use mp_core::channel::{Receiver, Sender, unbounded};
use mp_core::{
    AudioOutput, Clock, PlaySink, PlayerCmd, PlayerEvent, Random, Recommender, Snapshot,
};

/// Everything the player thread takes, so tests can fake all of it.
pub struct PlayerDeps {
    pub output: Box<dyn AudioOutput>,
    pub recommender: Box<dyn Recommender>,
    pub sink: Box<dyn PlaySink>,
    pub clock: Box<dyn Clock>,
    pub random: Box<dyn Random>,
    /// Called from the player thread after the snapshot changes, to wake the
    /// UI and update Now Playing.
    pub on_change: Box<dyn Fn() + Send>,
}

/// The rest of the app's view of the player thread.
pub struct PlayerHandle {
    commands: Sender<PlayerCmd>,
    events: Receiver<PlayerEvent>,
    snapshot: Arc<Mutex<Snapshot>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl PlayerHandle {
    /// For media keys and the Dock menu.
    pub fn commands(&self) -> Sender<PlayerCmd> {
        self.commands.clone()
    }

    pub fn send(&self, cmd: PlayerCmd) {
        // Fails only after shutdown, when there is nothing left to do.
        let _ = self.commands.send(cmd);
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snapshot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn events(&self) -> Receiver<PlayerEvent> {
        self.events.clone()
    }

    /// Records the current play and ends the thread, waiting for both.
    pub fn shutdown(&self) {
        self.send(PlayerCmd::Shutdown);
        let thread = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(thread) = thread
            && thread.join().is_err()
        {
            eprintln!("[player] the player thread panicked");
        }
    }
}

impl Drop for PlayerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub fn spawn(deps: PlayerDeps) -> PlayerHandle {
    let (commands, command_receiver) = unbounded();
    let (event_sender, events) = unbounded();
    let snapshot = Arc::new(Mutex::new(Snapshot::default()));
    let shared = snapshot.clone();
    let (deps, on_change) = deps.split();
    let audio = deps.output.events();
    let core = worker::Core::new(deps, event_sender);
    let thread = std::thread::Builder::new()
        .name("mp-player".into())
        .spawn(move || worker::run(core, command_receiver, audio, &shared, &on_change));
    let thread = match thread {
        Ok(thread) => Some(thread),
        // Commands then go nowhere; the app can still be browsed.
        Err(error) => {
            eprintln!("[player] could not start the player thread: {error}");
            None
        }
    };
    PlayerHandle {
        commands,
        events,
        snapshot,
        thread: Mutex::new(thread),
    }
}

//! The types and traits the crates share.

mod audio;
mod library;
mod player;
mod services;

pub use audio::{AudioError, AudioEvent, AudioOutput};
pub use library::{Duplicate, Library, Track, TrackId};
pub use player::{PlayerCmd, PlayerEvent, Repeat, Slot, Snapshot};
pub use services::{
    Clock, ExcludeSet, Play, PlaySink, Random, Recommender, SystemClock, SystemRandom,
};

// Everything that crosses a thread boundary must stay Send + Sync.
const _: () = {
    const fn send_sync<T: Send + Sync>() {}
    send_sync::<Track>();
    send_sync::<Library>();
    send_sync::<Duplicate>();
    send_sync::<PlayerCmd>();
    send_sync::<PlayerEvent>();
    send_sync::<Snapshot>();
    send_sync::<AudioEvent>();
    send_sync::<AudioError>();
    send_sync::<Play>();
    send_sync::<ExcludeSet>();
};

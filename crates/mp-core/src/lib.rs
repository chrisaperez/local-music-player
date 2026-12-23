//! Types, rules and storage shared by every crate of the player.
//! No UI, audio or platform dependencies belong here.
//!
//! The `contracts` items (re-exported at the crate root) are the interfaces
//! between crates; changing one affects all of them.

mod contracts;
pub use contracts::*;

pub mod volume;

pub mod ids;
pub mod metadata;
pub mod migrate;
pub mod store;

pub mod grouping;
pub mod recap;
pub mod recommend;
pub mod search;
pub mod smart;
pub mod spotify;

/// The channel type used by the contracts (`Sender` / `Receiver`).
pub use crossbeam_channel as channel;

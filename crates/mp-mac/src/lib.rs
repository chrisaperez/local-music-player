//! The macOS shell: media keys and Now Playing, Dock menu, hide and reopen,
//! file dialogs, Trash and system theme.
//!
//! # How the app must call this crate
//!
//! ## Init order
//!
//! Everything is installed once, on the main thread, **inside the closure given
//! to `eframe::run_native`**. winit has created its application delegate by
//! then; before that, [`dock::install`] and [`window::install_reopen_handler`]
//! return an error.
//!
//! ```ignore
//! let (commands, player_rx) = mp_core::channel::unbounded(); // to the player thread
//! eframe::run_native("Music Player Native", options, Box::new(move |cc| {
//!     let media = mp_mac::media::MediaKeys::new(commands.clone())?;
//!     mp_mac::dock::install(commands.clone())?;
//!     let ctx = cc.egui_ctx.clone();
//!     mp_mac::window::install_reopen_handler(Box::new(move || {
//!         ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
//!         ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
//!     }))?;
//!     let ctx = cc.egui_ctx.clone();
//!     mp_mac::theme::watch(Box::new(move |_dark| ctx.request_repaint()))?;
//!     Ok(Box::new(App { media, /* .. */ }))
//! }));
//! ```
//!
//! ## Commands
//!
//! Media keys, Control Center and the Dock menu send [`mp_core::PlayerCmd`]
//! (`Toggle`, `Play`, `Pause`, `Next`, `Prev`, `Seek`, `SeekBy`) on the
//! `Sender` given above. This crate never touches the player or the UI. Use an
//! unbounded channel: the sender is called on the main thread.
//!
//! ## Publishing what plays
//!
//! Call [`media::MediaKeys::update`] and [`dock::update`] from `App::logic`,
//! not `App::ui`: `ui` does not run while the window is hidden. Both are cheap
//! when nothing changed, so call them every time. `logic` only runs while
//! hidden if something calls `Context::request_repaint`, so the player thread's
//! "state changed" notification must do that, or Now Playing and the Dock menu
//! go stale after a media key.
//!
//! ## Hide on close
//!
//! The red button asks to close; cancel that and hide instead, in `App::logic`:
//!
//! ```ignore
//! if ctx.input(|i| i.viewport().close_requested()) && !self.really_quit {
//!     ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
//!     ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
//! }
//! ```
//!
//! If the app itself wants to end (`--screenshot`, `--timings`), set
//! `really_quit` before sending `ViewportCommand::Close`.
//!
//! ## Quitting
//!
//! ⌘Q, the menu's Quit and the Dock's Quit need no code. winit's default menu
//! sends `terminate:`, which does **not** raise `close_requested`, so the hide
//! logic above cannot block it. eframe calls `App::on_exit` and then the process
//! exits: **`run_native` never returns**. Record the current play in `on_exit`
//! (send `PlayerCmd::Shutdown` and join the player thread there). Anything
//! after `run_native`, and any destructor outside the app, does not run.
//! Do not call `terminate:` from inside `logic` or `ui`.
//!
//! ## Threads
//!
//! | Call | Thread |
//! |---|---|
//! | `MediaKeys` (not `Send`), `dock::install`, `install_reopen_handler`, `theme::watch`, `dialogs::*` | main |
//! | `dock::update`, `theme::system_is_dark`, `trash::move_to_trash` | any |
//!
//! `move_to_trash` touches the disk, so call it off the UI thread. Dialog
//! results arrive on a background thread.

mod delegate;
pub mod dialogs;
pub mod dock;
pub mod media;
pub mod theme;
pub mod trash;
pub mod window;

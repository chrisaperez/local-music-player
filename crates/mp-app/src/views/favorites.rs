//! The Favorites screen (`renderFavorites`), in heart order.

use crate::state::AppState;
use crate::table::{self, LIST_COLUMNS, Table};
use crate::widgets::{self, Cover, DetailHead};

#[derive(Default)]
pub struct State {
    /// The library and favorites revisions `rows` was built for.
    key: Option<(u64, u64)>,
    meta: String,
    rows: Vec<usize>,
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State) {
    let key = (app.revs.library, app.revs.favorites);
    if state.key != Some(key) {
        state.rows = app.favorite_tracks();
        let total: f64 = state
            .rows
            .iter()
            .filter_map(|&i| app.library.tracks.get(i))
            .map(|t| f64::from(t.duration))
            .sum();
        state.meta = format!(
            "{} songs, {} · every song you ♥",
            state.rows.len(),
            table::fmt_total(total)
        );
        state.key = Some(key);
    }
    let (meta, rows) = (&state.meta, &state.rows);
    widgets::page(ui, app, |ui, app| {
        widgets::detail_header(
            ui,
            app,
            DetailHead {
                kind: "Playlist",
                title: "Favorites",
                description: "",
                meta,
                cover: Cover::Solid,
                round: false,
            },
        );
        if rows.is_empty() {
            let p = app.theme;
            widgets::empty_state(
                ui,
                &p,
                "No favorites yet",
                "Click the ♥ on any song — here, in lists, or in the player bar.",
            );
            return;
        }
        widgets::detail_actions(ui, app, |ui, app| {
            let p = app.theme;
            if widgets::play_big(ui, &p).clicked() {
                app.play_rows(rows, 0, None);
            }
            if widgets::button(ui, &p, "Shuffle", false).clicked() {
                app.shuffle_play(app.catalog.ids(rows));
            }
            if widgets::button(ui, &p, "Add to queue", false).clicked() {
                app.add_to_queue(app.catalog.ids(rows));
                app.toast(format!("{} added to queue", rows.len()));
            }
        });
        Table::new(rows, &LIST_COLUMNS).show(ui, app);
    });
}

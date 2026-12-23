//! The Songs screen (`renderSongs`).

use mp_core::grouping::SongSort;

use crate::icons::Icon;
use crate::state::AppState;
use crate::table::{SONG_COLUMNS, Table};
use crate::widgets;

#[derive(Default)]
pub struct State {
    /// What `rows` was sorted for.
    key: Option<(u64, SongSort)>,
    rows: Vec<usize>,
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State) {
    let key = (app.revs.library, app.song_sort);
    if state.key != Some(key) {
        state.rows = app.catalog.sorted_songs(app.song_sort);
        state.key = Some(key);
    }
    let rows = &state.rows;
    widgets::page(ui, app, |ui, app| {
        let p = app.theme;
        let sub = format!("{} songs in your library", app.library.len());
        widgets::view_head(ui, app, "Songs", Some(&sub), |ui, app| {
            if widgets::button(ui, &p, "Shuffle", false).clicked() {
                app.shuffle_play(app.catalog.ids(rows));
            }
            if widgets::icon_button(ui, &p, Icon::Play, "Play all", true).clicked() {
                app.play_rows(rows, 0, None);
            }
        });
        if rows.is_empty() {
            if app.scanning {
                widgets::empty_state(ui, &p, "Scanning your library…", "");
            } else if app.loaded {
                widgets::empty_library(ui, &p);
            }
            return;
        }
        Table::new(rows, &SONG_COLUMNS).sortable().show(ui, app);
    });
}

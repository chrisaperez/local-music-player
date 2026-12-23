//! The Genre screen (`renderGenre`).

use mp_core::metadata::display_genre;

use crate::actions::MenuRequest;
use crate::nav::Route;
use crate::state::AppState;
use crate::table::{Column, Table};
use crate::widgets;

const COLUMNS: [Column; 5] = [
    Column::Index,
    Column::TitleArt,
    Column::Album,
    Column::Year,
    Column::Duration,
];

#[derive(Default)]
pub struct State {
    /// What `rows` was built for.
    key: Option<(u64, String)>,
    title: String,
    rows: Vec<usize>,
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State, genre: &str) {
    let built = state
        .key
        .as_ref()
        .is_some_and(|(rev, g)| *rev == app.revs.library && g == genre);
    if !built {
        state.rows = app.catalog.genre_tracks(genre);
        state.title = display_genre(genre).to_string();
        state.key = Some((app.revs.library, genre.to_string()));
    }
    if state.rows.is_empty() {
        if app.loaded && !app.scanning {
            app.replace_route(Route::Genres);
        }
        return;
    }
    let (title, rows) = (&state.title, &state.rows);
    widgets::page(ui, app, |ui, app| {
        let sub = format!("{} songs", rows.len());
        widgets::view_head(ui, app, title, Some(&sub), |_, _| {});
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
            let add = widgets::button(ui, &p, "Add to playlist…", false);
            if add.clicked() {
                let at = add.interact_pointer_pos().unwrap_or(add.rect.center());
                let ids = app.catalog.ids(rows);
                let header = format!("Add {} songs to playlist", ids.len());
                app.menu = Some((at, MenuRequest::AddToPlaylist { ids, header }));
            }
        });
        // This screen's actions have 24 px below them, not 22.
        ui.add_space(2.0);
        Table::new(rows, &COLUMNS).show(ui, app);
    });
}

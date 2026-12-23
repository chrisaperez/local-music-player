//! The On Repeat screen (`renderOnRepeat`), and what it shares with Discover
//! Mix.

use std::path::PathBuf;

use mp_core::TrackId;

use crate::state::AppState;
use crate::table::{LIST_COLUMNS, Table};
use crate::widgets::{self, Cover, DetailHead};

/// A smart list resolved to library rows.
#[derive(Default)]
pub(super) struct Mix {
    key: Option<u64>,
    ids: Vec<TrackId>,
    pub rows: Vec<usize>,
    art: Option<PathBuf>,
}

impl Mix {
    /// Resolves `ids` again when they or the library changed.
    pub fn update(&mut self, app: &AppState, ids: &[TrackId]) {
        if self.key == Some(app.revs.library) && self.ids == ids {
            return;
        }
        self.key = Some(app.revs.library);
        self.ids = ids.to_vec();
        self.rows = ids
            .iter()
            .filter_map(|id| app.library.index_of(id))
            .collect();
        self.art = self
            .rows
            .first()
            .and_then(|&i| app.library.tracks[i].art_path.clone());
    }

    pub fn header(&self, ui: &mut egui::Ui, app: &mut AppState, title: &str, meta: &str) {
        widgets::detail_header(
            ui,
            app,
            DetailHead {
                kind: "Smart Playlist",
                title,
                description: "",
                meta,
                cover: Cover::Art(self.art.as_deref()),
                round: false,
            },
        );
    }

    /// The round play button and "Add all to queue".
    pub fn play_buttons(&self, ui: &mut egui::Ui, app: &mut AppState) {
        let p = app.theme;
        if widgets::play_big(ui, &p).clicked() {
            app.play_rows(&self.rows, 0, None);
        }
        if widgets::button(ui, &p, "Add all to queue", false).clicked() {
            let ids = app.catalog.ids(&self.rows);
            let n = ids.len();
            app.add_to_queue(ids);
            app.toast(format!("{n} added to queue"));
        }
    }

    pub fn table(&self, ui: &mut egui::Ui, app: &mut AppState) {
        Table::new(&self.rows, &LIST_COLUMNS).show(ui, app);
    }
}

#[derive(Default)]
pub struct State {
    mix: Mix,
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State) {
    state.mix.update(app, &app.on_repeat);
    let mix = &state.mix;
    widgets::page(ui, app, |ui, app| {
        mix.header(
            ui,
            app,
            "On Repeat",
            "Your most-played songs over the last 30 days · updates weekly",
        );
        if mix.rows.is_empty() {
            widgets::empty_state(
                ui,
                &app.theme,
                "Nothing on repeat yet",
                "Play songs a few times and they’ll show up here. This list refreshes every week.",
            );
            return;
        }
        widgets::detail_actions(ui, app, |ui, app| mix.play_buttons(ui, app));
        mix.table(ui, app);
    });
}

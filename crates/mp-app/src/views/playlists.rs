//! The Playlists screen (`renderAllPlaylists`).

use std::path::PathBuf;

use chrono::TimeZone;
use egui::{Align2, Id, pos2};
use mp_core::TrackId;

use crate::actions::{MenuRequest, Modal};
use crate::cards::{self, CARD_GAP, CARD_MIN, Card, CardCover};
use crate::fonts::font;
use crate::nav::Route;
use crate::state::AppState;
use crate::table::fmt_total;
use crate::widgets::{self, put};

struct Entry {
    id: String,
    name: String,
    /// Songs and length, created, last played.
    lines: [String; 3],
    custom: Option<PathBuf>,
    /// Up to four different covers of its songs.
    arts: Vec<PathBuf>,
    songs: Vec<TrackId>,
}

#[derive(Default)]
pub struct State {
    key: Option<(u64, u64)>,
    cards: Vec<Entry>,
}

/// `toLocaleDateString()`, with `missing` for no time.
fn date(ms: f64, missing: &str) -> String {
    (ms > 0.0)
        .then(|| chrono::Local.timestamp_millis_opt(ms as i64).single())
        .flatten()
        .map_or_else(
            || missing.to_string(),
            |d| d.format("%-m/%-d/%Y").to_string(),
        )
}

fn build(app: &AppState) -> Vec<Entry> {
    let refs = app.refs();
    app.playlists
        .iter()
        .map(|pl| {
            let tracks = pl.tracks(&refs);
            let total: f64 = tracks.iter().map(|t| f64::from(t.duration)).sum();
            let mut arts: Vec<PathBuf> = Vec::new();
            for art in tracks.iter().filter_map(|t| t.art_path.as_ref()) {
                if arts.len() < 4 && !arts.contains(art) {
                    arts.push(art.clone());
                }
            }
            Entry {
                id: pl.id.clone(),
                name: pl.name.clone(),
                lines: [
                    format!("{} songs · {}", tracks.len(), fmt_total(total)),
                    format!("Created: {}", date(pl.created_at, "Unknown")),
                    format!(
                        "Last played: {}",
                        date(pl.last_played.unwrap_or(0.0), "Never")
                    ),
                ],
                custom: pl.cover_path.clone(),
                arts,
                songs: tracks.iter().map(|t| t.id.clone()).collect(),
            }
        })
        .collect()
}

/// A title and three lines under it.
fn height(width: f32) -> f32 {
    width + 89.0
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State) {
    let key = (app.revs.library, app.revs.playlists);
    if state.key != Some(key) {
        state.key = Some(key);
        state.cards = build(app);
    }
    widgets::page(ui, app, |ui, app| {
        let count = format!("{} playlists", state.cards.len());
        widgets::view_head(ui, app, "Playlists", Some(&count), |ui, app| {
            let p = app.theme;
            if widgets::button(ui, &p, "New Playlist", true).clicked() {
                app.modal = Some(Modal::NewPlaylist { seed: Vec::new() });
            }
        });
        let p = app.theme;
        if state.cards.is_empty() {
            widgets::empty_library(ui, &p);
            return;
        }
        cards::grid(
            ui,
            state.cards.len(),
            CARD_MIN,
            CARD_GAP,
            height,
            |ui, i, rect| {
                let entry = &state.cards[i];
                let cover = match (&entry.custom, entry.arts.as_slice()) {
                    (Some(custom), _) => CardCover::Art(Some(custom)),
                    (None, [a, b, c, d]) => CardCover::Mosaic([a, b, c, d]),
                    (None, [first, ..]) => CardCover::Art(Some(first)),
                    (None, []) => CardCover::Solid,
                };
                let card = Card {
                    title: &entry.name,
                    sub: "",
                    note: &[],
                    cover,
                    round: false,
                    play_button: true,
                };
                let id = Id::unique(("playlist-card", &entry.id));
                let response = cards::card(ui, app, id, rect, &card);
                // `.pl-card-sub` sits higher than the card's own second line.
                let mut y = rect.top() + rect.width() - 14.0 + 12.0 + 18.0 + 5.0;
                for line in &entry.lines {
                    let text = widgets::elided(
                        ui,
                        line,
                        font(400, 12.0),
                        app.theme.dim,
                        rect.width() - 28.0,
                    );
                    put(
                        ui.painter(),
                        pos2(rect.left() + 14.0, y + 9.0),
                        Align2::LEFT_CENTER,
                        text,
                    );
                    y += 18.0;
                }
                if response.play {
                    app.play_list(entry.songs.clone(), 0, Some(&entry.id));
                }
                if response.clicked {
                    app.navigate(Route::Playlist(entry.id.clone()));
                }
                if let Some(at) = response.menu {
                    app.menu = Some((at, MenuRequest::Playlist(entry.id.clone())));
                }
            },
        );
    });
}

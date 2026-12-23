//! The Artists screen (`renderArtists`), and the round card grid that search
//! uses too.

use std::path::PathBuf;

use egui::Ui;
use mp_core::grouping::Artist;

use super::albums;
use crate::cards::{self, CARD_GAP, CARD_MIN, Card, CardCover};
use crate::nav::Route;
use crate::state::AppState;
use crate::widgets;

pub struct ArtistCard {
    pub name: String,
    sub: String,
    art: Option<PathBuf>,
}

impl ArtistCard {
    pub fn new(artist: &Artist) -> Self {
        Self {
            name: artist.name.clone(),
            sub: counts(artist),
            art: artist.art.clone(),
        }
    }
}

/// "2 albums · 12 songs".
pub fn counts(artist: &Artist) -> String {
    let s = if artist.album_count == 1 { "" } else { "s" };
    format!(
        "{} album{s} · {} songs",
        artist.album_count,
        artist.tracks.len()
    )
}

pub fn artist_grid(ui: &mut Ui, app: &mut AppState, artists: &[ArtistCard]) {
    cards::grid(
        ui,
        artists.len(),
        CARD_MIN,
        CARD_GAP,
        albums::card_height,
        |ui, i, rect| {
            let artist = &artists[i];
            let id = ui.scope_id().with(("artist", &artist.name));
            let card = Card {
                title: &artist.name,
                sub: &artist.sub,
                note: &[],
                cover: CardCover::Art(artist.art.as_deref()),
                round: true,
                play_button: false,
            };
            if cards::card(ui, app, id, rect, &card).clicked {
                app.navigate(Route::Artist(artist.name.clone()));
            }
        },
    );
}

#[derive(Default)]
pub struct State {
    /// What `cards` was built for.
    key: Option<u64>,
    cards: Vec<ArtistCard>,
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State) {
    if state.key != Some(app.revs.library) {
        state.cards = app.catalog.artists().iter().map(ArtistCard::new).collect();
        state.key = Some(app.revs.library);
    }
    let artists = &state.cards;
    widgets::page(ui, app, |ui, app| {
        let p = app.theme;
        let sub = format!("{} artists", artists.len());
        widgets::view_head(ui, app, "Artists", Some(&sub), |_, _| {});
        if artists.is_empty() {
            if app.scanning {
                widgets::empty_state(ui, &p, "Scanning your library…", "");
            } else if app.loaded {
                widgets::empty_library(ui, &p);
            }
            return;
        }
        artist_grid(ui, app, artists);
    });
}

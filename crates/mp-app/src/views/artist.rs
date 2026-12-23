//! The Artist screen (`renderArtistDetail`).

use std::path::PathBuf;

use mp_core::grouping::AlbumSort;

use super::albums::{AlbumCard, album_grid};
use super::artists;
use crate::nav::Route;
use crate::state::AppState;
use crate::widgets::{self, Cover, DetailHead};

#[derive(Default)]
pub struct State {
    /// What `artist` was built for.
    key: Option<(u64, AlbumSort, String)>,
    artist: Option<Page>,
}

struct Page {
    name: String,
    meta: String,
    art: Option<PathBuf>,
    /// In track order.
    rows: Vec<usize>,
    albums: Vec<AlbumCard>,
}

fn build(app: &AppState, name: &str) -> Option<Page> {
    let artist = app.catalog.artist(name)?;
    let albums = app
        .catalog
        .artist_albums(artist, app.album_sort)
        .into_iter()
        .map(|a| AlbumCard::new(a, a.year.map_or_else(String::new, |y| y.to_string())))
        .collect();
    Some(Page {
        name: artist.name.clone(),
        meta: artists::counts(artist),
        art: artist.art.clone(),
        rows: app.catalog.artist_tracks(artist),
        albums,
    })
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State, name: &str) {
    let built = state.key.as_ref().is_some_and(|(rev, sort, n)| {
        *rev == app.revs.library && *sort == app.album_sort && n == name
    });
    if !built {
        state.artist = build(app, name);
        state.key = Some((app.revs.library, app.album_sort, name.to_string()));
    }
    let Some(artist) = &state.artist else {
        if app.loaded && !app.scanning {
            app.replace_route(Route::Artists);
        }
        return;
    };
    widgets::page(ui, app, |ui, app| {
        widgets::detail_header(
            ui,
            app,
            DetailHead {
                kind: "Artist",
                title: &artist.name,
                description: "",
                meta: &artist.meta,
                cover: Cover::Art(artist.art.as_deref()),
                round: true,
            },
        );
        widgets::detail_actions(ui, app, |ui, app| {
            let p = app.theme;
            if widgets::play_big(ui, &p).clicked() {
                app.play_rows(&artist.rows, 0, None);
            }
            if widgets::button(ui, &p, "Add to queue", false).clicked() {
                app.add_to_queue(app.catalog.ids(&artist.rows));
                app.toast(format!("{} added to queue", artist.rows.len()));
            }
        });
        if !artist.albums.is_empty() {
            let p = app.theme;
            widgets::section_title(ui, &p, "Albums");
            album_grid(ui, app, &artist.albums, true);
        }
    });
}

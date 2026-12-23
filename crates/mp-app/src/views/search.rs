//! The Search screen (`renderSearch`). The top bar debounces the query.

use egui::{Align2, Color32, CursorIcon, Rect, Sense, Ui, pos2, vec2};
use mp_core::grouping::AlbumSort;
use mp_core::metadata::display_genre;
use mp_core::search::search;

use super::albums::{AlbumCard, album_grid};
use super::artists::{ArtistCard, artist_grid};
use crate::fonts::font;
use crate::nav::Route;
use crate::state::AppState;
use crate::table::{LIST_COLUMNS, Table};
use crate::widgets;

/// `.results-section`: the space under each section.
const SECTION_GAP: f32 = 28.0;

#[derive(Default)]
pub struct State {
    /// What the sections were built for.
    key: Option<(u64, AlbumSort, String)>,
    title: String,
    /// Canonical id and label.
    genres: Vec<(String, String)>,
    artists: Vec<ArtistCard>,
    albums: Vec<AlbumCard>,
    songs: Vec<usize>,
}

fn build(state: &mut State, app: &AppState, query: &str) {
    let found = search(&app.catalog, query, app.album_sort);
    state.title = format!("Results for “{query}”");
    state.genres = found
        .genres
        .iter()
        .map(|g| {
            let label = format!("{} · {}", display_genre(&g.id), g.count);
            (g.id.clone(), label)
        })
        .collect();
    state.artists = found.artists.iter().map(|a| ArtistCard::new(a)).collect();
    state.albums = found
        .albums
        .iter()
        .map(|a| AlbumCard::new(a, a.artist.clone()))
        .collect();
    state.songs = found.songs;
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State, query: &str) {
    let built = state.key.as_ref().is_some_and(|(rev, sort, q)| {
        *rev == app.revs.library && *sort == app.album_sort && q == query
    });
    if !built {
        build(state, app, query);
        state.key = Some((app.revs.library, app.album_sort, query.to_string()));
    }
    widgets::page(ui, app, |ui, app| {
        let p = app.theme;
        widgets::view_head(ui, app, &state.title, None, |_, _| {});
        if query.is_empty() {
            widgets::empty_state(ui, &p, "Type to search your library", "");
            return;
        }
        if state.genres.is_empty()
            && state.artists.is_empty()
            && state.albums.is_empty()
            && state.songs.is_empty()
        {
            let message = format!("No results found for “{query}”");
            widgets::empty_state(ui, &p, &message, "");
            return;
        }
        if !state.genres.is_empty() {
            widgets::section_title(ui, &p, "Genres");
            genre_chips(ui, app, &state.genres);
            ui.add_space(SECTION_GAP);
        }
        if !state.artists.is_empty() {
            widgets::section_title(ui, &p, "Artists");
            artist_grid(ui, app, &state.artists);
            ui.add_space(SECTION_GAP);
        }
        if !state.albums.is_empty() {
            widgets::section_title(ui, &p, "Albums");
            album_grid(ui, app, &state.albums, false);
            ui.add_space(SECTION_GAP);
        }
        if !state.songs.is_empty() {
            widgets::section_title(ui, &p, "Songs");
            Table::new(&state.songs, &LIST_COLUMNS).show(ui, app);
            ui.add_space(SECTION_GAP);
        }
    });
}

/// `.genre-chip-row` of `.genre-chip.big`: at most ten, wrapping.
fn genre_chips(ui: &mut Ui, app: &mut AppState, genres: &[(String, String)]) {
    const HEIGHT: f32 = 30.0;
    // 1 px margin above and below each chip, and an 8 px gap between rows.
    const ROW: f32 = HEIGHT + 2.0;
    const ROW_GAP: f32 = 8.0;
    // 4 px margin and the 8 px gap.
    const GAP: f32 = 12.0;
    let p = app.theme;
    let total = ui.available_width();
    let galleys: Vec<_> = genres
        .iter()
        .map(|(_, label)| {
            widgets::elided(
                ui,
                label,
                font(600, 13.5),
                Color32::PLACEHOLDER,
                total - 28.0,
            )
        })
        .collect();
    let mut x = 0.0;
    let mut y = 0.0;
    let places: Vec<_> = galleys
        .iter()
        .map(|galley| {
            let width = galley.size().x + 28.0;
            if x > 0.0 && x + width > total {
                x = 0.0;
                y += ROW + ROW_GAP;
            }
            let at = vec2(x, y + 1.0);
            x += width + GAP;
            (at, width)
        })
        .collect();
    let area = widgets::take(ui, y + ROW);
    for (i, (galley, (at, width))) in galleys.into_iter().zip(places).enumerate() {
        let id = &genres[i].0;
        let rect = Rect::from_min_size(area.min + at, vec2(width, HEIGHT));
        let response = ui
            .interact(rect, ui.scope_id().with(("chip", id)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let (fill, text) = if response.hovered() {
            (p.accent, Color32::BLACK)
        } else {
            (p.row_hover, p.dim)
        };
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(15), fill);
        let at = Align2::CENTER_CENTER
            .anchor_size(pos2(rect.center().x, rect.center().y), galley.size());
        ui.painter().galley(at.min, galley, text);
        if response.clicked() {
            app.navigate(Route::Genre(id.clone()));
        }
    }
}

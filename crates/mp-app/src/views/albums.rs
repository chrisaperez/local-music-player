//! The Albums screen (`renderAlbums`), and the album card grid that the artist
//! page and search use too.

use std::path::PathBuf;

use egui::{Align2, CursorIcon, Sense, Stroke, Ui, pos2, vec2};
use mp_core::grouping::{Album, AlbumSort};

use crate::actions::MenuRequest;
use crate::cards::{self, CARD_GAP, CARD_MIN, Card, CardCover};
use crate::fonts::font;
use crate::nav::Route;
use crate::state::AppState;
use crate::widgets::{self, put};

/// What an album card shows, copied out of the catalog when it changes.
pub struct AlbumCard {
    pub key: String,
    pub title: String,
    pub sub: String,
    pub art: Option<PathBuf>,
    /// Indices into the library, in track order.
    pub tracks: Vec<usize>,
}

impl AlbumCard {
    pub fn new(album: &Album, sub: String) -> Self {
        Self {
            key: album.key.clone(),
            title: album.title.clone(),
            sub,
            art: album.art.clone(),
            tracks: album.tracks.clone(),
        }
    }
}

/// Cards that open their album and play it; `menu` adds the right-click menu.
pub fn album_grid(ui: &mut Ui, app: &mut AppState, albums: &[AlbumCard], menu: bool) {
    cards::grid(
        ui,
        albums.len(),
        CARD_MIN,
        CARD_GAP,
        card_height,
        |ui, i, rect| {
            let album = &albums[i];
            let id = ui.scope_id().with(("album", &album.key));
            let card = Card {
                title: &album.title,
                sub: &album.sub,
                note: &[],
                cover: CardCover::Art(album.art.as_deref()),
                round: false,
                play_button: true,
            };
            let response = cards::card(ui, app, id, rect, &card);
            if response.play {
                app.play_rows(&album.tracks, 0, None);
            }
            if response.clicked {
                app.navigate(Route::Album(album.key.clone()));
            }
            if menu && let Some(at) = response.menu {
                app.menu = Some((at, MenuRequest::Album(album.key.clone())));
            }
        },
    );
}

/// A title and one line.
pub fn card_height(width: f32) -> f32 {
    cards::card_height(width)
}

#[derive(Default)]
pub struct State {
    /// What `cards` was built for.
    key: Option<(u64, AlbumSort)>,
    cards: Vec<AlbumCard>,
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State) {
    let key = (app.revs.library, app.album_sort);
    if state.key != Some(key) {
        state.cards = app
            .catalog
            .albums(app.album_sort)
            .map(|a| {
                let sub = match a.year {
                    Some(year) => format!("{} · {year}", a.artist),
                    None => a.artist.clone(),
                };
                AlbumCard::new(a, sub)
            })
            .collect();
        state.key = Some(key);
    }
    let albums = &state.cards;
    widgets::page(ui, app, |ui, app| {
        let p = app.theme;
        let sub = format!("{} albums", albums.len());
        widgets::view_head(ui, app, "Albums", Some(&sub), sort_select);
        if albums.is_empty() {
            if app.scanning {
                widgets::empty_state(ui, &p, "Scanning your library…", "");
            } else if app.loaded {
                widgets::empty_library(ui, &p);
            }
            return;
        }
        album_grid(ui, app, albums, true);
    });
}

const SORTS: [(AlbumSort, &str); 2] = [
    (AlbumSort::Artist, "Sort by Artist"),
    (AlbumSort::Title, "Sort by Title"),
];

/// `.sort-select`: as wide as its widest option.
fn sort_select(ui: &mut Ui, app: &mut AppState) {
    let p = app.theme;
    let text =
        |ui: &Ui, label: &str| widgets::elided(ui, label, font(400, 14.0), p.text, f32::INFINITY);
    let widest = SORTS
        .iter()
        .map(|(_, label)| text(ui, label).size().x)
        .fold(0.0, f32::max);
    let (rect, response) =
        ui.allocate_exact_size(vec2((widest + 46.0).round(), 35.0), Sense::click());
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    widgets::bordered(
        ui.painter(),
        rect,
        p.corner(6.0),
        p.bg_elev,
        Stroke::new(1.0, p.border),
    );
    let current = SORTS
        .iter()
        .find(|(sort, _)| *sort == app.album_sort)
        .map_or("", |(_, label)| *label);
    let galley = text(ui, current);
    let y = rect.center().y;
    put(
        ui.painter(),
        pos2(rect.left() + 16.0, y),
        Align2::LEFT_CENTER,
        galley,
    );
    let tip = pos2(rect.right() - 9.0, y + 2.0);
    ui.painter().add(egui::Shape::line(
        vec![tip + vec2(-3.5, -3.5), tip, tip + vec2(3.5, -3.5)],
        Stroke::new(1.5, p.text),
    ));
    egui::Popup::menu(&response).width(rect.width()).show(|ui| {
        for (sort, label) in SORTS {
            if ui.selectable_label(app.album_sort == sort, label).clicked() {
                app.album_sort = sort;
            }
        }
    });
}

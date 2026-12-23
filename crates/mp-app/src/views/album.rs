//! The Album screen (`renderAlbumDetail`).

use std::path::PathBuf;

use egui::{Align2, CursorIcon, Rect, Sense, Stroke, Ui, pos2, vec2};

use crate::actions::MenuRequest;
use crate::fonts::font;
use crate::nav::Route;
use crate::state::AppState;
use crate::table::{self, Column, Table};
use crate::widgets::{self, Cover, DetailHead, put};

const COLUMNS: [Column; 4] = [
    Column::Track,
    Column::TitleArt,
    Column::Genre,
    Column::Duration,
];

#[derive(Default)]
pub struct State {
    /// What `album` was built for.
    key: Option<(u64, String)>,
    album: Option<Page>,
}

struct Page {
    title: String,
    artist: String,
    meta: String,
    art: Option<PathBuf>,
    rows: Vec<usize>,
}

fn build(app: &AppState, key: &str) -> Option<Page> {
    let album = app.catalog.album(key)?;
    let total: f64 = album
        .tracks
        .iter()
        .filter_map(|&i| app.library.tracks.get(i))
        .map(|t| f64::from(t.duration))
        .sum();
    let year = album.year.map_or("—".to_string(), |y| y.to_string());
    Some(Page {
        title: album.title.clone(),
        artist: album.artist.clone(),
        meta: format!(
            "{} · {year} · {} songs, {}",
            album.artist,
            album.tracks.len(),
            table::fmt_total(total)
        ),
        art: album.art.clone(),
        rows: album.tracks.clone(),
    })
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State, key: &str) {
    let built = state
        .key
        .as_ref()
        .is_some_and(|(rev, k)| *rev == app.revs.library && k == key);
    if !built {
        state.album = build(app, key);
        state.key = Some((app.revs.library, key.to_string()));
    }
    let Some(album) = &state.album else {
        // The album is gone, as after its files were removed.
        if app.loaded && !app.scanning {
            app.replace_route(Route::Albums);
        }
        return;
    };
    widgets::page(ui, app, |ui, app| {
        let top = ui.cursor().min;
        widgets::detail_header(
            ui,
            app,
            DetailHead {
                kind: "Album",
                title: &album.title,
                description: "",
                meta: &album.meta,
                cover: Cover::Art(album.art.as_deref()),
                round: false,
            },
        );
        let head = Rect::from_min_size(top, vec2(ui.available_width(), 200.0));
        let response = ui.interact(head, ui.scope_id().with("album-head"), Sense::click());
        if response.secondary_clicked()
            && let Some(at) = response.interact_pointer_pos()
        {
            app.menu = Some((at, MenuRequest::Album(key.to_string())));
        }
        artist_link(ui, app, head, &album.artist);

        widgets::detail_actions(ui, app, |ui, app| {
            let p = app.theme;
            if widgets::play_big(ui, &p).clicked() {
                app.play_rows(&album.rows, 0, None);
            }
            if widgets::button(ui, &p, "Add to queue", false).clicked() {
                app.add_to_queue(app.catalog.ids(&album.rows));
                app.toast(format!("{} added to queue", album.rows.len()));
            }
            let add = widgets::button(ui, &p, "Add to playlist…", false);
            if add.clicked() {
                let at = add.interact_pointer_pos().unwrap_or(add.rect.center());
                let ids = app.catalog.ids(&album.rows);
                let header = "Add to playlist".to_string();
                app.menu = Some((at, MenuRequest::AddToPlaylist { ids, header }));
            }
        });
        Table::new(&album.rows, &COLUMNS).show(ui, app);
    });
}

/// The artist's name at the start of the meta line is a link. The header has
/// already drawn it, so only the hovered state is painted here.
fn artist_link(ui: &mut Ui, app: &mut AppState, head: Rect, artist: &str) {
    let p = app.theme;
    let x = head.left() + 224.0;
    let galley = widgets::elided(ui, artist, font(400, 13.5), p.text, head.right() - x);
    let rect = Align2::LEFT_BOTTOM.anchor_size(pos2(x, head.bottom()), galley.size());
    let response = ui
        .interact(rect, ui.scope_id().with("album-artist"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if response.hovered() {
        let rect = put(ui.painter(), rect.left_top(), Align2::LEFT_TOP, galley);
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 2.0,
            Stroke::new(1.0, p.text),
        );
    }
    if response.clicked() {
        app.navigate(Route::Artist(artist.to_string()));
    }
}

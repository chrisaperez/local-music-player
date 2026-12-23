//! The virtualised song table (`trackTable`): only the rows in sight are laid
//! out, the header sticks to the top of the page.

use std::sync::Arc;

use egui::{
    Align2, Color32, CursorIcon, DragAndDrop, Id, LayerId, Order, Rect, Sense, Stroke, Ui, Vec2,
    pos2, vec2,
};
use mp_core::grouping::SongSortKey;
use mp_core::metadata::display_genre;
use mp_core::{Library, Track};

use crate::actions::MenuRequest;
use crate::art::ArtSize;
use crate::fonts::font;
use crate::icons::{self, Icon};
use crate::nav::Route;
use crate::state::AppState;
use crate::theme::Palette;
use crate::widgets::{self, put};

pub const ROW_H: f32 = 53.0;
const HEAD_H: f32 = 36.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    /// Position in the list.
    Index,
    /// The tag's track number, or the position.
    Track,
    /// Cover, title and artist.
    TitleArt,
    Title,
    Artist,
    Album,
    Genre,
    Year,
    Fav,
    Duration,
}

impl Column {
    fn width(self) -> Option<f32> {
        match self {
            Self::Index | Self::Track => Some(54.0),
            Self::Genre => Some(160.0),
            Self::Year => Some(66.0),
            Self::Fav => Some(34.0),
            Self::Duration => Some(72.0),
            _ => None,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Index | Self::Track => "#",
            Self::TitleArt | Self::Title => "Title",
            Self::Artist => "Artist",
            Self::Album => "Album",
            Self::Genre => "Genre",
            Self::Year => "Year",
            Self::Fav | Self::Duration => "",
        }
    }

    fn sort_key(self) -> Option<SongSortKey> {
        Some(match self {
            Self::TitleArt | Self::Title => SongSortKey::Title,
            Self::Artist => SongSortKey::Artist,
            Self::Album => SongSortKey::Album,
            Self::Genre => SongSortKey::Genre,
            Self::Year => SongSortKey::Year,
            Self::Duration => SongSortKey::Duration,
            _ => return None,
        })
    }
}

/// The columns of the Songs screen.
pub const SONG_COLUMNS: [Column; 6] = [
    Column::Index,
    Column::TitleArt,
    Column::Album,
    Column::Genre,
    Column::Year,
    Column::Duration,
];

/// The columns of playlists, Favorites and the smart lists.
pub const LIST_COLUMNS: [Column; 4] = [
    Column::Index,
    Column::TitleArt,
    Column::Album,
    Column::Duration,
];

pub struct Table<'a> {
    rows: &'a [usize],
    columns: &'a [Column],
    sortable: bool,
    playlist: Option<&'a str>,
    reorder: bool,
}

#[derive(Default)]
pub struct TableResponse {
    /// A row was dragged from the first position to the second.
    pub reorder: Option<(usize, usize)>,
}

#[derive(Clone, Copy)]
struct RowDrag {
    table: Id,
    from: usize,
    /// Where in the row it was picked up.
    grab: Vec2,
}

impl<'a> Table<'a> {
    /// `rows` are indices into `app.library.tracks`. A heart column is added
    /// before the duration.
    pub fn new(rows: &'a [usize], columns: &'a [Column]) -> Self {
        Self {
            rows,
            columns,
            sortable: false,
            playlist: None,
            reorder: false,
        }
    }

    /// Clicking a header sorts `app.song_sort`, which the caller applies.
    pub fn sortable(mut self) -> Self {
        self.sortable = true;
        self
    }

    /// Rows belong to this playlist: playing marks it, the menu can remove.
    pub fn playlist(mut self, id: &'a str) -> Self {
        self.playlist = Some(id);
        self
    }

    pub fn reorderable(mut self) -> Self {
        self.reorder = true;
        self
    }

    pub fn show(self, ui: &mut Ui, app: &mut AppState) -> TableResponse {
        let p = app.theme;
        let library = app.library.clone();
        let mut columns = self.columns.to_vec();
        if !columns.contains(&Column::Fav) {
            let at = columns
                .iter()
                .position(|c| *c == Column::Duration)
                .unwrap_or(columns.len());
            columns.insert(at, Column::Fav);
        }
        let table_id = ui.scope_id().with("table");
        let height = HEAD_H + self.rows.len() as f32 * ROW_H;
        let area = widgets::take(ui, height);
        let cells = layout(&columns, area);
        let body_top = area.top() + HEAD_H;
        let clip = ui.clip_rect();
        let mut out = TableResponse::default();

        // Rows go under the sticky header.
        let head_top = area.top().max(clip.top());
        let mut body_clip = clip;
        body_clip.min.y = clip.min.y.max(head_top + HEAD_H);
        let mut body = ui.new_child(egui::UiBuilder::new().max_rect(area));
        body.set_clip_rect(body_clip);
        for i in widgets::visible_rows(body_clip, body_top, ROW_H, self.rows.len()) {
            let rect = Rect::from_min_size(
                pos2(area.left(), body_top + i as f32 * ROW_H),
                vec2(area.width(), ROW_H),
            );
            self.row(
                &mut body, app, &library, &p, &cells, rect, i, table_id, &mut out,
            );
        }
        self.ghost(ui, app, &library, &p, &cells, area.width(), table_id);

        // The header.
        let head = Rect::from_min_size(pos2(area.left(), head_top), vec2(area.width(), HEAD_H));
        if head.intersects(clip) {
            let window = ui.ctx().content_rect();
            p.fill_bg(ui.painter(), head, window);
            ui.painter().hline(
                head.x_range(),
                head.bottom() - 0.5,
                Stroke::new(1.0, p.border),
            );
            for (column, cell) in &cells {
                header_cell(ui, app, &p, *column, *cell, head, self.sortable, table_id);
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn row(
        &self,
        ui: &mut Ui,
        app: &mut AppState,
        library: &Arc<Library>,
        p: &Palette,
        cells: &[(Column, Rect)],
        rect: Rect,
        i: usize,
        table_id: Id,
        out: &mut TableResponse,
    ) {
        let Some(track) = library.tracks.get(self.rows[i]) else {
            return;
        };
        app.rows_drawn = true;
        let id = table_id.with(("row", i));
        let response = ui.interact(rect, id, Sense::click_and_drag());
        let hovered = ui.rect_contains_pointer(rect);
        if hovered {
            ui.painter().rect_filled(rect, 0.0, p.row_hover);
        }
        let playing = app.snap.current.as_deref() == Some(track.id.as_str());
        let y = rect.center().y;
        let mut play = response.double_clicked();

        for &(column, cell) in cells {
            let cell = Rect::from_x_y_ranges(cell.x_range(), rect.y_range());
            let left = cell.left() + 12.0;
            let width = cell.width() - 24.0;
            let id = id.with(column as u8);
            match column {
                Column::Index | Column::Track => {
                    let right = cell.right() - 14.0;
                    let color = if playing { p.accent } else { p.faint };
                    if hovered {
                        let icon = Rect::from_center_size(pos2(right - 6.5, y), Vec2::splat(13.0));
                        let hit = ui
                            .interact(icon.expand(5.0), id, Sense::click())
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_text("Play");
                        icons::paint(ui.painter(), Icon::Play, icon, p.text);
                        play |= hit.clicked();
                    } else {
                        let n = match column {
                            Column::Track => track.track.map_or(i + 1, |n| n as usize),
                            _ => i + 1,
                        };
                        let text = widgets::elided(
                            ui,
                            &n.to_string(),
                            font(400, 13.5),
                            color,
                            f32::INFINITY,
                        );
                        put(ui.painter(), pos2(right, y), Align2::RIGHT_CENTER, text);
                    }
                }
                Column::TitleArt => title_art(ui, app, p, id, cell, track, playing),
                Column::Title => {
                    let color = if playing { p.accent } else { p.text };
                    let text = widgets::elided(ui, &track.title, font(500, 13.5), color, width);
                    put(ui.painter(), pos2(left, y), Align2::LEFT_CENTER, text);
                }
                Column::Artist => {
                    let link = widgets::link(
                        ui,
                        p,
                        id,
                        pos2(left, y),
                        &track.artist,
                        font(400, 13.5),
                        p.dim,
                        width,
                    );
                    if link.clicked() {
                        app.goto_artist(&track.id);
                    }
                }
                Column::Album => {
                    let link = widgets::link(
                        ui,
                        p,
                        id,
                        pos2(left, y),
                        &track.album,
                        font(400, 13.5),
                        p.dim,
                        width,
                    );
                    if link.clicked() {
                        app.goto_album(&track.id);
                    }
                }
                Column::Genre => genres(ui, app, p, id, cell, track),
                Column::Year => {
                    if let Some(year) = track.year.filter(|y| *y != 0) {
                        let text = widgets::elided(
                            ui,
                            &year.to_string(),
                            font(400, 13.5),
                            p.dim,
                            f32::INFINITY,
                        );
                        put(ui.painter(), pos2(left, y), Align2::LEFT_CENTER, text);
                    }
                }
                Column::Fav => {
                    let center = pos2(cell.left() + 12.0 + 11.0, y);
                    let at = Rect::from_center_size(center, Vec2::splat(15.0));
                    let on = app.is_favorite(&track.id);
                    if widgets::heart(ui, p, at, id, on, hovered).clicked() {
                        app.toggle_favorite(&track.id);
                    }
                }
                Column::Duration => {
                    let text = widgets::elided(
                        ui,
                        &fmt_time(f64::from(track.duration)),
                        font(400, 13.5),
                        p.dim,
                        f32::INFINITY,
                    );
                    put(
                        ui.painter(),
                        pos2(cell.right() - 14.0, y),
                        Align2::RIGHT_CENTER,
                        text,
                    );
                }
            }
        }

        if play {
            app.play_rows(self.rows, i, self.playlist);
        }
        if response.secondary_clicked()
            && let Some(at) = response.interact_pointer_pos()
        {
            app.menu = Some((
                at,
                MenuRequest::Track {
                    id: track.id.clone(),
                    playlist: self.playlist.map(|p| (p.to_string(), i)),
                    queue_index: None,
                },
            ));
        }
        // Every song row can be dragged; only some tables take the drop.
        if response.drag_started() {
            let origin = ui.input(|input| input.pointer.press_origin());
            DragAndDrop::set_payload(
                ui.ctx(),
                RowDrag {
                    table: table_id,
                    from: i,
                    grab: origin.map_or(Vec2::ZERO, |at| at - rect.min),
                },
            );
        }
        if self.reorder {
            let drag = DragAndDrop::payload::<RowDrag>(ui.ctx()).filter(|d| d.table == table_id);
            if let Some(drag) = drag
                && hovered
            {
                ui.painter()
                    .hline(rect.x_range(), rect.top() + 1.0, Stroke::new(2.0, p.accent));
                if ui.input(|input| input.pointer.any_released()) {
                    out.reorder = (drag.from != i).then_some((drag.from, i));
                }
            }
        }
    }

    /// The translucent copy of the dragged row under the pointer, the old
    /// app's drag image. Above the dimming of `dnd.rs`.
    #[allow(clippy::too_many_arguments)]
    fn ghost(
        &self,
        ui: &mut Ui,
        app: &mut AppState,
        library: &Arc<Library>,
        p: &Palette,
        cells: &[(Column, Rect)],
        width: f32,
        table_id: Id,
    ) {
        let Some(drag) = DragAndDrop::payload::<RowDrag>(ui.ctx()) else {
            return;
        };
        if drag.table != table_id || drag.from >= self.rows.len() {
            return;
        }
        let (Some(pointer), Some((_, first))) = (ui.ctx().pointer_latest_pos(), cells.first())
        else {
            return;
        };
        let rect = Rect::from_min_size(pointer - drag.grab, vec2(width, ROW_H));
        // The columns, moved with the row.
        let shift = rect.left() - first.left();
        let cells: Vec<(Column, Rect)> = cells
            .iter()
            .map(|&(column, cell)| (column, cell.translate(vec2(shift, 0.0))))
            .collect();
        let layer = LayerId::new(Order::Tooltip, table_id.with("ghost"));
        let mut ghost = ui.new_child(egui::UiBuilder::new().layer_id(layer).max_rect(rect));
        ghost.set_clip_rect(rect);
        ghost.multiply_opacity(0.7);
        ghost.painter().rect_filled(rect, 0.0, p.bg_elev);
        self.row(
            &mut ghost,
            app,
            library,
            p,
            &cells,
            rect,
            drag.from,
            table_id.with("ghost"),
            &mut TableResponse::default(),
        );
    }
}

/// `table-layout: fixed`: set widths are kept, the rest share what is left.
fn layout(columns: &[Column], area: Rect) -> Vec<(Column, Rect)> {
    let fixed: f32 = columns.iter().filter_map(|c| c.width()).sum();
    let flexible = columns.iter().filter(|c| c.width().is_none()).count();
    let share = ((area.width() - fixed) / flexible.max(1) as f32).max(40.0);
    let mut x = area.left();
    columns
        .iter()
        .map(|&column| {
            let width = column.width().unwrap_or(share);
            let cell = Rect::from_min_size(pos2(x, area.top()), vec2(width, area.height()));
            x += width;
            (column, cell)
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn header_cell(
    ui: &mut Ui,
    app: &mut AppState,
    p: &Palette,
    column: Column,
    cell: Rect,
    head: Rect,
    sortable: bool,
    table_id: Id,
) {
    let cell = Rect::from_x_y_ranges(cell.x_range(), head.y_range());
    let y = head.top() + 19.0;
    let key = column.sort_key().filter(|_| sortable);
    let mut color = p.faint;
    if let Some(key) = key {
        let response = ui
            .interact(cell, table_id.with(("head", column as u8)), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        if response.hovered() {
            color = p.dim;
        }
        if response.clicked() {
            app.sort_songs(key);
        }
    }
    let active = key.is_some_and(|k| app.song_sort.key == k);
    let arrow = if app.song_sort.descending {
        Icon::ChevronDown
    } else {
        Icon::Play
    };
    let arrow_at = |x: f32, painter: &egui::Painter, color: Color32| {
        if !active {
            return;
        }
        let tri = if arrow == Icon::Play {
            [vec2(0.0, 4.0), vec2(8.0, 4.0), vec2(4.0, -3.0)]
        } else {
            [vec2(0.0, -3.0), vec2(8.0, -3.0), vec2(4.0, 4.0)]
        };
        let points = tri.iter().map(|v| pos2(x, y) + *v).collect();
        painter.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
    };
    if column == Column::Duration {
        let right = cell.right() - 14.0 - if active { 12.0 } else { 0.0 };
        let icon = Rect::from_center_size(pos2(right - 5.0, y), Vec2::splat(11.0));
        icons::paint(ui.painter(), Icon::Clock, icon, color);
        arrow_at(right + 4.0, ui.painter(), color);
        return;
    }
    let label = column.label().to_uppercase();
    if label.is_empty() {
        return;
    }
    let galley = widgets::spaced(ui, &label, font(600, 11.5), color, 0.5);
    let end = if matches!(column, Column::Index | Column::Track) {
        put(
            ui.painter(),
            pos2(cell.right() - 14.0, y),
            Align2::RIGHT_CENTER,
            galley,
        )
        .right()
    } else {
        put(
            ui.painter(),
            pos2(cell.left() + 12.0, y),
            Align2::LEFT_CENTER,
            galley,
        )
        .right()
    };
    arrow_at(end + 5.0, ui.painter(), color);
}

fn title_art(
    ui: &mut Ui,
    app: &mut AppState,
    p: &Palette,
    id: Id,
    cell: Rect,
    track: &Track,
    playing: bool,
) {
    let y = cell.center().y;
    let cover = Rect::from_min_size(pos2(cell.left() + 12.0, y - 19.0), Vec2::splat(38.0));
    widgets::art(
        ui.painter(),
        app,
        cover,
        track.art_path.as_deref(),
        ArtSize::Row,
        p.corner(4.0),
    );
    let x = cover.right() + 11.0;
    let width = cell.right() - 12.0 - x;
    let color = if playing { p.accent } else { p.text };
    let title = widgets::elided(ui, &track.title, font(500, 13.5), color, width);
    put(ui.painter(), pos2(x, y - 8.0), Align2::LEFT_CENTER, title);
    let link = widgets::link(
        ui,
        p,
        id,
        pos2(x, y + 8.5),
        &track.artist,
        font(500, 12.0),
        p.faint,
        width,
    );
    if link.clicked() {
        app.goto_artist(&track.id);
    }
}

/// Chips that do not fit whole become an ellipsis, as `text-overflow` does.
fn genres(ui: &mut Ui, app: &mut AppState, p: &Palette, id: Id, cell: Rect, track: &Track) {
    let y = cell.center().y;
    let end = cell.right() - 12.0;
    let mut x = cell.left() + 12.0;
    for (n, genre) in track.genres.iter().enumerate() {
        let label = display_genre(genre);
        let galley = widgets::elided(ui, &label, font(400, 12.0), p.dim, f32::INFINITY);
        if x + galley.size().x + 18.0 > end && n > 0 {
            let dots = widgets::elided(ui, "…", font(400, 13.5), p.dim, f32::INFINITY);
            put(ui.painter(), pos2(x, y), Align2::LEFT_CENTER, dots);
            break;
        }
        let mut clipped = ui.new_child(egui::UiBuilder::new().max_rect(cell));
        clipped.set_clip_rect(
            ui.clip_rect()
                .intersect(Rect::from_x_y_ranges(cell.left()..=end, cell.y_range())),
        );
        let (response, width) = widgets::chip(&clipped, p, id.with(n), pos2(x, y), &label);
        if response.clicked() {
            app.navigate(Route::Genre(genre.clone()));
        }
        x += width + 4.0;
        if x >= end {
            break;
        }
    }
}

/// `fmtTime`.
pub fn fmt_time(seconds: f64) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return "0:00".to_string();
    }
    let s = seconds.floor() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// `fmtTotal`.
pub fn fmt_total(seconds: f64) -> String {
    let s = seconds.max(0.0).floor() as u64;
    let (h, m) = (s / 3600, (s % 3600) / 60);
    if h > 0 {
        format!("{h} hr {m} min")
    } else {
        format!("{m} min")
    }
}

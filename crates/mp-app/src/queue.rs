//! The queue panel and dragging between its sections.

use std::hash::{DefaultHasher, Hash, Hasher};

use egui::{
    Align2, Color32, CornerRadius, CursorIcon, Id, Rect, Sense, Stroke, Ui, UiBuilder, Vec2, pos2,
    vec2,
};
use mp_core::{Slot, TrackId};

use crate::actions::MenuRequest;
use crate::art::ArtSize;
use crate::fonts::font;
use crate::state::AppState;
use crate::widgets::{self, put};

/// "Queue" and the autoplay switch, above the scrolling list.
const HEAD_H: f32 = 88.0;
const TITLE_H: f32 = 37.0;
pub(crate) const ROW_H: f32 = 54.0;
/// `.q-row-placeholder`: the row's height and 4 px margins.
const GAP_H: f32 = ROW_H + 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Now,
    User,
    UpNext,
    Auto,
}

/// One thing in the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Entry {
    Title(Section),
    Current,
    Row(Slot),
}

impl Entry {
    fn height(self) -> f32 {
        match self {
            Self::Title(_) => TITLE_H,
            _ => ROW_H,
        }
    }

    /// A dragged row may be put in front of this.
    fn accepts_before(self) -> bool {
        match self {
            Self::Title(s) => s != Section::Auto,
            Self::Row(Slot::User(_) | Slot::UpNext(_)) => true,
            _ => false,
        }
    }
}

/// Makes a section's `i`-th position.
type SlotAt = fn(usize) -> Slot;

/// The list: each section that has something, under its title.
pub fn entries(current: bool, user: usize, up_next: usize, auto: usize) -> Vec<Entry> {
    let mut list = Vec::with_capacity(user + up_next + auto + 5);
    if current {
        list.extend([Entry::Title(Section::Now), Entry::Current]);
    }
    let sections: [(Section, usize, SlotAt); 3] = [
        (Section::User, user, Slot::User),
        (Section::UpNext, up_next, Slot::UpNext),
        (Section::Auto, auto, Slot::Auto),
    ];
    for (section, count, slot) in sections {
        if count > 0 {
            list.push(Entry::Title(section));
            list.extend((0..count).map(|i| Entry::Row(slot(i))));
        }
    }
    list
}

/// Where the gap goes while dragging. `list` is without the dragged row, `gap`
/// is the gap's present position in it, and `center` is the middle of the
/// dragged row measured from the top of the list.
pub fn drop_gap(list: &[Entry], gap: usize, center: f32) -> usize {
    let mut top = 0.0;
    for (i, entry) in list.iter().enumerate() {
        if i == gap {
            top += GAP_H;
        }
        if entry.accepts_before() && center < top + entry.height() / 2.0 {
            return i;
        }
        top += entry.height();
    }
    // Never inside the autoplay projection at the bottom.
    list.iter()
        .position(|e| *e == Entry::Title(Section::Auto))
        .unwrap_or(list.len())
}

/// The position the gap stands for: the section of the last title above it,
/// and the number of that section's rows above it.
pub fn drop_slot(list: &[Entry], gap: usize) -> Slot {
    let mut in_up_next = false;
    let (mut user, mut up_next) = (0, 0);
    for entry in &list[..gap.min(list.len())] {
        match entry {
            Entry::Title(Section::User) => in_up_next = false,
            Entry::Title(Section::UpNext) => in_up_next = true,
            Entry::Title(Section::Auto) => break,
            Entry::Row(Slot::User(_) | Slot::UpNext(_)) => {
                if in_up_next {
                    up_next += 1;
                } else {
                    user += 1;
                }
            }
            _ => {}
        }
    }
    if in_up_next {
        Slot::UpNext(up_next)
    } else {
        Slot::User(user)
    }
}

struct Drag {
    from: Slot,
    id: TrackId,
    /// From the pointer to the row's top.
    grab: f32,
    /// Position of the gap in the list without the dragged row.
    gap: usize,
}

#[derive(Default)]
pub struct State {
    drag: Option<Drag>,
    /// The scrolled list, as last drawn.
    pub(crate) list: Option<Rect>,
    /// What the list last showed, to start again at the top when it changes.
    shown: Option<u64>,
}

fn id_at(app: &AppState, slot: Slot) -> Option<&TrackId> {
    match slot {
        Slot::User(i) => app.snap.user_queue.get(i),
        Slot::UpNext(i) => app.up_next().get(i),
        Slot::Auto(i) => app.snap.auto_next.get(i),
    }
}

impl State {
    /// The panel is out of sight: it opens at the top again.
    pub(crate) fn closed(&mut self) {
        self.shown = None;
    }
}

/// A fingerprint of everything the list shows.
fn fingerprint(app: &AppState) -> u64 {
    let mut hasher = DefaultHasher::new();
    app.snap.current.hash(&mut hasher);
    app.snap.user_queue.hash(&mut hasher);
    app.up_next().hash(&mut hasher);
    app.snap.auto_next.hash(&mut hasher);
    hasher.finish()
}

/// `rect` is the whole panel (348 px, under the title bar, above the player);
/// its background is already painted. Shown while `app.queue_open`.
pub fn show(ui: &mut Ui, app: &mut AppState, state: &mut State, rect: Rect) {
    header(ui, app, rect);

    let body = Rect::from_min_max(
        pos2(rect.left() + 1.0, rect.top() + HEAD_H),
        rect.right_bottom(),
    );
    let mut list = entries(
        app.current().is_some(),
        app.snap.user_queue.len(),
        app.up_next().len(),
        app.snap.auto_next.len(),
    );
    if list.is_empty() {
        state.drag = None;
        empty(ui, app, body);
        return;
    }
    // A queue that changed under the pointer ends the drag.
    if state
        .drag
        .as_ref()
        .is_some_and(|d| id_at(app, d.from) != Some(&d.id))
    {
        state.drag = None;
    }
    let dragged = state.drag.as_ref().map(|d| d.from);
    if let Some(from) = dragged {
        list.retain(|e| *e != Entry::Row(from));
    }

    let mut child = ui.new_child(UiBuilder::new().max_rect(body).id_salt("queue-body"));
    child.set_clip_rect(body.intersect(ui.clip_rect()));
    let now = Some(fingerprint(app));
    let changed = std::mem::replace(&mut state.shown, now) != now;
    let mut scroll = egui::ScrollArea::vertical();
    // `renderQueue` rebuilt the list, which put it back at the top.
    if changed {
        scroll = scroll.vertical_scroll_offset(0.0);
    }
    scroll
        .id_salt("queue-scroll")
        .auto_shrink(false)
        .scroll_source(egui::scroll_area::ScrollSource {
            drag: egui::scroll_area::DragScroll::Never,
            ..Default::default()
        })
        .show(&mut child, |ui| {
            let height: f32 = list.iter().map(|e| e.height()).sum::<f32>()
                + if dragged.is_some() { GAP_H } else { 0.0 }
                + 16.0;
            let area = widgets::take(ui, height);
            state.list = Some(area);
            rows(ui, app, state, &list, area);
        });

    if state.drag.is_some() {
        dragging(ui, app, state, &list);
    }
}

fn header(ui: &mut Ui, app: &mut AppState, rect: Rect) {
    let p = app.theme;
    let left = rect.left() + 19.0;
    let right = rect.right() - 18.0;
    let title = widgets::elided(ui, "Queue", font(800, 17.0), p.text, rect.width());
    put(
        ui.painter(),
        pos2(left, rect.top() + 29.0),
        Align2::LEFT_CENTER,
        title,
    );

    let clear = widgets::elided(ui, "Clear", font(600, 12.5), p.dim, f32::INFINITY);
    let at = Align2::RIGHT_CENTER.anchor_size(pos2(right, rect.top() + 29.0), clear.size());
    let response = ui
        .interact(at.expand(4.0), Id::unique("queue-clear"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if response.hovered() {
        let clear = widgets::elided(ui, "Clear", font(600, 12.5), p.text, f32::INFINITY);
        ui.painter().galley(at.min, clear, p.text);
        ui.painter()
            .hline(at.x_range(), at.bottom() - 1.5, Stroke::new(1.0, p.text));
    } else {
        ui.painter().galley(at.min, clear, p.dim);
    }
    if response.clicked() {
        app.clear_queue();
    }

    let y = rect.top() + 65.0;
    let text = widgets::elided(
        ui,
        "Autoplay similar when queue ends",
        font(400, 12.5),
        p.dim,
        rect.width() - 90.0,
    );
    put(ui.painter(), pos2(left, y), Align2::LEFT_CENTER, text);
    let switch = Rect::from_min_size(pos2(right - 38.0, y - 11.0), vec2(38.0, 22.0));
    let on = app.snap.autoplay;
    if widgets::toggle(ui, &p, switch, Id::unique("queue-autoplay"), on)
        .on_hover_text("Autoplay")
        .clicked()
    {
        app.set_autoplay(!on);
    }
}

fn empty(ui: &mut Ui, app: &AppState, body: Rect) {
    let p = app.theme;
    let title = widgets::elided(ui, "Queue is empty", font(700, 17.0), p.text, body.width());
    put(
        ui.painter(),
        pos2(body.center().x, body.top() + 51.0),
        Align2::CENTER_CENTER,
        title,
    );
    let mut job = egui::text::LayoutJob::simple(
        "Play something, or add songs with “Add to queue”.".to_string(),
        font(400, 14.0),
        p.dim,
        body.width() - 40.0,
    );
    job.halign = egui::Align::Center;
    let text = ui.painter().layout_job(job);
    ui.painter()
        .galley(pos2(body.center().x, body.top() + 70.0), text, p.dim);
}

/// Paints the entries in sight and takes their clicks.
fn rows(ui: &mut Ui, app: &mut AppState, state: &mut State, list: &[Entry], area: Rect) {
    let p = app.theme;
    let clip = ui.clip_rect();
    let gap = state.drag.as_ref().map(|d| d.gap);
    let mut y = area.top();
    let x = area.left() + 9.0..=area.right() - 10.0;
    for (i, &entry) in list
        .iter()
        .chain(std::iter::once(&Entry::Current))
        .enumerate()
    {
        if gap == Some(i) {
            // The dashed-out place the row would go to.
            ui.painter().rect_filled(
                Rect::from_x_y_ranges(x.clone(), y + 4.0..=y + 6.0),
                0.0,
                p.accent,
            );
            y += GAP_H;
        }
        // The extra item only lets the gap sit at the very end.
        if i == list.len() || y > clip.bottom() {
            break;
        }
        let rect = Rect::from_x_y_ranges(x.clone(), y..=y + entry.height());
        y += entry.height();
        if rect.bottom() < clip.top() {
            continue;
        }
        match entry {
            Entry::Title(section) => title(ui, app, rect, section),
            Entry::Current => {
                if let Some(id) = app.snap.current.clone() {
                    row(ui, app, state, rect, None, &id);
                }
            }
            Entry::Row(slot) => {
                if let Some(id) = id_at(app, slot).cloned() {
                    row(ui, app, state, rect, Some(slot), &id);
                }
            }
        }
    }
}

fn title(ui: &Ui, app: &AppState, rect: Rect, section: Section) {
    let p = app.theme;
    let text = match section {
        Section::Now => "NOW PLAYING",
        Section::User => "NEXT IN QUEUE",
        Section::UpNext => "NEXT UP",
        Section::Auto => "AUTOPLAY",
    };
    let at = pos2(rect.left() + 8.0, rect.top() + 21.5);
    let galley = widgets::spaced(ui, text, font(700, 11.5), p.faint, 0.5);
    let drawn = put(ui.painter(), at, Align2::LEFT_CENTER, galley);
    if section == Section::Auto {
        let hint = widgets::elided(
            ui,
            " · picked for you",
            font(500, 11.5),
            p.faint,
            rect.right() - drawn.right(),
        );
        put(
            ui.painter(),
            pos2(drawn.right(), at.y),
            Align2::LEFT_CENTER,
            hint,
        );
    }
}

/// `.q-row`. `slot` is `None` for the song now playing.
fn row(
    ui: &mut Ui,
    app: &mut AppState,
    state: &mut State,
    rect: Rect,
    slot: Option<Slot>,
    id: &str,
) {
    let p = app.theme;
    let library = app.library.clone();
    let Some(track) = library.get(id) else { return };
    let widget = Id::unique(("queue-row", slot.map(slot_key)));
    let draggable = matches!(slot, Some(Slot::User(_) | Slot::UpNext(_)));
    let sense = if draggable {
        Sense::click_and_drag()
    } else {
        Sense::click()
    };
    let response = ui.interact(rect, widget, sense);
    let response = if slot.is_some() {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    };
    let hovered = state.drag.is_none() && ui.rect_contains_pointer(rect);
    if slot.is_none() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(7), p.row_active);
    } else if hovered {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(7), p.row_hover);
    }
    let auto = matches!(slot, Some(Slot::Auto(_)));
    let removable = matches!(slot, Some(Slot::User(_)));
    let opacity = if auto && !hovered { 0.78 } else { 1.0 };
    paint_row(ui, app, rect, id, slot.is_none(), removable, opacity);

    let mut removed = false;
    if let Some(Slot::User(i)) = slot {
        let center = pos2(rect.right() - 21.0, rect.center().y);
        let hit = Rect::from_center_size(center, Vec2::splat(24.0));
        let button = ui
            .interact(hit, widget.with("remove"), Sense::click())
            .on_hover_text("Remove from queue");
        if hovered {
            let color = if button.hovered() { p.text } else { p.dim };
            let x = widgets::elided(ui, "✕", font(400, 16.0), color, f32::INFINITY);
            put(ui.painter(), center, Align2::CENTER_CENTER, x);
        }
        if button.clicked() {
            removed = true;
            app.remove_from_queue(i);
        }
    }
    if response.clicked()
        && !removed
        && let Some(slot) = slot
    {
        app.jump_to(slot);
    }
    if response.secondary_clicked()
        && let Some(at) = response.interact_pointer_pos()
    {
        app.menu = Some((
            at,
            MenuRequest::Track {
                id: track.id.clone(),
                playlist: None,
                queue_index: match slot {
                    Some(Slot::User(i)) => Some(i),
                    _ => None,
                },
            },
        ));
    }
    if response.drag_started_by(egui::PointerButton::Primary)
        && let Some(from) = slot
        && let Some(press) = ui.input(|i| i.pointer.press_origin())
    {
        // Its own position in the list without it is where it already is.
        let gap = entries(
            app.current().is_some(),
            app.snap.user_queue.len(),
            app.up_next().len(),
            app.snap.auto_next.len(),
        )
        .iter()
        .position(|e| *e == Entry::Row(from))
        .unwrap_or(0);
        state.drag = Some(Drag {
            from,
            id: track.id.clone(),
            grab: rect.top() - press.y,
            gap,
        });
        ui.ctx().request_repaint();
    }
}

fn slot_key(slot: Slot) -> (u8, usize) {
    match slot {
        Slot::User(i) => (0, i),
        Slot::UpNext(i) => (1, i),
        Slot::Auto(i) => (2, i),
    }
}

/// Cover, title and artist.
fn paint_row(
    ui: &Ui,
    app: &mut AppState,
    rect: Rect,
    id: &str,
    current: bool,
    removable: bool,
    opacity: f32,
) {
    let p = app.theme;
    let library = app.library.clone();
    let Some(track) = library.get(id) else { return };
    let mut painter = ui.painter().clone();
    painter.multiply_opacity(opacity);
    let cover = Rect::from_min_size(pos2(rect.left() + 8.0, rect.top() + 7.0), Vec2::splat(40.0));
    widgets::art(
        &painter,
        app,
        cover,
        track.art_path.as_deref(),
        ArtSize::Row,
        p.corner(5.0),
    );
    let x = cover.right() + 11.0;
    let width = rect.right() - 8.0 - x - if removable { 37.0 } else { 0.0 };
    let color = if current { p.accent } else { p.text };
    for (text, size, color, y) in [
        (&track.title, 13.5, color, 19.0),
        (&track.artist, 12.0, p.faint, 36.0),
    ] {
        let galley = widgets::elided(ui, text, font(400, size), color, width);
        put(
            &painter,
            pos2(x, rect.top() + y),
            Align2::LEFT_CENTER,
            galley,
        );
    }
}

/// Moves the gap with the pointer, draws the lifted row, and drops it.
fn dragging(ui: &mut Ui, app: &mut AppState, state: &mut State, list: &[Entry]) {
    let Some(area) = state.list else { return };
    let Some(drag) = &mut state.drag else { return };
    let (pointer, down) = ui.input(|i| (i.pointer.latest_pos(), i.pointer.primary_down()));
    let Some(pointer) = pointer else {
        state.drag = None;
        return;
    };
    let row_top = pointer.y + drag.grab;
    let gap = drop_gap(list, drag.gap, row_top + ROW_H / 2.0 - area.top());
    if gap != drag.gap {
        drag.gap = gap;
        ui.ctx().request_repaint();
    }
    if !down {
        let (from, to) = (drag.from, drop_slot(list, gap));
        state.drag = None;
        if from != to {
            app.move_queue(from, to);
        }
        ui.ctx().request_repaint();
        return;
    }
    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    // The row keeps its column and follows the pointer up and down.
    let rect = Rect::from_min_size(
        pos2(area.left() + 9.0, row_top),
        vec2(area.width() - 19.0, ROW_H),
    );
    let shadow = egui::epaint::Shadow {
        offset: [0, 4],
        blur: 12,
        spread: 0,
        color: Color32::from_black_alpha(77),
    };
    // Outside the row only, as `box-shadow` falls: the row itself is clear.
    let around = rect.expand(20.0);
    for side in [
        Rect::from_min_max(around.min, pos2(around.right(), rect.top())),
        Rect::from_min_max(pos2(around.left(), rect.bottom()), around.max),
        Rect::from_min_max(pos2(around.left(), rect.top()), rect.left_bottom()),
        Rect::from_min_max(rect.right_top(), pos2(around.right(), rect.bottom())),
    ] {
        ui.painter()
            .with_clip_rect(side.intersect(ui.clip_rect()))
            .add(shadow.as_shape(rect, CornerRadius::same(7)));
    }
    let id = drag.id.clone();
    let removable = matches!(drag.from, Slot::User(_));
    paint_row(ui, app, rect, &id, false, removable, 0.9);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Drags `from` so its middle is at `center`, then says where it lands.
    fn drag(list: &[Entry], from: Slot, center: f32) -> Slot {
        let mut gap = list.iter().position(|e| *e == Entry::Row(from)).unwrap();
        let without: Vec<_> = list
            .iter()
            .copied()
            .filter(|e| *e != Entry::Row(from))
            .collect();
        for _ in 0..3 {
            gap = drop_gap(&without, gap, center);
        }
        drop_slot(&without, gap)
    }

    /// The middle of entry `i` of the undragged list.
    fn middle(list: &[Entry], i: usize) -> f32 {
        list[..i].iter().map(|e| e.height()).sum::<f32>() + list[i].height() / 2.0
    }

    fn at(list: &[Entry], entry: Entry) -> f32 {
        middle(list, list.iter().position(|e| *e == entry).unwrap())
    }

    #[test]
    fn a_row_left_in_place_stays() {
        let list = entries(true, 3, 3, 2);
        for slot in [Slot::User(0), Slot::User(2), Slot::UpNext(1)] {
            assert_eq!(drag(&list, slot, at(&list, Entry::Row(slot))), slot);
        }
    }

    #[test]
    fn reorder_inside_a_section() {
        let list = entries(true, 3, 3, 0);
        let up = at(&list, Entry::Row(Slot::User(0))) - 10.0;
        assert_eq!(drag(&list, Slot::User(2), up), Slot::User(0));
        let down = at(&list, Entry::Row(Slot::UpNext(2))) + 40.0;
        assert_eq!(drag(&list, Slot::UpNext(0), down), Slot::UpNext(2));
    }

    #[test]
    fn across_sections() {
        let list = entries(true, 2, 3, 2);
        // Above the first queued row: promoted.
        let top = at(&list, Entry::Row(Slot::User(0))) - 10.0;
        assert_eq!(drag(&list, Slot::UpNext(1), top), Slot::User(0));
        // Below the "Next up" title: demoted.
        let below = at(&list, Entry::Row(Slot::UpNext(0))) + 20.0;
        assert_eq!(drag(&list, Slot::User(0), below), Slot::UpNext(1));
        let above = at(&list, Entry::Row(Slot::UpNext(0))) - 10.0;
        assert_eq!(drag(&list, Slot::User(0), above), Slot::UpNext(0));
    }

    #[test]
    fn promotion_works_without_a_queue() {
        let list = entries(true, 0, 3, 0);
        let above = at(&list, Entry::Title(Section::UpNext)) - 10.0;
        assert_eq!(drag(&list, Slot::UpNext(2), above), Slot::User(0));
    }

    #[test]
    fn never_into_the_autoplay_projection() {
        let list = entries(true, 1, 2, 3);
        assert_eq!(drag(&list, Slot::User(0), 5000.0), Slot::UpNext(2));
        let list = entries(false, 2, 0, 3);
        assert_eq!(drag(&list, Slot::User(0), 5000.0), Slot::User(1));
    }

    #[test]
    fn nothing_goes_above_the_current_song_but_under_its_title() {
        let list = entries(true, 2, 0, 0);
        assert_eq!(drag(&list, Slot::User(1), 0.0), Slot::User(0));
        assert_eq!(
            drop_gap(&list, 2, at(&list, Entry::Current)),
            2,
            "the gap skips the current row"
        );
    }
}

# mp-app

The window: shell, views and developer switches, on eframe 0.38.

## Developer switches

| Switch | Effect |
|---|---|
| `MP_DATA_DIR=<dir>` | Data folder instead of `~/Library/Application Support/Music Player Native`. |
| `MP_LIBRARY=<dir>` | Music folder, winning over the saved setting. |
| `MP_IMPORT_FROM=<dir>` | Folder to copy the 1.x Electron app's data from on first launch. |
| `--screenshot <view[:arg]> <file.png>` | Draw one view at 1280x735, save it at 1 px per point, quit. |
| `--playing <title>`, `--theme light\|dark\|system`, `--accent <id>`, `--scroll <points>` | Extras for `--screenshot`, not saved. |
| `--timings` | Print launch, scan, memory, sort, scroll and idle CPU figures, quit. |
| `--play <file> --for <seconds>` | Headless playback at 5 % volume (`mp_audio::play_file`). |

Views: `songs albums album artists artist genres genre favorites playlists
playlist recaps recap onrepeat discover settings duplicates tagedit spotimport
search queue menu modal`. Arguments: album title, artist name, genre id,
playlist name, `week|month|year|lifetime`, search text, track title.

Data import runs only when `MP_DATA_DIR` is unset (from
`~/Library/Application Support/Music Player`) or `MP_IMPORT_FROM` names a
folder, so tests never read the real data. Sample tracks are installed only
when both `MP_DATA_DIR` and `MP_LIBRARY` are unset.

The process restarts itself with `MallocLargeCache=0` if that is not set.

## Layout of the code

Shared: `app` (window, layout, keys, life cycle), `state`
(`AppState`, loading, scanning), `actions`, `nav`, `widgets`, `table`, `cards`,
`art`, `icons`, `theme`, `fonts`, `sidebar`, `topbar`, `playerbar`, `devswitch`,
`macwindow` (traffic lights and sRGB colour matching, by Objective-C calls).

Every file in `views/` is one screen. `queue`, `menu`, `modal`, `toast` and `dnd`
draw over or beside them.

## Internal API

### A view

```rust
#[derive(Default)]
pub struct State { /* caches, keyed by app.revs */ }

pub fn show(ui: &mut egui::Ui, app: &mut AppState, state: &mut State /*, param */) {
    widgets::page(ui, app, |ui, app| {
        widgets::view_head(ui, app, "Title", Some("subtitle"), |ui, app| {
            // right-to-left: add the rightmost button first
        });
        Table::new(&state.rows, &table::LIST_COLUMNS).show(ui, app);
    });
}
```

Parameters: album key, artist name, genre id, playlist id or search query
(`&str`), `Period` (recap), `&[PathBuf]` (tag editor).

Rules: never touch the disk, decode or sort on each frame. Cache rows in
`State`, rebuilding when `app.revs.{library, playlists, favorites, history}`
change. Draw lists with `Table`, `cards::grid` or `widgets::virtual_rows`.

### Routes (`nav`)

`Route::{Songs, Albums, Artists, Genres, Favorites, Recaps, Playlists,
Settings, OnRepeat, Discover, Album(key), Artist(name), Genre(id),
Playlist(id), Search(query), Recap(period), TagEdit(paths), Duplicates,
SpotImport}`. Go with `app.navigate(route)`, `replace_route`, `back`,
`forward`, `goto_album`, `goto_artist`, `goto_genre`. Scroll positions are kept
per history entry by `widgets::page`.

### `AppState`

Data: `library` (`Arc<Library>`), `catalog` (albums, artists, genres, sorted
songs), `playlists`, `settings`, `favorites`, `radio` (history), `on_repeat`,
`discover`, `snap` (player state), `current()`, `up_next()`, `refs()`,
`playlist(id)`, `favorite_tracks()`.

Actions (`actions.rs`):

- Play: `play_list`, `play_rows`, `shuffle_play`, `play_next`, `add_to_queue`,
  `toggle_play`, `next`, `prev`, `seek`, `seek_by`, `set_volume_position`,
  `set_shuffle`, `cycle_repeat`, `set_autoplay`, `set_normalization`.
- Queue panel: `queue_open`, `remove_from_queue`, `clear_queue`, `move_queue`,
  `jump_to`.
- Playlists: `create_playlist`, `update_playlist`, `add_to_playlist`,
  `remove_from_playlist`, `move_in_playlist`, `delete_playlist`,
  `set_playlist_cover`, `save_playlists`.
- Settings: `update_settings(|s| ..)` (applied in memory and on the writer
  thread, so the closure runs twice), `set_theme`, `set_accent`.
- Library: `rescan`, `choose_library_folder`, `import_paths`; after writing tags
  or trashing files, `start_scan(false)`.
- Other: `toggle_favorite`, `is_favorite`, `sort_songs`, `refresh_discover`,
  `toast`.
- Menus and dialogs: set `app.menu = Some((pos, MenuRequest::..))` (drawn by
  `menu.rs`; `MenuRequest::AddToPlaylist { ids, header }` lists the
  playlists for any set of songs) or `app.modal = Some(Modal::..)` (drawn by `modal.rs`; keys other
  than ⌘W are off while open).
- File dialogs: `pick_folder`, `pick_file`, `pick_files`, each with a callback
  that gets `&mut AppState`.

Background work: `app.spawn_job(|| { /* slow */ move |app| { /* apply */ } })`.
Store writes go through `app.writer.push(|store| ..)`, which keeps their order.

`app.pending_csv` holds dropped CSV files for the Spotify import view.

### Widgets

- `widgets`: `page`, `take`, `virtual_rows`, `visible_rows`, `view_head`,
  `section_title`, `empty_state`, `empty_library`, `detail_header`
  (`DetailHead`, `Cover`), `detail_actions`, `button`, `tiny_button`,
  `icon_button`, `play_big`, `toggle`, `heart`, `chip`, `link`, `slider`,
  `bordered`, `shadow`, `art`, `placeholder`, `elided`, `spaced`, `paragraph`,
  `put`.
- `table`: `Table::new(rows, columns)` with `.sortable()`, `.playlist(id)`,
  `.reorderable()`; `show` returns a dragged `(from, to)`. `rows` are indices
  into `app.library.tracks`. `SONG_COLUMNS`, `LIST_COLUMNS`; `fmt_time`,
  `fmt_total`. It handles hearts, playing state, double click and the context
  menu.
- `cards`: `grid(ui, count, CARD_MIN, CARD_GAP, card_height, item)` and
  `card(ui, app, id, rect, &Card)` returning `clicked`, `play`, `menu`.
- `art`: `app.art.get(path, ArtSize::{Row, Card, Full(px)})` returns a texture
  or `None` while a thread loads it.
- `theme`: `app.theme` is a `Palette`; `corner(r)` follows the skin.
  `fonts::font(weight, size)` is Roboto Slab at a CSS weight.

## Drawing notes

- egui's dark-mode text boost and font hinting are off; with them every weight
  looked one step bolder than intended.
- Draw bordered boxes with `widgets::bordered`: `Painter::rect` strokes over
  what is behind the box, not over its fill.
- `style.animation_time` is 0 so a page does not reflow while its scroll bar
  appears. Use `animate_bool_with_time` where CSS has a transition.
- `table` is our own, not `egui_extras::TableBuilder`: the whole page scrolls
  and the header sticks.

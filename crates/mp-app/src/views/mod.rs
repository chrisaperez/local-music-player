//! One module per screen. Each has a `State` (kept between visits, for caches
//! and fields) and a `show`; this dispatcher is the only caller.

use crate::nav::Route;
use crate::state::AppState;

pub mod album;
pub mod albums;
pub mod artist;
pub mod artists;
pub mod discover;
pub mod duplicates;
pub mod favorites;
pub mod genre;
pub mod genres;
pub mod onrepeat;
pub mod playlist;
pub mod playlists;
pub mod recap;
pub mod recaps;
pub mod search;
pub mod settings;
pub mod songs;
pub mod spotimport;
pub mod tagedit;

#[derive(Default)]
pub struct States {
    pub album: album::State,
    pub albums: albums::State,
    pub artist: artist::State,
    pub artists: artists::State,
    pub discover: discover::State,
    pub duplicates: duplicates::State,
    pub favorites: favorites::State,
    pub genre: genre::State,
    pub genres: genres::State,
    pub onrepeat: onrepeat::State,
    pub playlist: playlist::State,
    pub playlists: playlists::State,
    pub recap: recap::State,
    pub recaps: recaps::State,
    pub search: search::State,
    pub settings: settings::State,
    pub songs: songs::State,
    pub spotimport: spotimport::State,
    pub tagedit: tagedit::State,
}

pub fn show(ui: &mut egui::Ui, app: &mut AppState, s: &mut States) {
    match app.nav.route().clone() {
        Route::Songs => songs::show(ui, app, &mut s.songs),
        Route::Albums => albums::show(ui, app, &mut s.albums),
        Route::Artists => artists::show(ui, app, &mut s.artists),
        Route::Genres => genres::show(ui, app, &mut s.genres),
        Route::Favorites => favorites::show(ui, app, &mut s.favorites),
        Route::Recaps => recaps::show(ui, app, &mut s.recaps),
        Route::Playlists => playlists::show(ui, app, &mut s.playlists),
        Route::Settings => settings::show(ui, app, &mut s.settings),
        Route::OnRepeat => onrepeat::show(ui, app, &mut s.onrepeat),
        Route::Discover => discover::show(ui, app, &mut s.discover),
        Route::Album(key) => album::show(ui, app, &mut s.album, &key),
        Route::Artist(name) => artist::show(ui, app, &mut s.artist, &name),
        Route::Genre(genre) => genre::show(ui, app, &mut s.genre, &genre),
        Route::Playlist(id) => playlist::show(ui, app, &mut s.playlist, &id),
        Route::Search(query) => search::show(ui, app, &mut s.search, &query),
        Route::Recap(period) => recap::show(ui, app, &mut s.recap, period),
        Route::TagEdit(paths) => tagedit::show(ui, app, &mut s.tagedit, &paths),
        Route::Duplicates => duplicates::show(ui, app, &mut s.duplicates),
        Route::SpotImport => spotimport::show(ui, app, &mut s.spotimport),
    }
}

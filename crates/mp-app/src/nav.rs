//! Routes and the back/forward history (`navigate`, `goBack`, `goForward`).

use std::path::PathBuf;

use mp_core::recap::Period;

/// Every screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    Songs,
    Albums,
    Artists,
    Genres,
    Favorites,
    Recaps,
    Playlists,
    /// The sidebar's "Settings" (`advanced`).
    Settings,
    OnRepeat,
    Discover,
    /// An [`mp_core::grouping::Album::key`].
    Album(String),
    /// Any spelling of the name.
    Artist(String),
    /// A canonical genre id.
    Genre(String),
    /// A playlist id.
    Playlist(String),
    Search(String),
    Recap(Period),
    TagEdit(Vec<PathBuf>),
    Duplicates,
    SpotImport,
}

impl Route {
    /// The sidebar entry to highlight (`NAV_PARENT`).
    pub fn parent(&self) -> Option<Route> {
        Some(match self {
            Self::Album(_) => Self::Albums,
            Self::Artist(_) => Self::Artists,
            Self::Genre(_) => Self::Genres,
            Self::Recap(_) => Self::Recaps,
            Self::Playlist(_) => Self::Playlists,
            Self::SpotImport | Self::Duplicates => Self::Settings,
            Self::Search(_) | Self::TagEdit(_) => return None,
            other => other.clone(),
        })
    }
}

struct Entry {
    route: Route,
    /// Names the entry's scroll position: egui keeps it under this id, so going
    /// back restores it.
    uid: u64,
}

pub struct History {
    stack: Vec<Entry>,
    index: usize,
    next_uid: u64,
}

impl History {
    pub fn new(start: Route) -> Self {
        Self {
            stack: vec![Entry {
                route: start,
                uid: 0,
            }],
            index: 0,
            next_uid: 1,
        }
    }

    pub fn route(&self) -> &Route {
        &self.stack[self.index].route
    }

    /// Identifies this visit of this screen.
    pub fn uid(&self) -> u64 {
        self.stack[self.index].uid
    }

    fn entry(&mut self, route: Route) -> Entry {
        let uid = self.next_uid;
        self.next_uid += 1;
        Entry { route, uid }
    }

    /// A new entry, dropping everything forward of here.
    pub fn push(&mut self, route: Route) {
        let entry = self.entry(route);
        self.stack.truncate(self.index + 1);
        self.stack.push(entry);
        self.index += 1;
    }

    /// Takes the place of the current entry.
    pub fn replace(&mut self, route: Route) {
        let entry = self.entry(route);
        self.stack[self.index] = entry;
    }

    pub fn can_back(&self) -> bool {
        self.index > 0
    }

    pub fn can_forward(&self) -> bool {
        self.index + 1 < self.stack.len()
    }

    pub fn back(&mut self) {
        self.index = self.index.saturating_sub(1);
    }

    pub fn forward(&mut self) {
        if self.can_forward() {
            self.index += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_forward_and_truncation() {
        let mut h = History::new(Route::Songs);
        h.push(Route::Albums);
        let albums = h.uid();
        h.push(Route::Album("x".into()));
        h.back();
        assert_eq!((h.route(), h.uid()), (&Route::Albums, albums));
        assert!(h.can_forward() && h.can_back());
        h.push(Route::Genres);
        assert!(!h.can_forward());
        h.back();
        h.back();
        assert_eq!(h.route(), &Route::Songs);
        assert!(!h.can_back());
        h.replace(Route::Artists);
        assert_eq!(h.route(), &Route::Artists);
    }
}

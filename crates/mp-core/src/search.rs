//! Library search. The caller debounces by 120 ms.

use crate::grouping::{Album, AlbumSort, Artist, Catalog, Genre, js_norm};
use crate::metadata::{canonical_genre, js_trim, primary_artist_name};

pub const MAX_GENRES: usize = 10;
pub const MAX_ARTISTS: usize = 8;
pub const MAX_ALBUMS: usize = 12;
pub const MAX_SONGS: usize = 100;

/// Each section, already cut to what is shown.
#[derive(Debug, Default)]
pub struct SearchResults<'a> {
    pub genres: Vec<&'a Genre>,
    pub artists: Vec<&'a Artist>,
    pub albums: Vec<&'a Album>,
    /// Indices into the library, in library order.
    pub songs: Vec<usize>,
}

impl SearchResults<'_> {
    pub fn is_empty(&self) -> bool {
        self.genres.is_empty()
            && self.artists.is_empty()
            && self.albums.is_empty()
            && self.songs.is_empty()
    }
}

/// A blank query finds nothing. `sort` is the Albums view's current order.
pub fn search<'a>(catalog: &'a Catalog, query: &str, sort: AlbumSort) -> SearchResults<'a> {
    let q = js_norm(query);
    if js_trim(query).is_empty() || q.is_empty() {
        return SearchResults::default();
    }
    // An alternative spelling of an artist finds that artist.
    let key = catalog.resolver().resolve(&primary_artist_name(query));
    let genre = canonical_genre(query);
    SearchResults {
        genres: catalog
            .genres()
            .iter()
            .filter(|g| !genre.is_empty() && g.id.contains(&genre))
            .take(MAX_GENRES)
            .collect(),
        artists: catalog
            .artists()
            .iter()
            .filter(|a| js_norm(&a.name).contains(&q) || a.key == key)
            .take(MAX_ARTISTS)
            .collect(),
        albums: catalog
            .albums(sort)
            .filter(|a| {
                js_norm(&a.title).contains(&q)
                    || js_norm(&a.artist).contains(&q)
                    || a.artist_key == key
            })
            .take(MAX_ALBUMS)
            .collect(),
        songs: catalog
            .meta
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                m.title.contains(&q)
                    || m.artist.contains(&q)
                    || m.album.contains(&q)
                    || m.artist_key == key
                    || m.credits.contains(&key)
            })
            .map(|(i, _)| i)
            .take(MAX_SONGS)
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grouping::tests::{genre, library, track};

    fn catalog() -> Catalog {
        Catalog::new(
            library(vec![
                genre(
                    track("a", "Sparkle", "山下達郎", "For You"),
                    "Rhythm and Blues",
                ),
                track("b", "Duet", "Ann & Bo", "Pair"),
                track("c", "Café", "Someone", "Bar"),
            ]),
            &[],
        )
    }

    fn songs(c: &Catalog, q: &str) -> Vec<String> {
        c.ids(&search(c, q, AlbumSort::Title).songs)
    }

    #[test]
    fn substrings_ignore_case_and_accents() {
        let c = catalog();
        assert_eq!(songs(&c, "CAFE"), ["c"]);
        assert_eq!(songs(&c, "for yo"), ["a"]);
    }

    #[test]
    fn aliases_and_split_credits() {
        let c = catalog();
        let found = search(&c, "Tatsuro Yamashita", AlbumSort::Title);
        assert_eq!(c.ids(&found.songs), ["a"]);
        assert_eq!(found.artists.len(), 1);
        assert_eq!(found.albums.len(), 1);
        // "bo" is a credit of "Ann & Bo" and a substring of it.
        assert_eq!(songs(&c, "bo"), ["b"]);
    }

    #[test]
    fn another_spelling_finds_a_second_credit() {
        let c = Catalog::new(
            library(vec![track("d", "Duet", "Ann & 山下達郎", "Pair")]),
            &[],
        );
        assert_eq!(songs(&c, "Tatsuro Yamashita"), ["d"]);
    }

    #[test]
    fn genres_match_through_aliases() {
        let c = catalog();
        let found = search(&c, "R&B", AlbumSort::Title);
        assert_eq!(found.genres.len(), 1);
        assert_eq!(found.genres[0].id, "r&b");
    }

    #[test]
    fn blank_and_unmatched_queries() {
        let c = catalog();
        assert!(search(&c, "  ", AlbumSort::Title).is_empty());
        assert!(search(&c, "zzzz", AlbumSort::Title).is_empty());
    }

    #[test]
    fn sections_are_capped() {
        let tracks = (0..130)
            .map(|i| {
                genre(
                    track(
                        &format!("t{i}"),
                        "x song",
                        &format!("x{i}"),
                        &format!("x{i}"),
                    ),
                    &format!("x{i}"),
                )
            })
            .collect();
        let c = Catalog::new(library(tracks), &[]);
        let found = search(&c, "x", AlbumSort::Title);
        assert_eq!(
            (
                found.genres.len(),
                found.artists.len(),
                found.albums.len(),
                found.songs.len()
            ),
            (10, 8, 12, 100)
        );
    }
}

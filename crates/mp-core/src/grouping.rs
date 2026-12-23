//! Albums, artists, genres and sort orders. Names are
//! compared with `icu_collator`, as JavaScript's `localeCompare` does.
//!
//! Build one [`Catalog`] per scan result (and per change of `artistAliases`).
//! It normalises every track once; the views then only look up or sort.
//! Track lists are indices into `catalog.library().tracks`.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use icu_collator::{Collator, CollatorBorrowed};
use regex::Regex;
use unicode_normalization::UnicodeNormalization;

use crate::metadata::{
    ArtistResolver, canonical_genre, cmp_utf16, primary_artist_name, split_artist_credits,
};
use crate::{Library, Track, TrackId};

static DIACRITIC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\p{Diacritic}").expect("fixed pattern"));

static COLLATOR: LazyLock<CollatorBorrowed<'static>> = LazyLock::new(|| {
    Collator::try_new(Default::default(), Default::default()).expect("compiled collation data")
});

/// NFD, strip diacritics, lowercase. Unlike
/// [`crate::metadata::norm_name`] it keeps white space as it is.
pub fn js_norm(s: &str) -> String {
    let decomposed: String = s.nfd().collect();
    DIACRITIC.replace_all(&decomposed, "").to_lowercase()
}

/// `a.localeCompare(b)`.
pub fn collate(a: &str, b: &str) -> Ordering {
    COLLATOR.compare(a, b)
}

fn credit(t: &Track) -> &str {
    if t.album_artist.is_empty() {
        &t.artist
    } else {
        &t.album_artist
    }
}

/// The canonical id of a track's main artist (`artistKeyOf`).
pub fn artist_key_of(t: &Track, resolver: &ArtistResolver) -> String {
    let key = resolver.resolve(&primary_artist_name(credit(t)));
    if key.is_empty() {
        "unknown artist".to_string()
    } else {
        key
    }
}

/// The spelling shown for a track's main artist.
pub fn primary_artist_display(t: &Track) -> String {
    let name = primary_artist_name(credit(t));
    if name.is_empty() {
        "Unknown Artist".to_string()
    } else {
        name
    }
}

fn album_key_from(artist_key: &str, album: &str) -> String {
    let album = if album.is_empty() {
        "Unknown Album"
    } else {
        album
    };
    format!("{artist_key}\0{}", js_norm(album))
}

/// Artist key + NUL + normalised album (`albumKey`).
pub fn album_key(t: &Track, resolver: &ArtistResolver) -> String {
    album_key_from(&artist_key_of(t, resolver), &t.album)
}

/// Album, disc, track (missing = 9999), title (`trackOrder`).
pub fn track_order(a: &Track, b: &Track) -> Ordering {
    let number = |n: Option<u32>| n.filter(|&n| n != 0).unwrap_or(9999);
    collate(&a.album, &b.album)
        .then_with(|| a.disc.unwrap_or(0).cmp(&b.disc.unwrap_or(0)))
        .then_with(|| number(a.track).cmp(&number(b.track)))
        .then_with(|| collate(&a.title, &b.title))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Album {
    /// See [`album_key`].
    pub key: String,
    pub artist_key: String,
    /// The album title of its first track.
    pub title: String,
    /// The most common spelling among the tracks.
    pub artist: String,
    /// The earliest year of its tracks.
    pub year: Option<i32>,
    pub art: Option<std::path::PathBuf>,
    /// In [`track_order`].
    pub tracks: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Artist {
    pub key: String,
    /// The most common spelling.
    pub name: String,
    pub art: Option<std::path::PathBuf>,
    pub album_count: usize,
    /// In library order; [`Catalog::artist_tracks`] sorts them.
    pub tracks: Vec<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Genre {
    /// Canonical id; the label is [`crate::metadata::display_genre`].
    pub id: String,
    pub count: usize,
}

/// The Albums view's order. Also used by artist pages and search.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlbumSort {
    /// By artist, year, title.
    Artist,
    /// By title, artist.
    #[default]
    Title,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SongSortKey {
    #[default]
    Title,
    Artist,
    Album,
    Genre,
    Year,
    Duration,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SongSort {
    pub key: SongSortKey,
    pub descending: bool,
}

/// What is computed once per track.
pub(crate) struct Meta {
    pub(crate) title: String,
    pub(crate) artist: String,
    pub(crate) album: String,
    genres: String,
    pub(crate) artist_key: String,
    pub(crate) album_key: String,
    /// Resolved ids of every credited artist.
    pub(crate) credits: Vec<String>,
}

/// Names counted in first-seen order.
#[derive(Default)]
struct Names(Vec<(String, usize)>);

impl Names {
    fn add(&mut self, name: String) {
        match self.0.iter_mut().find(|(n, _)| *n == name) {
            Some((_, count)) => *count += 1,
            None => self.0.push((name, 1)),
        }
    }

    /// The most common; the first seen wins a tie.
    fn top(self) -> String {
        let mut best = (String::new(), 0);
        for (name, count) in self.0 {
            if count > best.1 {
                best = (name, count);
            }
        }
        best.0
    }
}

/// One library, grouped.
pub struct Catalog {
    library: Arc<Library>,
    resolver: ArtistResolver,
    pub(crate) meta: Vec<Meta>,
    /// In first-seen order.
    albums: Vec<Album>,
    album_by_key: HashMap<String, usize>,
    by_title: Vec<usize>,
    by_artist: Vec<usize>,
    artists: Vec<Artist>,
    artist_by_key: HashMap<String, usize>,
    genres: Vec<Genre>,
}

impl Catalog {
    pub fn new(library: Arc<Library>, artist_aliases: &[Vec<String>]) -> Self {
        let resolver = ArtistResolver::new(artist_aliases);
        let mut meta = Vec::with_capacity(library.len());
        let mut albums: Vec<Album> = Vec::new();
        let mut album_by_key = HashMap::new();
        let mut album_names: Vec<Names> = Vec::new();
        let mut artists: Vec<Artist> = Vec::new();
        let mut artist_by_key = HashMap::new();
        let mut artist_names: Vec<Names> = Vec::new();
        let mut artist_albums: Vec<HashSet<usize>> = Vec::new();
        let mut genre_counts: HashMap<String, usize> = HashMap::new();

        for (i, t) in library.tracks.iter().enumerate() {
            let artist_key = artist_key_of(t, &resolver);
            let key = album_key_from(&artist_key, &t.album);
            let display = primary_artist_display(t);
            let year = t.year.filter(|&y| y != 0);

            let al = *album_by_key.entry(key.clone()).or_insert_with(|| {
                albums.push(Album {
                    key: key.clone(),
                    artist_key: artist_key.clone(),
                    title: t.album.clone(),
                    artist: String::new(),
                    year,
                    art: None,
                    tracks: Vec::new(),
                });
                album_names.push(Names::default());
                albums.len() - 1
            });
            let album = &mut albums[al];
            album.tracks.push(i);
            album_names[al].add(display.clone());
            if album.art.is_none() {
                album.art.clone_from(&t.art_path);
            }
            if let Some(y) = year
                && album.year.is_none_or(|a| y < a)
            {
                album.year = Some(y);
            }

            let ar = *artist_by_key.entry(artist_key.clone()).or_insert_with(|| {
                artists.push(Artist {
                    key: artist_key.clone(),
                    name: String::new(),
                    art: None,
                    album_count: 0,
                    tracks: Vec::new(),
                });
                artist_names.push(Names::default());
                artist_albums.push(HashSet::new());
                artists.len() - 1
            });
            let artist = &mut artists[ar];
            artist.tracks.push(i);
            artist_names[ar].add(display);
            artist_albums[ar].insert(al);
            if artist.art.is_none() {
                artist.art.clone_from(&t.art_path);
            }

            for g in &t.genres {
                *genre_counts.entry(g.clone()).or_insert(0) += 1;
            }

            meta.push(Meta {
                title: js_norm(&t.title),
                artist: js_norm(&t.artist),
                album: js_norm(&t.album),
                genres: t.genres.join(", "),
                artist_key,
                album_key: key,
                credits: split_artist_credits(&t.artist)
                    .iter()
                    .map(|c| resolver.resolve(c))
                    .collect(),
            });
        }

        for (album, names) in albums.iter_mut().zip(album_names) {
            album.artist = names.top();
            album
                .tracks
                .sort_by(|&a, &b| track_order(&library.tracks[a], &library.tracks[b]));
        }
        for ((artist, names), set) in artists.iter_mut().zip(artist_names).zip(artist_albums) {
            artist.name = names.top();
            artist.album_count = set.len();
        }
        artists.sort_by(|a, b| collate(&a.name, &b.name));
        let artist_by_key = artists
            .iter()
            .enumerate()
            .map(|(i, a)| (a.key.clone(), i))
            .collect();

        let mut genres: Vec<Genre> = genre_counts
            .into_iter()
            .map(|(id, count)| Genre { id, count })
            .collect();
        genres.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| collate(&a.id, &b.id))
                .then_with(|| cmp_utf16(&a.id, &b.id))
        });

        let mut by_title: Vec<usize> = (0..albums.len()).collect();
        let mut by_artist = by_title.clone();
        by_title.sort_by(|&x, &y| {
            let (x, y) = (&albums[x], &albums[y]);
            collate(&x.title, &y.title).then_with(|| collate(&x.artist, &y.artist))
        });
        by_artist.sort_by(|&x, &y| {
            let (x, y) = (&albums[x], &albums[y]);
            collate(&x.artist, &y.artist)
                .then_with(|| x.year.unwrap_or(0).cmp(&y.year.unwrap_or(0)))
                .then_with(|| collate(&x.title, &y.title))
        });

        Self {
            library,
            resolver,
            meta,
            albums,
            album_by_key,
            by_title,
            by_artist,
            artists,
            artist_by_key,
            genres,
        }
    }

    pub fn library(&self) -> &Arc<Library> {
        &self.library
    }

    pub fn resolver(&self) -> &ArtistResolver {
        &self.resolver
    }

    pub fn tracks<'a>(&'a self, indices: &[usize]) -> Vec<&'a Track> {
        indices
            .iter()
            .filter_map(|&i| self.library.tracks.get(i))
            .collect()
    }

    /// For `PlayerCmd::PlayList` and the queue commands.
    pub fn ids(&self, indices: &[usize]) -> Vec<TrackId> {
        self.tracks(indices).iter().map(|t| t.id.clone()).collect()
    }

    pub fn artist_key(&self, index: usize) -> Option<&str> {
        self.meta.get(index).map(|m| m.artist_key.as_str())
    }

    pub fn album_key(&self, index: usize) -> Option<&str> {
        self.meta.get(index).map(|m| m.album_key.as_str())
    }

    pub fn albums(&self, sort: AlbumSort) -> impl ExactSizeIterator<Item = &Album> {
        let order = match sort {
            AlbumSort::Title => &self.by_title,
            AlbumSort::Artist => &self.by_artist,
        };
        order.iter().map(|&i| &self.albums[i])
    }

    pub fn album(&self, key: &str) -> Option<&Album> {
        self.album_by_key.get(key).map(|&i| &self.albums[i])
    }

    /// Sorted by name.
    pub fn artists(&self) -> &[Artist] {
        &self.artists
    }

    pub fn artist_by_key(&self, key: &str) -> Option<&Artist> {
        self.artist_by_key.get(key).map(|&i| &self.artists[i])
    }

    /// Any spelling or alias of a name finds the artist.
    pub fn artist(&self, name: &str) -> Option<&Artist> {
        self.artist_by_key(&self.resolver.resolve(&primary_artist_name(name)))
            .or_else(|| self.artists.iter().find(|a| a.name == name))
    }

    /// An artist page's songs, in [`track_order`].
    pub fn artist_tracks(&self, artist: &Artist) -> Vec<usize> {
        let mut list = artist.tracks.clone();
        self.sort_by_track_order(&mut list);
        list
    }

    pub fn artist_albums(&self, artist: &Artist, sort: AlbumSort) -> Vec<&Album> {
        self.albums(sort)
            .filter(|a| a.artist_key == artist.key)
            .collect()
    }

    /// Most common first.
    pub fn genres(&self) -> &[Genre] {
        &self.genres
    }

    /// A genre page's songs. `name` is a canonical id or any tag spelling.
    pub fn genre_tracks(&self, name: &str) -> Vec<usize> {
        let id = canonical_genre(name);
        let mut list: Vec<usize> = (0..self.library.len())
            .filter(|&i| self.library.tracks[i].genres.contains(&id))
            .collect();
        self.sort_by_track_order(&mut list);
        list
    }

    fn sort_by_track_order(&self, list: &mut [usize]) {
        let tracks = &self.library.tracks;
        list.sort_by(|&a, &b| track_order(&tracks[a], &tracks[b]));
    }

    /// The Songs view (`sortedSongs`).
    pub fn sorted_songs(&self, sort: SongSort) -> Vec<usize> {
        let tracks = &self.library.tracks;
        let mut list: Vec<usize> = (0..tracks.len()).collect();
        list.sort_by(|&a, &b| {
            let (x, y) = (&self.meta[a], &self.meta[b]);
            let (s, t) = (&tracks[a], &tracks[b]);
            match sort.key {
                SongSortKey::Title => Ordering::Equal,
                SongSortKey::Artist => {
                    cmp_utf16(&x.artist, &y.artist).then_with(|| track_order(s, t))
                }
                SongSortKey::Album => cmp_utf16(&x.album, &y.album).then_with(|| track_order(s, t)),
                SongSortKey::Genre => cmp_utf16(&x.genres, &y.genres),
                SongSortKey::Year => s.year.unwrap_or(0).cmp(&t.year.unwrap_or(0)),
                SongSortKey::Duration => s.duration.cmp(&t.duration),
            }
            .then_with(|| cmp_utf16(&x.title, &y.title))
        });
        // The JavaScript negates its comparator, which never answers "equal",
        // so exact ties reverse too.
        if sort.descending {
            list.reverse();
        }
        list
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::metadata::parse_genres;

    pub(crate) fn track(id: &str, title: &str, artist: &str, album: &str) -> Track {
        Track {
            id: id.into(),
            path: format!("/m/{id}.flac").into(),
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            duration: 200,
            ..Track::default()
        }
    }

    pub(crate) fn genre(mut t: Track, g: &str) -> Track {
        t.genre = g.into();
        t.genres = parse_genres(g);
        t
    }

    pub(crate) fn library(tracks: Vec<Track>) -> Arc<Library> {
        Arc::new(Library::new(tracks, Vec::new()))
    }

    fn ids(c: &Catalog, list: &[usize]) -> String {
        c.ids(list).join(" ")
    }

    #[test]
    fn js_norm_keeps_spaces() {
        assert_eq!(js_norm("  Ünder   Ground "), "  under   ground ");
        assert_eq!(js_norm("コーヒー"), "コヒ");
    }

    #[test]
    fn collate_is_locale_order_not_byte_order() {
        assert_eq!(collate("apple", "Banana"), Ordering::Less);
        assert_eq!(collate("é", "f"), Ordering::Less);
        assert_eq!(collate("a", "A"), Ordering::Less);
    }

    #[test]
    fn albums_group_collaborations_and_aliases() {
        let mut a = track("a", "One", "山下達郎", "Spacy");
        a.year = Some(1980);
        a.track = Some(2);
        let mut b = track("b", "Two", "Tatsuro Yamashita, Someone", "SPACY");
        b.year = Some(1977);
        b.track = Some(1);
        b.art_path = Some("/art/b".into());
        let c = track("c", "Three", "Tatsuro Yamashita feat. X", "Spacy");
        let catalog = Catalog::new(library(vec![a, b, c]), &[]);
        assert_eq!(catalog.albums(AlbumSort::Title).len(), 1);
        let album = catalog.albums(AlbumSort::Title).next().expect("one album");
        assert_eq!(album.key, "tatsuro yamashita\0spacy");
        assert_eq!(album.title, "Spacy");
        assert_eq!(album.artist, "Tatsuro Yamashita");
        assert_eq!(album.year, Some(1977));
        assert_eq!(album.art.as_deref(), Some(std::path::Path::new("/art/b")));
        // Album title first ("SPACY" collates after "Spacy"), then track number.
        assert_eq!(ids(&catalog, &album.tracks), "a c b");
        assert_eq!(catalog.artists().len(), 1);
        assert_eq!(catalog.artists()[0].album_count, 1);
        assert!(catalog.artist("山下 達郎").is_some());
    }

    #[test]
    fn album_artist_wins_and_blank_names_are_unknown() {
        let mut a = track("a", "One", "Guest", "");
        a.album_artist = "Host".into();
        let b = track("b", "Two", "", "");
        let resolver = ArtistResolver::default();
        assert_eq!(album_key(&a, &resolver), "host\0unknown album");
        assert_eq!(artist_key_of(&b, &resolver), "unknown artist");
        assert_eq!(primary_artist_display(&b), "Unknown Artist");
    }

    #[test]
    fn album_sorts() {
        let mut a = track("a", "1", "Bee", "Alpha");
        a.year = Some(2000);
        let mut b = track("b", "2", "ant", "Zulu");
        b.year = Some(1990);
        let mut c = track("c", "3", "ant", "Beta");
        c.year = Some(2010);
        let catalog = Catalog::new(library(vec![a, b, c]), &[]);
        let names = |s| {
            catalog
                .albums(s)
                .map(|a| a.title.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(AlbumSort::Title), ["Alpha", "Beta", "Zulu"]);
        assert_eq!(names(AlbumSort::Artist), ["Zulu", "Beta", "Alpha"]);
    }

    #[test]
    fn genres_by_count_then_name() {
        let catalog = Catalog::new(
            library(vec![
                genre(track("a", "1", "x", "y"), "Rock; Pop"),
                genre(track("b", "2", "x", "y"), "pop"),
                genre(track("c", "3", "x", "y"), "Ambient"),
            ]),
            &[],
        );
        let got: Vec<_> = catalog
            .genres()
            .iter()
            .map(|g| (g.id.as_str(), g.count))
            .collect();
        assert_eq!(got, [("pop", 2), ("ambient", 1), ("rock", 1)]);
        assert_eq!(ids(&catalog, &catalog.genre_tracks("POP")), "a b");
    }

    #[test]
    fn missing_track_numbers_sort_last() {
        let a = track("a", "A", "x", "y");
        let mut b = track("b", "B", "x", "y");
        b.track = Some(12);
        assert_eq!(track_order(&a, &b), Ordering::Greater);
        let mut zero = a.clone();
        zero.track = Some(0);
        assert_eq!(track_order(&zero, &b), Ordering::Greater);
    }

    #[test]
    fn song_sorts_both_ways() {
        let mut a = track("a", "Éclair", "Zed", "B");
        a.year = Some(1999);
        a.duration = 10;
        let mut b = track("b", "apple", "Abe", "C");
        b.duration = 30;
        let mut c = track("c", "Fig", "Abe", "A");
        c.year = Some(1999);
        c.duration = 20;
        let catalog = Catalog::new(library(vec![a, b, c]), &[]);
        let run = |key, descending| {
            ids(
                &catalog,
                &catalog.sorted_songs(SongSort { key, descending }),
            )
        };
        assert_eq!(run(SongSortKey::Title, false), "b a c");
        assert_eq!(run(SongSortKey::Title, true), "c a b");
        // Ties on artist fall back to album order.
        assert_eq!(run(SongSortKey::Artist, false), "c b a");
        assert_eq!(run(SongSortKey::Album, false), "c a b");
        // No year sorts as 0; equal years by title.
        assert_eq!(run(SongSortKey::Year, false), "b a c");
        assert_eq!(run(SongSortKey::Duration, true), "b c a");
    }

    #[test]
    fn exact_ties_reverse_when_descending() {
        let catalog = Catalog::new(
            library(vec![
                track("a", "Same", "x", "y"),
                track("b", "Same", "x", "y"),
            ]),
            &[],
        );
        let run = |descending| {
            ids(
                &catalog,
                &catalog.sorted_songs(SongSort {
                    key: SongSortKey::Title,
                    descending,
                }),
            )
        };
        assert_eq!(run(false), "a b");
        assert_eq!(run(true), "b a");
    }
}

//! Similarity and autoplay recommendations.
//!
//! The player takes a [`Radio`] as both its recommender and (through
//! [`Radio::sink`]) its play sink, so plays of this session count at once:
//!
//! ```ignore
//! let radio = Radio::new(store.load_history()?, &settings.artist_aliases,
//!                        settings.path_aliases.clone());
//! let deps = PlayerDeps {
//!     recommender: Box::new(radio.clone()),
//!     sink: Box::new(radio.sink(store.clone())),
//!     ..
//! };
//! ```
//!
//! The UI keeps its clone for recaps, On Repeat and Discover Mix
//! ([`Radio::history`]). The library is passed in on every call, so a new scan
//! needs nothing here; if migration or healing rewrote `history.json`, call
//! [`Radio::set_history`].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::grouping::artist_key_of;
use crate::metadata::ArtistResolver;
use crate::store::Refs;
use crate::{ExcludeSet, Library, Play, PlaySink, Random, Recommender, SystemRandom};
use crate::{Track, TrackId};

/// Plays considered recent.
const RECENT: usize = 50;
/// Repetition penalty: `score / (1 + n * PENALTY)`.
const PENALTY: f64 = 3.0;
/// Below this size the penalty and the recency exclusion are off.
const SMALL_LIBRARY: usize = 30;

/// The library entry a play refers to, if it is still there (`playTrack`).
pub fn play_track<'a>(play: &Play, refs: &Refs<'a>) -> Option<&'a Track> {
    match play.id.as_deref().filter(|id| !id.is_empty()) {
        Some(id) => refs.get(id),
        None => refs.get(&play.p.as_ref()?.to_string_lossy()),
    }
}

/// Artist keys by credit text, so each is normalised once.
#[derive(Default)]
pub(crate) struct ArtistKeys {
    pub(crate) resolver: ArtistResolver,
    cache: HashMap<String, Arc<str>>,
}

impl ArtistKeys {
    pub(crate) fn new(resolver: ArtistResolver) -> Self {
        Self {
            resolver,
            cache: HashMap::new(),
        }
    }

    pub(crate) fn of(&mut self, t: &Track) -> Arc<str> {
        let credit = if t.album_artist.is_empty() {
            &t.artist
        } else {
            &t.album_artist
        };
        if let Some(key) = self.cache.get(credit) {
            return key.clone();
        }
        let key: Arc<str> = artist_key_of(t, &self.resolver).into();
        self.cache.insert(credit.clone(), key.clone());
        key
    }
}

/// How often each genre and artist was played, over the whole history.
#[derive(Default)]
pub(crate) struct Taste<'a> {
    pub(crate) genres: HashMap<&'a str, u32>,
    pub(crate) artists: HashMap<Arc<str>, u32>,
}

impl<'a> Taste<'a> {
    pub(crate) fn of(history: &[Play], refs: &Refs<'a>, keys: &mut ArtistKeys) -> Self {
        let mut taste = Self::default();
        for t in history.iter().filter_map(|p| play_track(p, refs)) {
            for g in &t.genres {
                *taste.genres.entry(g.as_str()).or_insert(0) += 1;
            }
            *taste.artists.entry(keys.of(t)).or_insert(0) += 1;
        }
        taste
    }
}

fn score_pair(a: &Track, b: &Track, same_artist: bool) -> f64 {
    if a.path == b.path {
        return -1.0;
    }
    let mut score = 0.0;
    if same_artist {
        score += 3.0;
    }
    if !a.genres.is_empty() && !b.genres.is_empty() {
        // Both lists are short and free of repeats, so no sets are needed.
        let inter = b.genres.iter().filter(|g| a.genres.contains(g)).count();
        let union = a.genres.len() + b.genres.len() - inter;
        score += 4.0 * (inter as f64 / union as f64);
    }
    if let (Some(x), Some(y)) = (a.year, b.year)
        && x != 0
        && y != 0
    {
        score += (1.5 - f64::from((x - y).abs()) / 8.0).max(0.0);
    }
    score
}

/// +3 same artist, +4 x genre Jaccard, up to +1.5 for nearby years; -1 for the
/// same record.
pub fn similarity(a: &Track, b: &Track, resolver: &ArtistResolver) -> f64 {
    score_pair(
        a,
        b,
        artist_key_of(a, resolver) == artist_key_of(b, resolver),
    )
}

/// `Math.floor(Math.random() * len)`.
pub(crate) fn pick_index(random: &mut dyn Random, len: usize) -> usize {
    ((random.random() * len as f64) as usize).min(len.saturating_sub(1))
}

fn recommend<'a>(
    refs: &Refs<'a>,
    seed: &Track,
    exclude: &ExcludeSet,
    history: &[Play],
    keys: &mut ArtistKeys,
    random: &mut dyn Random,
) -> Option<&'a Track> {
    let tracks = &refs.library.tracks;
    if tracks.is_empty() {
        return None;
    }
    let taste = Taste::of(history, refs, keys);

    let mut recent_counts: HashMap<Arc<str>, u32> = HashMap::new();
    let mut recent_paths = HashSet::new();
    let start = history.len().saturating_sub(RECENT);
    for t in history[start..].iter().filter_map(|p| play_track(p, refs)) {
        recent_paths.insert(t.path.as_path());
        recent_paths.insert(t.stream_path());
        *recent_counts.entry(keys.of(t)).or_insert(0) += 1;
    }

    // Count every entry of the exclude set, which holds each track by
    // id, by path and (for a duplicate) by streamed path.
    let by_id = exclude.ids.iter().filter_map(|id| refs.library.get(id));
    let by_path = exclude
        .paths
        .iter()
        .filter_map(|p| refs.library.get_by_path(p));
    for t in by_id.chain(by_path) {
        *recent_counts.entry(keys.of(t)).or_insert(0) += 1;
    }

    let small = tracks.len() < SMALL_LIBRARY;
    let seed_key = keys.of(seed);
    let mut scored: Vec<(&Track, f64)> = Vec::new();
    for t in tracks {
        if t.path == seed.path || t.stream_path() == seed.stream_path() || exclude.contains(t) {
            continue;
        }
        if !small
            && (recent_paths.contains(t.path.as_path()) || recent_paths.contains(t.stream_path()))
        {
            continue;
        }
        let key = keys.of(t);
        let mut s = score_pair(seed, t, seed_key == key);
        if s < 0.0 {
            continue;
        }
        if let Some(&n) = taste.artists.get(&key) {
            s += (f64::from(n) * 0.3).min(1.5);
        }
        for g in &t.genres {
            if let Some(&n) = taste.genres.get(g.as_str()) {
                s += (f64::from(n) * 0.15).min(1.0);
            }
        }
        s += random.random() * 0.6;
        if !small {
            let n = recent_counts.get(&key).copied().unwrap_or(0);
            s /= 1.0 + f64::from(n) * PENALTY;
        }
        scored.push((t, s));
    }

    if scored.is_empty() {
        let pool: Vec<&Track> = tracks
            .iter()
            .filter(|t| t.path != seed.path && !exclude.contains(t))
            .collect();
        if pool.is_empty() {
            return None;
        }
        return Some(pool[pick_index(random, pool.len())]);
    }
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));
    scored.truncate(8);
    let i = pick_index(random, scored.len());
    Some(scored[i].0)
}

struct State {
    history: Vec<Play>,
    keys: ArtistKeys,
    path_aliases: BTreeMap<String, String>,
    random: Box<dyn Random>,
}

/// The autoplay recommender and the in-memory play history. Clones share both.
#[derive(Clone)]
pub struct Radio(Arc<Mutex<State>>);

impl Radio {
    pub fn new(
        history: Vec<Play>,
        artist_aliases: &[Vec<String>],
        path_aliases: BTreeMap<String, String>,
    ) -> Self {
        Self::with_random(
            history,
            artist_aliases,
            path_aliases,
            Box::new(SystemRandom),
        )
    }

    pub fn with_random(
        history: Vec<Play>,
        artist_aliases: &[Vec<String>],
        path_aliases: BTreeMap<String, String>,
        random: Box<dyn Random>,
    ) -> Self {
        Self(Arc::new(Mutex::new(State {
            history,
            keys: ArtistKeys::new(ArtistResolver::new(artist_aliases)),
            path_aliases,
            random,
        })))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A sink that remembers each play here and passes it on to `inner`.
    pub fn sink<S: PlaySink>(&self, inner: S) -> RadioSink<S> {
        RadioSink {
            radio: self.clone(),
            inner,
        }
    }

    /// Adds a play to the in-memory history only.
    pub fn remember(&self, play: Play) {
        let has_id = play.id.as_deref().is_some_and(|id| !id.is_empty());
        let has_path = play.p.as_ref().is_some_and(|p| !p.as_os_str().is_empty());
        if has_id || has_path {
            self.state().history.push(play);
        }
    }

    /// A copy of the history, oldest first.
    pub fn history(&self) -> Vec<Play> {
        self.state().history.clone()
    }

    pub fn set_history(&self, history: Vec<Play>) {
        self.state().history = history;
    }

    pub fn set_artist_aliases(&self, artist_aliases: &[Vec<String>]) {
        self.state().keys = ArtistKeys::new(ArtistResolver::new(artist_aliases));
    }

    pub fn set_path_aliases(&self, path_aliases: BTreeMap<String, String>) {
        self.state().path_aliases = path_aliases;
    }
}

impl Recommender for Radio {
    fn recommend_next(
        &mut self,
        library: &Library,
        seed: &Track,
        exclude: &ExcludeSet,
    ) -> Option<TrackId> {
        let mut guard = self.state();
        let state = &mut *guard;
        let refs = Refs {
            library,
            path_aliases: &state.path_aliases,
        };
        recommend(
            &refs,
            seed,
            exclude,
            &state.history,
            &mut state.keys,
            state.random.as_mut(),
        )
        .map(|t| t.id.clone())
    }
}

/// See [`Radio::sink`].
pub struct RadioSink<S> {
    radio: Radio,
    inner: S,
}

impl<S: PlaySink> PlaySink for RadioSink<S> {
    fn record_play(&mut self, play: Play) {
        self.radio.remember(play.clone());
        self.inner.record_play(play);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::grouping::tests::{genre, library, track};

    pub(crate) fn play(id: &str, t: f64) -> Play {
        Play {
            id: Some(id.into()),
            t,
            ms: 60_000.0,
            ..Play::default()
        }
    }

    fn radio(history: Vec<Play>, random: f64) -> Radio {
        Radio::with_random(history, &[], BTreeMap::new(), Box::new(move || random))
    }

    fn exclude(library: &Library, ids: &[&str]) -> ExcludeSet {
        let mut set = ExcludeSet::default();
        for id in ids {
            set.insert(library.get(id).expect("in library"));
        }
        set
    }

    fn year(mut t: Track, y: i32) -> Track {
        t.year = Some(y);
        t
    }

    #[test]
    fn similarity_terms() {
        let r = ArtistResolver::default();
        let a = year(genre(track("a", "1", "X", "l"), "pop, rock"), 2000);
        let b = year(genre(track("b", "2", "x", "l"), "pop, jazz"), 2004);
        // 3 + 4 * 1/3 + (1.5 - 4/8)
        assert!((similarity(&a, &b, &r) - (3.0 + 4.0 / 3.0 + 1.0)).abs() < 1e-12);
        let far = year(genre(track("c", "3", "Y", "l"), "folk"), 1950);
        assert_eq!(similarity(&a, &far, &r), 0.0);
        let bare = track("d", "4", "Y", "l");
        assert_eq!(similarity(&a, &bare, &r), 0.0);
        assert_eq!(similarity(&a, &a, &r), -1.0);
    }

    #[test]
    fn small_library_skips_seed_excluded_and_its_file() {
        let seed = track("s", "seed", "A", "l");
        let mut twin = track("t", "seed", "A", "m");
        twin.source_path = Some(seed.path.clone());
        let lib = library(vec![
            seed.clone(),
            twin,
            track("x", "x", "A", "l"),
            track("y", "y", "B", "l"),
        ]);
        // Recently played does not matter below 30 tracks.
        let mut r = radio(vec![play("x", 1.0)], 0.0);
        let got = r.recommend_next(&lib, &seed, &ExcludeSet::default());
        assert_eq!(got.as_deref(), Some("x"));
        let got = r.recommend_next(&lib, &seed, &exclude(&lib, &["x"]));
        assert_eq!(got.as_deref(), Some("y"));
        let got = r.recommend_next(&lib, &seed, &exclude(&lib, &["x", "y"]));
        // Only the twin is left: nothing scores, so the last resort takes it.
        assert_eq!(got.as_deref(), Some("t"));
        let got = r.recommend_next(&lib, &seed, &exclude(&lib, &["x", "y", "t"]));
        assert_eq!(got, None);
    }

    /// 30 tracks: a seed, one by artist "Near" and 28 others by distinct artists.
    fn big() -> Vec<Track> {
        let mut v = vec![
            genre(track("s", "seed", "Near", "l"), "pop"),
            genre(track("n", "near", "Near", "l"), "pop"),
        ];
        for i in 0..28 {
            v.push(track(&format!("o{i}"), "o", &format!("Other{i}"), "l"));
        }
        v
    }

    fn picks(history: Vec<Play>, excluded: &[&str]) -> Option<String> {
        let lib = library(big());
        let seed = lib.get("s").expect("seed").clone();
        radio(history, 0.0).recommend_next(&lib, &seed, &exclude(&lib, excluded))
    }

    #[test]
    fn large_library_drops_recent_plays_and_penalises_their_artist() {
        // Similarity 7 puts "n" first.
        assert_eq!(picks(vec![], &[]).as_deref(), Some("n"));
        // "n" among the last 50 plays is skipped outright.
        assert_ne!(picks(vec![play("n", 1.0)], &[]).as_deref(), Some("n"));
        // The 50th play back still counts.
        let mut edge = vec![play("n", 1.0)];
        edge.extend((0..49).map(|_| play("gone", 2.0)));
        assert_ne!(picks(edge, &[]).as_deref(), Some("n"));
        // 51 plays ago it is allowed again.
        let mut old = vec![play("n", 1.0)];
        old.extend((0..50).map(|_| play("gone", 2.0)));
        assert_eq!(picks(old, &[]).as_deref(), Some("n"));
    }

    #[test]
    fn the_exclude_set_counts_each_reference() {
        // Give one other artist a similarity of 4 (same genre) against "n"'s 7
        // for the same artist and genre. The excluded seed counts twice for
        // "Near" (id and path): 7 / (1 + 2 * 3) = 1 < 4.
        let mut tracks = big();
        tracks[2] = genre(tracks[2].clone(), "pop");
        let lib = library(tracks);
        let seed = lib.get("s").expect("seed").clone();
        let mut r = radio(vec![], 0.0);
        let got = r.recommend_next(&lib, &seed, &ExcludeSet::default());
        assert_eq!(got.as_deref(), Some("n"));
        let got = r.recommend_next(&lib, &seed, &exclude(&lib, &["s"]));
        assert_eq!(got.as_deref(), Some("o0"));

        // Exactly: n = 2 gives 7/7 = 1.0. A rival at 1.2 wins, so n is not 1
        // (7/4) and is at least 2.
        let mut tracks = big();
        tracks[0] = year(tracks[0].clone(), 2000);
        tracks[2] = year(tracks[2].clone(), 2002); // 1.5 - 2/8 = 1.25
        let lib = library(tracks);
        let seed = lib.get("s").expect("seed").clone();
        let got = r.recommend_next(&lib, &seed, &exclude(&lib, &["s"]));
        assert_eq!(got.as_deref(), Some("o0"));
    }

    #[test]
    fn picks_among_the_top_eight() {
        let lib = library(big());
        let seed = lib.get("s").expect("seed").clone();
        // random just under 1 adds 0.6 everywhere and takes the 8th.
        let got = radio(vec![], 0.999).recommend_next(&lib, &seed, &ExcludeSet::default());
        assert_eq!(got.as_deref(), Some("o6"));
    }

    #[test]
    fn profile_bonuses_are_capped() {
        let lib = library(vec![genre(track("a", "1", "A", "l"), "pop")]);
        let refs_aliases = BTreeMap::new();
        let refs = Refs {
            library: &lib,
            path_aliases: &refs_aliases,
        };
        let history: Vec<Play> = (0..9).map(|_| play("a", 1.0)).collect();
        let mut keys = ArtistKeys::default();
        let taste = Taste::of(&history, &refs, &mut keys);
        assert_eq!(taste.genres.get("pop"), Some(&9));
        assert_eq!(taste.artists.get("a"), Some(&9));
    }

    #[test]
    fn session_plays_reach_the_recommender() {
        struct Sink(Vec<Play>);
        impl PlaySink for Sink {
            fn record_play(&mut self, play: Play) {
                self.0.push(play);
            }
        }
        let lib = library(big());
        let seed = lib.get("s").expect("seed").clone();
        let mut r = radio(vec![], 0.0);
        let mut sink = r.sink(Sink(Vec::new()));
        sink.record_play(play("n", 1.0));
        sink.record_play(Play::default());
        assert_eq!(sink.inner.0.len(), 2);
        assert_eq!(r.history().len(), 1);
        let got = r.recommend_next(&lib, &seed, &ExcludeSet::default());
        assert_ne!(got.as_deref(), Some("n"));
    }

    #[test]
    fn plays_resolve_by_id_or_else_path() {
        let lib = library(vec![track("a", "1", "A", "l")]);
        let aliases = BTreeMap::from([("/old".to_string(), "/m/a.flac".to_string())]);
        let refs = Refs {
            library: &lib,
            path_aliases: &aliases,
        };
        let by_path = |p: &str| Play {
            p: Some(p.into()),
            ..Play::default()
        };
        assert!(play_track(&by_path("/m/a.flac"), &refs).is_some());
        assert!(play_track(&by_path("/old"), &refs).is_some());
        // An id that does not resolve is not rescued by the path.
        let mut stale = by_path("/m/a.flac");
        stale.id = Some("gone".into());
        assert!(play_track(&stale, &refs).is_none());
    }
}

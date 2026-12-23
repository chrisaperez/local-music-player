//! On Repeat, Discover Mix and ISO week keys.
//!
//! Both lists are cached per ISO week in `settings.json`
//! ([`crate::store::WeeklyCache`]). Call [`on_repeat`] or [`discover`] after a
//! scan, and save [`Weekly::cache`] when it is set:
//!
//! ```ignore
//! let weekly = discover(&settings.discover, today, false, &catalog, &history, &refs, &mut random);
//! if let Some(cache) = weekly.cache {
//!     store.update_settings(|s| s.discover = cache)?;
//! }
//! ```

use std::collections::{HashMap, HashSet};

use chrono::{Datelike as _, NaiveDate};

use crate::grouping::Catalog;
use crate::recommend::{ArtistKeys, Taste, pick_index, play_track};
use crate::store::{Refs, WeeklyCache};
use crate::{Play, Random, Track, TrackId};

pub const MIX_SIZE: usize = 30;
const DAY_MS: f64 = 86_400_000.0;

/// `2026-W01`. Pass the local date.
pub fn iso_week_key(date: NaiveDate) -> String {
    let week = date.iso_week();
    format!("{}-W{:02}", week.year(), week.week())
}

/// Plays of the last 30 days: tracks played at least twice, most first, 30.
pub fn compute_on_repeat(history: &[Play], refs: &Refs, now_ms: f64) -> Vec<TrackId> {
    let from = now_ms - 30.0 * DAY_MS;
    let mut counts: Vec<(&str, u32)> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for p in history.iter().filter(|p| p.t >= from) {
        let Some(t) = play_track(p, refs) else {
            continue;
        };
        let i = *at.entry(&t.id).or_insert_with(|| {
            counts.push((&t.id, 0));
            counts.len() - 1
        });
        counts[i].1 += 1;
    }
    counts.retain(|&(_, n)| n >= 2);
    counts.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
    counts
        .into_iter()
        .take(MIX_SIZE)
        .map(|(id, _)| id.to_string())
        .collect()
}

/// Fills up to `limit` from a list sorted by score, at most one and then two
/// per artist and per album, then ignoring the caps (`pickDiverse`).
pub fn pick_diverse(catalog: &Catalog, sorted: &[usize], limit: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut chosen = HashSet::new();
    let mut artists: HashMap<&str, u32> = HashMap::new();
    let mut albums: HashMap<&str, u32> = HashMap::new();
    for cap in 1..=2 {
        for &i in sorted {
            if out.len() >= limit {
                break;
            }
            let (Some(artist), Some(album)) = (catalog.artist_key(i), catalog.album_key(i)) else {
                continue;
            };
            if chosen.contains(&i)
                || artists.get(artist).copied().unwrap_or(0) >= cap
                || albums.get(album).copied().unwrap_or(0) >= cap
            {
                continue;
            }
            out.push(i);
            chosen.insert(i);
            *artists.entry(artist).or_insert(0) += 1;
            *albums.entry(album).or_insert(0) += 1;
        }
    }
    for &i in sorted {
        if out.len() >= limit {
            break;
        }
        if chosen.insert(i) {
            out.push(i);
        }
    }
    out
}

/// A new mix drawn at random from the less-played half of the library, leaning
/// gently toward the user's taste and away from the albums of `previous`, or 30
/// random tracks while there is no history.
pub fn discover_mix(
    catalog: &Catalog,
    history: &[Play],
    refs: &Refs,
    previous: &[String],
    random: &mut dyn Random,
) -> Vec<TrackId> {
    let tracks = &catalog.library().tracks;
    if history.is_empty() {
        let mut order: Vec<usize> = (0..tracks.len()).collect();
        let n = order.len().min(MIX_SIZE);
        for i in 0..n {
            let j = i + pick_index(random, order.len() - i);
            order.swap(i, j);
        }
        order.truncate(n);
        return catalog.ids(&order);
    }

    let mut keys = ArtistKeys::new(catalog.resolver().clone());
    let taste = Taste::of(history, refs, &mut keys);
    let mut plays: HashMap<&str, u32> = HashMap::new();
    for t in history.iter().filter_map(|p| play_track(p, refs)) {
        *plays.entry(&t.id).or_insert(0) += 1;
    }
    let count = |t: &Track| plays.get(t.id.as_str()).copied().unwrap_or(0);

    let mut counts: Vec<u32> = tracks.iter().map(count).collect();
    counts.sort_unstable();
    let median = counts
        .get(counts.len().saturating_sub(1) / 2)
        .copied()
        .unwrap_or(0);

    let pool: Vec<usize> = (0..tracks.len())
        .filter(|&i| count(&tracks[i]) <= median)
        .collect();
    let mut album_size: HashMap<&str, u32> = HashMap::new();
    for album in pool.iter().filter_map(|&i| catalog.album_key(i)) {
        *album_size.entry(album).or_insert(0) += 1;
    }

    // Weighted random order (Efraimidis-Spirakis: sort by ln(random) / weight).
    // Taste at most doubles a track's odds, so any album can come up; dividing
    // by album size gives long and short albums the same chance.
    let mut scored: Vec<(usize, f64)> = Vec::new();
    for i in pool {
        let t = &tracks[i];
        let mut liking = 0.0;
        if let Some(&a) = catalog.artist_key(i).and_then(|k| taste.artists.get(k)) {
            liking += (f64::from(a) * 0.5).min(3.0);
        }
        for g in &t.genres {
            if let Some(&c) = taste.genres.get(g.as_str()) {
                liking += (f64::from(c) * 0.25).min(2.0);
            }
        }
        let size = catalog
            .album_key(i)
            .and_then(|k| album_size.get(k))
            .copied()
            .unwrap_or(1);
        let weight = (1.0 + (liking / 5.0).min(1.0)) / f64::from(1 + count(t)) / f64::from(size);
        scored.push((i, random.random().ln() / weight));
    }
    scored.sort_by(|a, b| b.1.total_cmp(&a.1));

    // Albums from the mix being replaced go last, so they only return when a
    // small library runs out of others.
    let old: HashSet<&str> = previous
        .iter()
        .filter_map(|r| refs.get(r).map(|t| t.id.as_str()))
        .collect();
    let stale: HashSet<&str> = (0..tracks.len())
        .filter(|&i| old.contains(tracks[i].id.as_str()))
        .filter_map(|i| catalog.album_key(i))
        .collect();
    let (seen, mut order): (Vec<usize>, Vec<usize>) = scored
        .into_iter()
        .map(|(i, _)| i)
        .partition(|&i| catalog.album_key(i).is_some_and(|k| stale.contains(k)));
    order.extend(seen);
    catalog.ids(&pick_diverse(catalog, &order, MIX_SIZE))
}

/// A weekly list.
#[derive(Clone, Debug, PartialEq)]
pub struct Weekly {
    /// Ids of tracks that are in the library.
    pub ids: Vec<TrackId>,
    /// Set when the list was computed afresh and must be saved.
    pub cache: Option<WeeklyCache>,
}

/// The cached list of `today`'s week, or a new one. A cache with nothing that
/// still resolves is computed again, and so is any cache when `force` is set.
fn weekly(
    cached: &WeeklyCache,
    today: NaiveDate,
    force: bool,
    refs: &Refs,
    compute: impl FnOnce() -> Vec<TrackId>,
) -> Weekly {
    let week = iso_week_key(today);
    if !force && cached.week.as_deref() == Some(week.as_str()) {
        let ids: Vec<TrackId> = cached
            .refs()
            .iter()
            .filter_map(|r| refs.get(r).map(|t| t.id.clone()))
            .collect();
        if !ids.is_empty() {
            return Weekly { ids, cache: None };
        }
    }
    let ids = compute();
    let cache = WeeklyCache {
        week: Some(week),
        ids: ids.clone(),
        ..WeeklyCache::default()
    };
    Weekly {
        ids,
        cache: Some(cache),
    }
}

/// `refreshOnRepeat`. `today` is the local date of `now_ms`.
pub fn on_repeat(
    cached: &WeeklyCache,
    today: NaiveDate,
    now_ms: f64,
    history: &[Play],
    refs: &Refs,
) -> Weekly {
    weekly(cached, today, false, refs, || {
        compute_on_repeat(history, refs, now_ms)
    })
}

/// `refreshDiscover`. The Refresh button sets `force`.
pub fn discover(
    cached: &WeeklyCache,
    today: NaiveDate,
    force: bool,
    catalog: &Catalog,
    history: &[Play],
    refs: &Refs,
    random: &mut dyn Random,
) -> Weekly {
    weekly(cached, today, force, refs, || {
        discover_mix(catalog, history, refs, cached.refs(), random)
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use chrono::{Days, NaiveDate};

    use super::*;
    use crate::grouping::tests::{genre, library, track};
    use crate::recommend::tests::play;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).expect("date")
    }

    /// The original app's week formula, transcribed, to check every day against it.
    fn js_week(d: NaiveDate) -> String {
        let monday0 = |d: NaiveDate| i64::from(d.weekday().num_days_from_monday());
        let thursday = d
            .checked_add_signed(chrono::Duration::days(3 - monday0(d)))
            .expect("date");
        let jan4 = date(thursday.year(), 1, 4);
        let days = (thursday - jan4).num_days();
        let week = 1 + (((days - 3 + monday0(jan4)) as f64) / 7.0).round() as i64;
        format!("{}-W{week:02}", thursday.year())
    }

    #[test]
    fn iso_weeks_match_the_javascript_on_every_day() {
        let mut d = date(1999, 12, 20);
        while d < date(2045, 1, 10) {
            assert_eq!(iso_week_key(d), js_week(d), "{d}");
            d = d.checked_add_days(Days::new(1)).expect("date");
        }
    }

    #[test]
    fn iso_week_edges() {
        assert_eq!(iso_week_key(date(2020, 12, 31)), "2020-W53");
        assert_eq!(iso_week_key(date(2021, 1, 3)), "2020-W53");
        assert_eq!(iso_week_key(date(2021, 1, 4)), "2021-W01");
        assert_eq!(iso_week_key(date(2024, 12, 29)), "2024-W52");
    }

    const NOW: f64 = 1_800_000_000_000.0;

    fn with_refs<R>(catalog: &Catalog, f: impl FnOnce(&Refs) -> R) -> R {
        let aliases = BTreeMap::new();
        f(&Refs {
            library: catalog.library(),
            path_aliases: &aliases,
        })
    }

    fn catalog(n: usize) -> Catalog {
        let tracks = (0..n)
            .map(|i| track(&format!("t{i}"), "x", &format!("a{i}"), &format!("l{i}")))
            .collect();
        Catalog::new(library(tracks), &[])
    }

    fn plays(id: &str, n: usize, t: f64) -> Vec<Play> {
        (0..n).map(|_| play(id, t)).collect()
    }

    #[test]
    fn on_repeat_needs_two_recent_plays() {
        let c = catalog(40);
        let month = 30.0 * DAY_MS;
        let mut history = plays("t1", 2, NOW - month);
        history.extend(plays("t2", 3, NOW));
        history.extend(plays("t3", 1, NOW));
        history.extend(plays("t4", 5, NOW - month - 1.0));
        history.extend(plays("gone", 9, NOW));
        history.extend(plays("t5", 2, NOW));
        with_refs(&c, |refs| {
            assert_eq!(compute_on_repeat(&history, refs, NOW), ["t2", "t1", "t5"]);
        });
        let many: Vec<Play> = (0..40)
            .flat_map(|i| plays(&format!("t{i}"), 2, NOW))
            .collect();
        with_refs(&c, |refs| {
            assert_eq!(compute_on_repeat(&many, refs, NOW).len(), 30);
        });
    }

    #[test]
    fn weekly_cache() {
        let c = catalog(3);
        let today = date(2027, 1, 3);
        let history = plays("t1", 2, NOW);
        with_refs(&c, |refs| {
            let fresh = on_repeat(&WeeklyCache::default(), today, NOW, &history, refs);
            assert_eq!(fresh.ids, ["t1"]);
            let saved = fresh.cache.expect("must be saved");
            assert_eq!(saved.week.as_deref(), Some("2026-W53"));

            // Same week: kept even though the history now says otherwise.
            let kept = on_repeat(&saved, today, NOW, &[], refs);
            assert_eq!((kept.ids, kept.cache), (vec!["t1".to_string()], None));
            // Next week: recomputed.
            let next = on_repeat(&saved, date(2027, 1, 4), NOW, &[], refs);
            assert!(next.ids.is_empty() && next.cache.is_some());

            // Old path-keyed caches resolve; an unresolvable one is recomputed.
            let mut old = WeeklyCache {
                week: Some("2026-W53".into()),
                paths: vec!["/m/t2.flac".into()],
                ..WeeklyCache::default()
            };
            assert_eq!(on_repeat(&old, today, NOW, &history, refs).ids, ["t2"]);
            old.paths = vec!["/gone".into()];
            assert_eq!(on_repeat(&old, today, NOW, &history, refs).ids, ["t1"]);

            let forced = discover(&saved, today, true, &c, &history, refs, &mut || 0.0);
            assert!(forced.cache.is_some());
        });
    }

    #[test]
    fn discover_without_history_is_thirty_distinct_random_tracks() {
        let c = catalog(50);
        let mut x = 0.0_f64;
        let mut random = move || {
            x = (x + 0.37) % 1.0;
            x
        };
        with_refs(&c, |refs| {
            let ids = discover_mix(&c, &[], refs, &[], &mut random);
            assert_eq!(ids.len(), 30);
            assert_eq!(ids.iter().collect::<HashSet<_>>().len(), 30);
        });
        let small = catalog(4);
        with_refs(&small, |refs| {
            assert_eq!(discover_mix(&small, &[], refs, &[], &mut || 0.0).len(), 4);
        });
    }

    #[test]
    fn discover_draws_from_the_less_played_half() {
        // t0..t2 played twice, t3..t6 not: the median is 0.
        let c = catalog(7);
        let history: Vec<Play> = (0..3)
            .flat_map(|i| plays(&format!("t{i}"), 2, NOW))
            .collect();
        with_refs(&c, |refs| {
            let ids = discover_mix(&c, &history, refs, &[], &mut || 0.0);
            assert_eq!(ids, ["t3", "t4", "t5", "t6"]);
        });
    }

    /// A small deterministic generator in `(0, 1)`.
    fn seeded(mut x: u64) -> impl FnMut() -> f64 {
        move || {
            x = x
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((x >> 33) as f64 + 0.5) / (1_u64 << 31) as f64
        }
    }

    #[test]
    fn discover_leans_toward_taste_and_away_from_plays() {
        // Play counts 0, 0, 1, 1, 8: the median is 1, so once-played tracks are
        // eligible.
        let lib = library(vec![
            genre(track("fav", "1", "Ann", "a"), "pop"),
            track("plain", "2", "Cy", "c"),
            genre(track("genre", "3", "Bo", "b"), "pop"),
            track("artist", "4", "Ann", "d"),
            track("once", "5", "Di", "e"),
        ]);
        let c = Catalog::new(lib, &[]);
        let mut history = plays("fav", 8, NOW);
        history.extend(plays("once", 1, NOW));
        history.extend(plays("plain", 1, NOW));
        let mut random = seeded(7);
        let mut first: HashMap<String, u32> = HashMap::new();
        with_refs(&c, |refs| {
            for _ in 0..4000 {
                let ids = discover_mix(&c, &history, refs, &[], &mut random);
                assert_eq!(ids.len(), 4);
                *first.entry(ids[0].clone()).or_insert(0) += 1;
            }
        });
        // Weights: artist 1.6, genre 1.4, plain and once 1.1 / 2 = 0.55.
        assert!(first["artist"] > first["plain"] * 2, "{first:?}");
        assert!(first["genre"] > first["once"] * 2, "{first:?}");
        // But nothing is shut out.
        assert!(first["plain"] > 300 && first["once"] > 300, "{first:?}");
    }

    #[test]
    fn a_new_discover_mix_avoids_the_albums_of_the_last_one() {
        let history = plays("t0", 5, NOW);
        let mut random = seeded(3);
        let c = catalog(100);
        with_refs(&c, |refs| {
            let mut cache = WeeklyCache::default();
            let mut last: HashSet<TrackId> = HashSet::new();
            for _ in 0..20 {
                let today = date(2027, 1, 3);
                let mix = discover(&cache, today, true, &c, &history, refs, &mut random);
                let ids: HashSet<TrackId> = mix.ids.into_iter().collect();
                assert_eq!(ids.len(), 30);
                assert!(ids.is_disjoint(&last));
                last = ids;
                cache = mix.cache.expect("must be saved");
            }
        });
        // Too few other albums: the old ones fill the rest.
        let c = catalog(41);
        with_refs(&c, |refs| {
            let old = discover_mix(&c, &history, refs, &[], &mut random);
            let new = discover_mix(&c, &history, refs, &old, &mut random);
            assert_eq!(new.len(), 30);
            assert_eq!(new.iter().filter(|id| !old.contains(id)).count(), 10);
        });
    }

    #[test]
    fn discover_gives_long_and_short_albums_the_same_chance() {
        let mut tracks: Vec<_> = (0..20)
            .map(|i| track(&format!("long{i}"), "x", "L", "long"))
            .collect();
        tracks.push(track("short", "x", "S", "short"));
        tracks.push(track("played", "x", "P", "played"));
        let c = Catalog::new(library(tracks), &[]);
        let history = plays("played", 1, NOW);
        let mut random = seeded(11);
        with_refs(&c, |refs| {
            let first = (0..2000)
                .filter(|_| discover_mix(&c, &history, refs, &[], &mut random)[0] == "short")
                .count();
            assert!((850..1150).contains(&first), "{first}");
        });
    }

    #[test]
    fn pick_diverse_caps_then_relaxes() {
        let lib = library(vec![
            track("a1", "1", "A", "x"),
            track("a2", "2", "A", "x"),
            track("a3", "3", "A", "x"),
            track("b1", "4", "B", "y"),
            track("b2", "5", "B", "y"),
        ]);
        let c = Catalog::new(lib, &[]);
        let all = [0, 1, 2, 3, 4];
        let ids = |limit| c.ids(&pick_diverse(&c, &all, limit));
        assert_eq!(ids(2), ["a1", "b1"]);
        assert_eq!(ids(4), ["a1", "b1", "a2", "b2"]);
        assert_eq!(ids(30), ["a1", "b1", "a2", "b2", "a3"]);
    }
}

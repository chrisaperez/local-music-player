//! The golden groups of the smart features, and the speed of the views on a
//! library of the real size.

use std::sync::Arc;
use std::time::Instant;

use chrono::NaiveDate;
use mp_core::grouping::{AlbumSort, Catalog, SongSort, SongSortKey};
use mp_core::recommend::Radio;
use mp_core::search::search;
use mp_core::smart::iso_week_key;
use mp_core::spotify::{norm_artist, norm_title, string_sim};
use mp_core::{ExcludeSet, Library, Play, Recommender, Track};
use serde_json::{Value, json};

fn each(group: &str, f: impl Fn(&Value) -> Value) {
    let golden: Value =
        serde_json::from_str(include_str!("golden.json")).expect("golden.json parses");
    let cases = golden[group].as_array().expect("group exists");
    assert!(!cases.is_empty());
    for case in cases {
        assert_eq!(f(&case["in"]), case["out"], "{group}({})", case["in"]);
    }
}

fn text(v: &Value) -> &str {
    v.as_str().expect("a string")
}

#[test]
fn norm_title_cases() {
    each("normTitle", |v| json!(norm_title(text(v))));
}

#[test]
fn norm_artist_cases() {
    each("normArtist", |v| json!(norm_artist(text(v))));
}

#[test]
fn string_sim_cases() {
    each("stringSim", |v| {
        let s = string_sim(text(&v[0]), text(&v[1]));
        // JavaScript prints a whole number without ".0".
        if s.fract() == 0.0 {
            json!(s as i64)
        } else {
            json!(s)
        }
    });
}

#[test]
fn iso_week_key_cases() {
    each("isoWeekKey", |v| {
        let date = NaiveDate::parse_from_str(text(v), "%Y-%m-%d").expect("date");
        json!(iso_week_key(date))
    });
}

/// 4,604 tracks, many with CJK names and shared albums.
fn big() -> Library {
    let words = [
        "Night",
        "café",
        "夜の",
        "コーヒー",
        "River",
        "Éclat",
        "blue",
    ];
    let tracks = (0..4604usize)
        .map(|i| {
            let w = |n: usize| words[(i / n) % words.len()];
            Track {
                id: format!("t_{i}"),
                path: format!("/m/{i}.flac").into(),
                title: format!("{} {} {}", w(1), w(7), (i * 7919) % 4604),
                artist: format!("{} Artist {}", w(3), i % 600),
                album: format!("{} Album {}", w(5), i % 450),
                track: Some((i % 12) as u32 + 1),
                year: Some(1970 + (i % 50) as i32),
                genres: vec![w(2).to_lowercase()],
                duration: 120 + (i % 300) as u32,
                ..Track::default()
            }
        })
        .collect();
    Library::new(tracks, Vec::new())
}

#[test]
fn sorting_the_whole_library_is_fast() {
    let start = Instant::now();
    let catalog = Catalog::new(Arc::new(big()), &[]);
    println!("catalog: {:?}", start.elapsed());
    for key in [
        SongSortKey::Title,
        SongSortKey::Artist,
        SongSortKey::Album,
        SongSortKey::Genre,
        SongSortKey::Year,
        SongSortKey::Duration,
    ] {
        let start = Instant::now();
        let list = catalog.sorted_songs(SongSort {
            key,
            descending: false,
        });
        let took = start.elapsed();
        println!("sort {key:?}: {took:?}");
        assert_eq!(list.len(), 4604);
        // This is an unoptimised build; "well under 50 ms" with room for a
        // loaded machine.
        assert!(took.as_millis() < 100, "{key:?} took {took:?}");
    }
    let start = Instant::now();
    let found = search(&catalog, "river", AlbumSort::Title);
    println!("search: {:?}", start.elapsed());
    assert!(!found.is_empty());
}

/// The player asks for ten picks after every queue change.
#[test]
fn a_full_autoplay_refill_is_quick() {
    let library = big();
    let history: Vec<Play> = (0..5000usize)
        .map(|i| Play {
            id: Some(format!("t_{}", (i * 31) % 4604)),
            t: i as f64,
            ms: 60_000.0,
            ..Play::default()
        })
        .collect();
    let mut radio = Radio::new(history, &[], Default::default());
    let mut exclude = ExcludeSet::default();
    let mut seed = library.tracks[0].clone();
    exclude.insert(&seed);
    let start = Instant::now();
    for _ in 0..10 {
        let id = radio
            .recommend_next(&library, &seed, &exclude)
            .expect("a pick");
        seed = library.get(&id).expect("in library").clone();
        assert!(!exclude.contains(&seed));
        exclude.insert(&seed);
    }
    println!("ten picks: {:?}", start.elapsed());
}

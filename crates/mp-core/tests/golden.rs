//! Checks the port against what the JavaScript printed
//! (`tests/golden.json`). The volume groups are tested in
//! `volume.rs`; normTitle, normArtist, stringSim and isoWeekKey in `smart.rs`.

use mp_core::Track;
use mp_core::metadata::*;
use serde_json::{Value, json};

fn golden() -> Value {
    serde_json::from_str(include_str!("golden.json")).expect("golden.json parses")
}

fn text(v: &Value) -> &str {
    v.as_str().expect("a string")
}

fn each(group: &str, f: impl Fn(&str) -> Value) {
    let g = golden();
    let cases = g[group].as_array().expect("group exists");
    assert!(!cases.is_empty());
    for case in cases {
        let input = text(&case["in"]);
        assert_eq!(f(input), case["out"], "{group}({input:?})");
    }
}

fn track(v: &Value) -> Track {
    Track {
        path: text(&v["path"]).into(),
        title: text(&v["title"]).into(),
        artist: text(&v["artist"]).into(),
        album: text(&v["album"]).into(),
        duration: v["duration"].as_u64().expect("seconds") as u32,
        size: v["size"].as_u64().expect("bytes"),
        ..Track::default()
    }
}

fn tracks(v: &Value) -> Vec<Track> {
    v.as_array().expect("tracks").iter().map(track).collect()
}

#[test]
fn norm_name_cases() {
    each("normName", |s| json!(norm_name(s)));
}

#[test]
fn genre_cases() {
    each("parseGenres", |s| json!(parse_genres(s)));
    each("displayGenre", |s| json!(display_genre(s)));
}

#[test]
fn artist_cases() {
    each("primaryArtistName", |s| json!(primary_artist_name(s)));
    each("splitArtistCredits", |s| json!(split_artist_credits(s)));
    let resolver = ArtistResolver::default();
    each("resolveArtist", |s| json!(resolver.resolve(s)));
}

#[test]
fn file_name_cases() {
    each("cleanTitleFromFilename", |s| {
        json!(clean_title_from_filename(s))
    });
    each("leadingTrackNo", |s| json!(leading_track_no(s)));
}

#[test]
fn duplicate_cases() {
    let g = golden();
    let found = find_duplicates(
        &tracks(&g["findDuplicates"]["in"]),
        &ArtistResolver::default(),
    );
    let out: Vec<Value> = found
        .iter()
        .map(|d| {
            json!({"path": d.path, "size": d.size, "linkedTo": d.linked_to,
                   "title": d.title, "artist": d.artist})
        })
        .collect();
    assert!(!out.is_empty());
    assert_eq!(json!(out), g["findDuplicates"]["out"]);
}

#[test]
fn match_moved_cases() {
    let g = golden();
    let case = &g["matchMoved"];
    let unlinked: Vec<Unlinked> = case["unlinked"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|e| Unlinked {
            id: text(&e["id"]).into(),
            path: text(&e["path"]).into(),
            fp: serde_json::from_value(e["fp"].clone()).expect("fingerprint"),
            last_seen: e["lastSeen"].as_f64().expect("time"),
        })
        .collect();
    let new = tracks(&case["newTracks"]);
    let refs: Vec<&Track> = new.iter().collect();
    let pairs: Vec<Value> = match_moved(&unlinked, &refs, &ArtistResolver::default())
        .iter()
        .map(|m| json!({"id": m.id, "path": m.path}))
        .collect();
    assert!(!pairs.is_empty());
    assert_eq!(json!(pairs), case["out"]);
}

/// The fingerprints in the matchMoved input are themselves JavaScript output.
#[test]
fn fingerprint_cases() {
    let g = golden();
    // The recording built `unlinked[i]` from `findDuplicates.in[i]`.
    let library = tracks(&g["findDuplicates"]["in"]);
    let unlinked = g["matchMoved"]["unlinked"].as_array().expect("entries");
    assert_eq!(library.len(), unlinked.len());
    for (t, e) in library.iter().zip(unlinked) {
        let want: Fingerprint = serde_json::from_value(e["fp"].clone()).expect("fingerprint");
        assert_eq!(track_fingerprint(t, &ArtistResolver::default()), want);
    }
}

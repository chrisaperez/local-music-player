//! Genre, artist, duplicate and re-linking rules.

use std::path::Path;
use std::path::PathBuf;

use mp_core::Track;
use mp_core::metadata::*;

fn track(path: &str, title: &str, artist: &str, album: &str, duration: u32) -> Track {
    Track {
        path: path.into(),
        title: title.into(),
        artist: artist.into(),
        album: album.into(),
        duration,
        ..Track::default()
    }
}

#[test]
fn case_blind_multi_genre_split() {
    assert_eq!(parse_genres("R&B, Pop, rock"), ["r&b", "pop", "rock"]);
    assert_eq!(
        parse_genres("R&B, Pop, Jazz, rock, ROCK, Pop"),
        ["r&b", "pop", "jazz", "rock"]
    );
    assert_eq!(
        parse_genres("Rhythm and Blues; HIP HOP"),
        ["r&b", "hip-hop"]
    );
    assert_eq!(parse_genres("  Rock ,"), ["rock"]);
    assert!(parse_genres("").is_empty());
    assert_eq!(canonical_genre("Rhythm & Blues"), "r&b");
    assert_eq!(display_genre("hip hop"), "Hip-Hop");
    assert_eq!(display_genre("r&b"), "R&B");
}

#[test]
fn artist_alias_and_romanization() {
    let r = ArtistResolver::default();
    assert_eq!(r.resolve("Minako Yoshida"), r.resolve("吉田 美奈子"));
    assert_eq!(r.resolve("minako  yoshida"), r.resolve("吉田美奈子"));
    assert_ne!(r.resolve("Minako Yoshida"), r.resolve("Tatsuro Yamashita"));
    let r = ArtistResolver::new(&[vec!["CHVRCHES".into(), "Churches".into()]]);
    assert_eq!(r.resolve("churches"), r.resolve("CHVRCHES"));

    assert_eq!(primary_artist_name("Artist A, Artist B"), "Artist A");
    assert_eq!(primary_artist_name("Artist A feat. Artist B"), "Artist A");
    assert_eq!(primary_artist_name("Artist A ft. Artist B"), "Artist A");
    assert_eq!(
        primary_artist_name("Simon & Garfunkel"),
        "Simon & Garfunkel"
    );
    assert_eq!(primary_artist_name("AC/DC"), "AC/DC");
}

#[test]
fn duplicate_detection() {
    let sized = |path: &str, size, title: &str, artist: &str, duration| Track {
        size,
        ..track(path, title, artist, "", duration)
    };
    let dups = find_duplicates(
        &[
            sized("/dir1/song.mp3", 5 << 20, "Stay", "Artist A", 180),
            sized("/dir2/song_duplicate.mp3", 4 << 20, "Stay", "Artist A", 181),
            sized("/dir3/other.mp3", 1 << 20, "Other Song", "Artist B", 200),
            sized("/dir4/stay_live.mp3", 2 << 20, "Stay", "Artist A", 245),
        ],
        &ArtistResolver::default(),
    );
    assert_eq!(dups.len(), 1);
    assert_eq!(dups[0].path, PathBuf::from("/dir2/song_duplicate.mp3"));
    assert_eq!(dups[0].linked_to, PathBuf::from("/dir1/song.mp3"));
    let paths = duplicate_paths(&dups);
    assert!(paths.contains(&PathBuf::from("/dir2/song_duplicate.mp3")));
    assert!(!paths.contains(&PathBuf::from("/dir1/song.mp3")));
    assert!(!paths.contains(&PathBuf::from("/dir4/stay_live.mp3")));

    let alias = find_duplicates(
        &[
            sized(
                "/a/tobira.flac",
                9000,
                "Tobira no Fuyu",
                "Minako Yoshida",
                300,
            ),
            sized("/b/tobira.mp3", 3000, "Tobira No Fuyu", "吉田美奈子", 301),
        ],
        &ArtistResolver::default(),
    );
    assert_eq!(alias.len(), 1);
    assert_eq!(alias[0].linked_to, PathBuf::from("/a/tobira.flac"));
}

#[test]
fn file_name_titles_and_numbers() {
    for (file, title) in [
        ("/x/01 - Song.flac", "Song"),
        ("/x/01. Song Title.mp3", "Song Title"),
        ("/x/3) Tune.mp3", "Tune"),
        ("/x/No Prefix Here.m4a", "No Prefix Here"),
        ("/x/07.ogg", "07"),
    ] {
        assert_eq!(clean_title_from_filename(file), title, "{file}");
    }
    assert_eq!(leading_track_no("/x/01 - Song.flac"), Some(1));
    assert_eq!(leading_track_no("/x/12. Song.mp3"), Some(12));
    assert_eq!(leading_track_no("/x/No Prefix Here.m4a"), None);
}

fn fp(t: &Track) -> Fingerprint {
    track_fingerprint(t, &ArtistResolver::default())
}

#[test]
fn fingerprints() {
    let a = fp(&track(
        "/old/01 x.flac",
        "Stay",
        "Artist A",
        "Album One",
        180,
    ));
    let b = fp(&track(
        "/new/dir/01 x.flac",
        "stay",
        "Artist A",
        "Album One",
        181,
    ));
    assert_eq!((a.t, a.a, a.al), (b.t, b.a, b.al));
    let j1 = fp(&track("", "Tobira", "Minako Yoshida", "Flapper", 300));
    let j2 = fp(&track("", "Tobira", "吉田美奈子", "Flapper", 300));
    assert_eq!(j1.a, j2.a);
    let one = fp(&track("", "Stay", "A", "Album One", 180));
    let best = fp(&track("", "Stay", "A", "Best Of", 180));
    assert_ne!(one.al, best.al);
}

fn gone(id: &str, path: &str, like: &Track, last_seen: f64) -> Unlinked {
    Unlinked {
        id: id.into(),
        path: path.into(),
        fp: fp(like),
        last_seen,
    }
}

fn moved(unlinked: &[Unlinked], new: &[Track]) -> Vec<Moved> {
    let refs: Vec<&Track> = new.iter().collect();
    match_moved(unlinked, &refs, &ArtistResolver::default())
}

fn at(path: &str, like: &Track) -> Track {
    Track {
        path: path.into(),
        ..like.clone()
    }
}

#[test]
fn folder_rename_relinks_everything() {
    let a = track("", "Song One", "Artist A", "Album One", 200);
    let b = track("", "Song Two", "Artist A", "Album One", 210);
    let pairs = moved(
        &[
            gone("t_1", "/m/Album One/01 Song One.flac", &a, 0.0),
            gone("t_2", "/m/Album One/02 Song Two.flac", &b, 0.0),
        ],
        &[
            at("/m/Album One - Artist A (1999)/01 Song One.flac", &a),
            at("/m/Album One - Artist A (1999)/02 Song Two.flac", &b),
        ],
    );
    assert_eq!(pairs.len(), 2);
    for (id, name) in [("t_1", "01 Song One.flac"), ("t_2", "02 Song Two.flac")] {
        let pair = pairs.iter().find(|p| p.id == id).expect("linked");
        assert_eq!(
            pair.path,
            PathBuf::from("/m/Album One - Artist A (1999)").join(name)
        );
    }
}

#[test]
fn albums_do_not_cross_link() {
    let stay = track("", "Stay", "A", "Album One", 180);
    let best = track("", "Stay", "A", "Best Of", 180);
    let old = [gone("t_1", "/m/x/s.flac", &stay, 0.0)];
    assert_eq!(moved(&old, &[at("/m/y/s.flac", &best)]).len(), 1);
    assert!(moved(&old, &[at("/m/y/other-name.flac", &best)]).is_empty());
}

#[test]
fn twins_are_each_used_once() {
    // Oldest `lastSeen` picks first and takes the smaller path, as in matchMoved.
    let twin = track("", "Twin", "A", "Al", 100);
    let found = [
        at("/m/b2/01 Twin.flac", &twin),
        at("/m/a2/01 Twin.flac", &twin),
    ];
    let pairing = |seen_1: f64, seen_2: f64| {
        let pairs = moved(
            &[
                gone("t_1", "/m/a/01 Twin.flac", &twin, seen_1),
                gone("t_2", "/m/b/01 Twin.flac", &twin, seen_2),
            ],
            &found,
        );
        let mut out: Vec<String> = pairs
            .iter()
            .map(|p| format!("{} {}", p.id, Path::new(&p.path).display()))
            .collect();
        out.sort();
        out
    };
    assert_eq!(
        pairing(1.0, 2.0),
        ["t_1 /m/a2/01 Twin.flac", "t_2 /m/b2/01 Twin.flac"]
    );
    assert_eq!(
        pairing(2.0, 1.0),
        ["t_1 /m/b2/01 Twin.flac", "t_2 /m/a2/01 Twin.flac"]
    );
}

#[test]
fn duration_drift_and_strangers() {
    let s = track("", "S", "A", "Al", 200);
    let old = [gone("t_1", "/m/a/s.flac", &s, 0.0)];
    let with = |duration| Track {
        duration,
        ..at("/m/b/s.flac", &s)
    };
    assert_eq!(moved(&old, &[with(202)]).len(), 1);
    assert!(moved(&old, &[with(260)]).is_empty());
    let new = track("/m/b/n.flac", "New", "B", "Other", 120);
    assert!(moved(&old, &[new]).is_empty());
}

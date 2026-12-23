//! Store files: round trips with unknown fields, corrupt files, migration,
//! healing, ghosts and the Electron import. Everything runs in temp folders.

use std::fs;
use std::path::{Path, PathBuf};

use mp_core::ids::{assign, mint_id};
use mp_core::metadata::ArtistResolver;
use mp_core::migrate::{Healed, PathResolver, after_scan, import_electron_data};
use mp_core::store::{Ghost, PlRef, Playlist, Refs, Settings, Store, Theme};
use mp_core::{Library, Play, PlaySink, Repeat, Track};
use serde_json::{Value, json};
use tempfile::TempDir;

fn store() -> (TempDir, Store) {
    let tmp = TempDir::new().expect("temp dir");
    let store = Store::open(tmp.path().join("data")).expect("opens");
    (tmp, store)
}

fn put(dir: &Path, file: &str, v: &Value) {
    fs::write(dir.join(file), v.to_string()).expect("writes");
}

fn get(dir: &Path, file: &str) -> Value {
    serde_json::from_slice(&fs::read(dir.join(file)).expect("reads")).expect("parses")
}

fn track(id: &str, path: &str, title: &str) -> Track {
    Track {
        id: id.into(),
        path: path.into(),
        title: title.into(),
        artist: "Ann".into(),
        album_artist: "Ann".into(),
        album: "X".into(),
        duration: 100,
        ..Track::default()
    }
}

// ---- unknown fields -------------------------------------------------------

#[test]
fn settings_round_trip_keeps_unknown_fields() {
    let (_tmp, store) = store();
    let original = json!({
        "theme": "dark", "accent": "teal", "libraryRoot": "/m", "volume": 0.5,
        "shuffle": true, "repeat": "one", "autoplay": false,
        "onRepeat": {"week": "2026-W50", "paths": ["/m/a"], "w": 1},
        "discover": {"week": null, "ids": ["t_a"]},
        "importedPaths": ["/x"], "samplesInstalled": true,
        "favorites": ["/m/a"], "favoriteIds": ["t_a"], "idsMigrated": true,
        "normalization": true, "artistAliases": [["A", "B"]],
        "pathAliases": {"/old": "/new"}, "future": {"deep": [1, 2]}
    });
    put(&store.dir, "settings.json", &original);
    let s = store.load_settings().expect("loads");
    assert_eq!(s.theme, Theme::Dark);
    assert_eq!(s.repeat, Repeat::One);
    assert_eq!(s.on_repeat.refs(), ["/m/a"]);
    assert_eq!(s.discover.refs(), ["t_a"]);
    store.save_settings(&s).expect("saves");
    let mut saved = get(&store.dir, "settings.json");
    // `ids` is always written for a weekly cache.
    assert_eq!(saved["onRepeat"]["ids"], json!([]));
    saved["onRepeat"]
        .as_object_mut()
        .expect("object")
        .remove("ids");
    assert_eq!(saved, original);
}

#[test]
fn settings_defaults_and_wrong_types() {
    let (_tmp, store) = store();
    assert_eq!(store.load_settings().expect("loads"), Settings::default());
    put(
        &store.dir,
        "settings.json",
        &json!({"autoplay": "yes", "volume": null, "favoriteIds": ["t_a", null]}),
    );
    let s = store.load_settings().expect("loads");
    assert!(s.autoplay);
    assert_eq!(s.volume, 1.0);
    assert_eq!(s.favorite_ids, ["t_a"]);
}

#[test]
fn playlists_round_trip_keeps_unknown_fields() {
    let (_tmp, store) = store();
    let original = json!({"version": 2, "top": true, "playlists": [
        {"id": "pl_1", "name": "n", "description": "d", "createdAt": 5.0, "lastPlayed": 6.0,
         "ids": ["t_a", {"legacyPath": "/gone", "why": 1}, null], "paths": ["/m/a", "/gone"],
         "coverPath": "/c.jpg", "mine": "x"},
        {"id": "pl_missing_1", "name": "Missing Songs", "description": "", "createdAt": 1.0,
         "paths": [], "kind": "missing",
         "missing": [{"id": "ms_1", "title": "T", "artist": "A", "album": "",
                      "suggestions": ["/m/a"], "score": 2}]},
        {"id": "pl_v1", "name": "old", "description": "", "createdAt": 0.0, "paths": ["/m/a"]}
    ]});
    put(&store.dir, "playlists.json", &original);
    let library = Library::new(vec![track("t_a", "/m/a", "A")], vec![]);
    let settings = Settings::default();
    let mut lists = store.load_playlists().expect("loads");
    assert!(lists[1].is_missing_songs());
    assert!(lists[2].ids.is_none());
    store
        .save_playlists(&mut lists, &Refs::new(&library, &settings))
        .expect("saves");
    assert_eq!(get(&store.dir, "playlists.json"), original);
}

#[test]
fn history_round_trip_and_append() {
    let (_tmp, mut store) = store();
    put(
        &store.dir,
        "history.json",
        &json!({"version": 2, "top": 1, "plays": [{"p": "/m/a", "t": 1.0, "ms": 2.0, "x": [1]}]}),
    );
    let play = |id: Option<&str>, ms| Play {
        id: id.map(Into::into),
        p: None,
        t: 9.0,
        ms,
        extra: Default::default(),
    };
    assert!(!store.append_play(play(None, 5.0)).expect("no-op"));
    store.record_play(play(Some("t_a"), 30_000.4));
    assert!(store.append_play(play(Some("t_b"), -3.0)).expect("appends"));
    let v = get(&store.dir, "history.json");
    assert_eq!(v["top"], 1);
    assert_eq!(v["plays"][0]["x"], json!([1]));
    assert_eq!(v["plays"][1], json!({"id": "t_a", "t": 9.0, "ms": 30000.0}));
    assert_eq!(v["plays"][2]["ms"], 0.0);
    assert_eq!(store.load_history().expect("loads").len(), 3);
}

#[test]
fn concurrent_appends_lose_nothing() {
    let (_tmp, store) = store();
    std::thread::scope(|scope| {
        for t in 0..4 {
            let store = store.clone();
            scope.spawn(move || {
                for i in 0..10 {
                    let play = Play {
                        id: Some(format!("t_{t}_{i}")),
                        t: 1.0,
                        ..Play::default()
                    };
                    store.append_play(play).expect("appends");
                }
            });
        }
    });
    assert_eq!(store.load_history().expect("loads").len(), 40);
}

#[test]
fn ids_round_trip_keeps_unknown_fields_and_order() {
    let (_tmp, store) = store();
    fs::write(
        store.dir.join("track-ids.json"),
        r#"{"version":1,"top":2,"tracks":{
            "t_z":{"path":"/m/z","fp":{"t":"z","a":"ann","al":"x","d":100},"lastSeen":1,"n":3},
            "t_a":{"path":"/m/a","fp":{"t":"a","a":"ann","al":"x","d":100},"lastSeen":1}}}"#,
    )
    .expect("writes");
    let map = store.load_ids().expect("loads");
    let order: Vec<&str> = map.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(order, ["t_z", "t_a"]);
    let mut tracks = [track("", "/m/z", "Z")];
    store
        .assign_ids(&mut tracks, &ArtistResolver::default(), true)
        .expect("assigns");
    assert_eq!(tracks[0].id, "t_z");
    let v = get(&store.dir, "track-ids.json");
    assert_eq!(v["version"], 1);
    assert_eq!(v["top"], 2);
    assert_eq!(v["tracks"]["t_z"]["n"], 3);
    // A partial pass prunes nothing, however old.
    assert!(v["tracks"]["t_a"].is_object());
}

#[test]
fn ghosts_round_trip_keeps_unknown_fields() {
    let (_tmp, store) = store();
    let original = json!({"top": 1, "ghosts": [{"path": "/m/dup", "linkedTo": "/m/big",
        "addedAt": 5.0, "size": 7, "extra1": true,
        "tags": {"title": "T", "artist": null, "albumArtist": null, "album": "X", "track": 2,
                 "disc": null, "year": 1999, "genre": "Pop, rnb", "duration": 101.0,
                 "hasPicture": true, "artFp": "abcd1234", "extra2": 1}}]});
    put(&store.dir, "ghost-tracks.json", &original);
    let ghosts = store.load_ghosts().expect("loads");
    // Recording the same path again changes nothing.
    assert_eq!(store.record_ghosts(ghosts.clone()).expect("saves"), 1);
    assert_eq!(get(&store.dir, "ghost-tracks.json"), original);

    let t = ghosts[0].to_track("/m/big".into(), None);
    assert!(t.ghost);
    assert_eq!(t.artist, "Unknown Artist");
    assert_eq!(t.genres, ["pop", "r&b"]);
    assert_eq!(t.stream_path(), Path::new("/m/big"));
}

#[test]
fn ghosts_drop_when_restored_or_orphaned() {
    let (_tmp, store) = store();
    let ghost =
        |path: &str, linked: &str| Ghost::from_track(&track("t", path, "T"), linked.into(), None);
    store
        .record_ghosts(vec![
            ghost("/m/restored", "/m/big"),
            ghost("/m/orphan", "/m/deleted"),
            ghost("/m/follows", "/m/middle"),
        ])
        .expect("saves");
    let mut middle = track("t_m", "/m/middle", "T");
    middle.source_path = Some("/m/big".into());
    let scanned = [track("t_r", "/m/restored", "T"), middle];
    let live = store
        .live_ghosts(&scanned, |p| p != Path::new("/m/deleted"))
        .expect("resolves");
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].0.path, PathBuf::from("/m/follows"));
    assert_eq!(live[0].1, PathBuf::from("/m/big"));
    assert_eq!(store.load_ghosts().expect("loads").len(), 1);
}

// ---- corrupt files --------------------------------------------------------

#[test]
fn a_corrupt_file_is_set_aside_never_overwritten() {
    let (_tmp, store) = store();
    let library = Library::default();
    let settings = Settings::default();
    let kept = |file: &str, text: &str| {
        let corrupt = store.dir.join(format!("{file}.corrupt"));
        assert_eq!(fs::read_to_string(corrupt).expect("kept"), text, "{file}");
    };
    let bad = |file: &str, text: &str| fs::write(store.dir.join(file), text).expect("writes");

    bad("settings.json", "{oops");
    assert_eq!(store.load_settings().expect("defaults"), settings);
    kept("settings.json", "{oops");
    assert!(!store.dir.join("settings.json").exists());

    // Saving without loading first must not overwrite it either.
    bad("settings.json", "[1]");
    store.save_settings(&settings).expect("saves");
    let second = store.dir.join("settings.json.corrupt.2");
    assert_eq!(fs::read_to_string(second).expect("kept"), "[1]");
    kept("settings.json", "{oops");

    bad("playlists.json", r#"{"playlists":{"a":1}}"#);
    store
        .save_playlists(&mut [], &Refs::new(&library, &settings))
        .expect("saves");
    kept("playlists.json", r#"{"playlists":{"a":1}}"#);

    bad("history.json", "");
    store.record_ghosts(vec![]).expect("unrelated");
    let play = Play {
        id: Some("t_a".into()),
        ..Play::default()
    };
    store.append_play(play).expect("appends");
    kept("history.json", "");

    bad("track-ids.json", r#"{"version":9,"tracks":{}}"#);
    let mut tracks = [track("", "/m/a", "A")];
    store
        .assign_ids(&mut tracks, &ArtistResolver::default(), false)
        .expect("assigns");
    kept("track-ids.json", r#"{"version":9,"tracks":{}}"#);

    bad("ghost-tracks.json", "nope");
    assert!(store.load_ghosts().expect("empty").is_empty());
    kept("ghost-tracks.json", "nope");
}

#[test]
fn an_unreadable_file_is_an_error_and_is_left_alone() {
    let (_tmp, store) = store();
    // A folder where the file should be cannot be read.
    fs::create_dir(store.dir.join("history.json")).expect("mkdir");
    let play = Play {
        id: Some("t_a".into()),
        ..Play::default()
    };
    assert!(store.append_play(play).is_err());
    assert!(store.dir.join("history.json").is_dir());
}

// ---- ids ------------------------------------------------------------------

#[test]
fn minted_ids_have_the_javascript_shape() {
    let id = mint_id(1_700_000_000_000.0, &mut || 0.999_999);
    assert_eq!(id, "t_loyw3v28zzzzzz");
}

#[test]
fn ids_follow_moves_and_expire_after_a_year() {
    let resolver = ArtistResolver::default();
    let mut map = Default::default();
    let day = 86_400_000.0;
    let mut n = 0.0;
    let mut random = move || {
        n += 0.01;
        n % 1.0
    };
    let mut tracks = [track("", "/a/1.flac", "One"), track("", "/a/2.flac", "Two")];
    assign(&mut map, &mut tracks, &resolver, false, 0.0, &mut random);
    let (one, two) = (tracks[0].id.clone(), tracks[1].id.clone());

    let mut moved = [track("", "/b/1.flac", "One")];
    assign(&mut map, &mut moved, &resolver, false, day, &mut random);
    assert_eq!(moved[0].id, one);
    assert!(map.get(&two).is_some());
    assign(
        &mut map,
        &mut moved,
        &resolver,
        false,
        366.0 * day,
        &mut random,
    );
    assert!(map.get(&two).is_none());
}

// ---- migration and healing ------------------------------------------------

#[test]
fn migrates_once_then_heals() {
    let (_tmp, store) = store();
    put(
        &store.dir,
        "playlists.json",
        &json!({"playlists": [{"id": "pl_1", "name": "n",
            "paths": ["/m/a.flac", "/old/b.flac", "/m/later.flac"]}]}),
    );
    put(
        &store.dir,
        "history.json",
        &json!({"plays": [{"p": "/old/b.flac", "t": 1, "ms": 2}]}),
    );
    put(
        &store.dir,
        "settings.json",
        &json!({"favorites": ["/m/a.flac", "/m/later.flac"]}),
    );
    let mut tracks = vec![
        track("t_a", "/m/a.flac", "A"),
        track("t_b", "/new/b.flac", "B"),
    ];
    let healed = after_scan(&store, &tracks).expect("migrates");
    assert_eq!(
        healed,
        Healed {
            playlists: true,
            history: true,
            favorites: true
        }
    );
    assert!(store.load_settings().expect("loads").ids_migrated);
    for backup in ["playlists.pre-ids.bak.json", "history.pre-ids.bak.json"] {
        assert!(store.dir.join(backup).exists(), "{backup}");
    }
    let lists = store.load_playlists().expect("loads");
    assert_eq!(
        lists[0].ids.as_deref().expect("migrated"),
        [
            PlRef::Id("t_a".into()),
            PlRef::Id("t_b".into()),
            PlRef::legacy("/m/later.flac")
        ]
    );
    assert_eq!(
        store.load_history().expect("loads")[0].id.as_deref(),
        Some("t_b")
    );

    assert_eq!(
        after_scan(&store, &tracks).expect("heals"),
        Healed::default()
    );
    tracks.push(track("t_c", "/m/later.flac", "C"));
    let healed = after_scan(&store, &tracks).expect("heals");
    assert!(healed.playlists && healed.favorites && !healed.history);
    assert_eq!(
        store.load_settings().expect("loads").favorite_ids,
        ["t_a", "t_c"]
    );
}

#[test]
fn stale_paths_are_never_guessed() {
    let tracks = [
        track("t_1", "/a/song.flac", "Same"),
        track("t_2", "/b/song.flac", "Same"),
        track("t_3", "/c/x.flac", "Lone"),
    ];
    let r = PathResolver::new(&tracks);
    assert_eq!(r.resolve("/a/song.flac").as_deref(), Some("t_1"));
    assert_eq!(r.resolve("/z/song.flac"), None);
    assert_eq!(r.resolve("/z/03 - Lone.mp3").as_deref(), Some("t_3"));
}

// ---- playlists and favorites ----------------------------------------------

#[test]
fn playlist_edits_and_favorites() {
    let library = Library::new(
        vec![track("t_a", "/m/a", "A"), track("t_b", "/m/b", "B")],
        vec![],
    );
    let mut settings = Settings::default();
    settings
        .path_aliases
        .insert("/trashed".into(), "/m/b".into());
    let aliases = settings.clone();
    let refs = Refs::new(&library, &aliases);

    let mut pl = Playlist::new("", "", &["/m/a", "t_gone"], &refs, 1000.0, &mut || 0.0);
    assert_eq!(pl.id, "pl_rs0000");
    assert_eq!(pl.name, "New Playlist");
    assert_eq!(pl.add(&["t_a", "/trashed"], &refs), 1);
    assert_eq!(pl.unavailable(&refs), [PlRef::Id("t_gone".into())]);
    assert_eq!(pl.ref_index(1, &refs), Some(2));
    pl.remove(0, &refs);
    pl.refresh_paths(&refs);
    assert_eq!(pl.paths, ["/m/b"]);
    assert_eq!(pl.tracks(&refs).len(), 1);

    assert!(settings.toggle_favorite("t_b", &library));
    assert_eq!(settings.favorites, [PathBuf::from("/m/b")]);
    assert!(!settings.toggle_favorite("t_b", &library));
    assert!(settings.favorites.is_empty() && settings.favorite_ids.is_empty());

    settings.favorites = vec!["/m/a".into()];
    assert_eq!(settings.seed_favorites(&refs), ["t_a"]);
}

#[test]
fn a_new_cover_replaces_the_old() {
    let (tmp, store) = store();
    let source = tmp.path().join("pick.PNG");
    fs::write(&source, "img").expect("writes");
    let covers = store.dir.join("playlist-covers");
    fs::create_dir_all(&covers).expect("mkdir");
    fs::write(covers.join("pl_1-1.jpg"), "old").expect("writes");
    fs::write(covers.join("pl_2-1.jpg"), "other").expect("writes");
    let dest = store.save_playlist_cover("pl_1", &source).expect("copies");
    assert_eq!(dest.extension().and_then(|e| e.to_str()), Some("png"));
    assert_eq!(fs::read_dir(&covers).expect("lists").count(), 2);
    assert!(!covers.join("pl_1-1.jpg").exists());
    assert!(store.save_playlist_cover("../x", &source).is_err());
}

// ---- Electron import ------------------------------------------------------

fn listing(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).expect("lists").flatten() {
        if entry.path().is_dir() {
            out.extend(listing(&entry.path()));
        } else {
            out.push((entry.path(), fs::read(entry.path()).expect("reads")));
        }
    }
    out.sort();
    out
}

#[test]
fn imports_the_electron_folder_once_without_touching_it() {
    let tmp = TempDir::new().expect("temp dir");
    let old = tmp.path().join("Music Player");
    let new = tmp.path().join("Music Player Native");
    for dir in ["artcache", "playlist-covers"] {
        fs::create_dir_all(old.join(dir)).expect("mkdir");
    }
    fs::write(old.join("artcache/a.jpg"), "art").expect("writes");
    fs::write(old.join("playlist-covers/pl_1-5.jpg"), "cover").expect("writes");
    put(
        &old,
        "playlists.json",
        &json!({"version": 2, "playlists": [
            {"id": "pl_1", "keep": 1, "coverPath": old.join("playlist-covers/pl_1-5.jpg")},
            {"id": "pl_2", "coverPath": "/elsewhere/pic.jpg"}]}),
    );
    put(&old, "settings.json", &json!({"accent": "rose"}));
    put(&old, "library-cache.json", &json!({}));
    let before = listing(&old);

    assert!(import_electron_data(&old, &new).expect("imports"));
    assert_eq!(listing(&old), before);
    assert_eq!(
        fs::read(new.join("artcache/a.jpg")).expect("copied"),
        b"art"
    );
    assert!(!new.join("library-cache.json").exists());
    let lists = get(&new, "playlists.json");
    assert_eq!(
        lists["playlists"][0]["coverPath"],
        json!(new.join("playlist-covers/pl_1-5.jpg"))
    );
    assert_eq!(lists["playlists"][0]["keep"], 1);
    assert_eq!(lists["playlists"][1]["coverPath"], "/elsewhere/pic.jpg");

    // A second launch copies nothing, even where a file is now missing.
    fs::remove_file(new.join("playlists.json")).expect("removes");
    assert!(!import_electron_data(&old, &new).expect("skips"));
    assert!(!new.join("playlists.json").exists());

    // An interrupted copy is finished, without replacing what arrived.
    fs::write(new.join("settings.json"), "mine").expect("writes");
    fs::write(new.join("electron-import.pending"), "").expect("writes");
    assert!(import_electron_data(&old, &new).expect("resumes"));
    assert_eq!(fs::read(new.join("settings.json")).expect("kept"), b"mine");
    assert!(new.join("playlists.json").exists());
    assert!(!new.join("electron-import.pending").exists());
}

#[test]
fn import_refuses_to_write_inside_the_source() {
    let tmp = TempDir::new().expect("temp dir");
    let old = tmp.path().join("old");
    assert!(!import_electron_data(&old, &tmp.path().join("new")).expect("no source"));
    fs::create_dir_all(&old).expect("mkdir");
    put(&old, "settings.json", &json!({}));
    assert!(import_electron_data(&old, &old).is_err());
    assert!(import_electron_data(&old, &old.join("sub/native")).is_err());
    assert_eq!(listing(&old).len(), 1);
}

mod common;

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use mp_core::Library;
use mp_core::store::Store;
use mp_library::scan::{ScanOptions, ScanOutcome, import_paths, merge, scan};
use mp_library::{duplicates, index, thumbs};

fn run(options: &ScanOptions) -> (ScanOutcome, Vec<Arc<Library>>) {
    let mut partials = Vec::new();
    let outcome = scan(options, &mut |p| partials.push(p)).expect("scan");
    assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    (outcome, partials)
}

fn check_thumbs(data: &Path, library: &Library) {
    for t in &library.tracks {
        let art = t.art_path.as_deref().expect("art");
        for size in [thumbs::ROW_SIZE, thumbs::CARD_SIZE] {
            let thumb = thumbs::thumbnail_path(data, art, size);
            let image = image::open(&thumb).expect("thumbnail decodes");
            assert_eq!((image.width(), image.height()), (size, size));
        }
    }
}

#[test]
fn scans_the_demo_library() {
    let data = tempfile::tempdir().expect("temp");
    let options = ScanOptions::new(common::demo(), data.path().into());
    assert!(index::load(data.path()).is_none());
    let (first, partials) = run(&options);
    let lib = &first.library;
    assert_eq!((lib.len(), first.files, first.parsed), (48, 48, 48));
    assert!(partials.is_empty(), "fewer files than one batch");
    assert!(lib.duplicates.is_empty());

    let t = lib
        .tracks
        .iter()
        .find(|t| t.title == "Harbor Lights")
        .expect("first demo track");
    assert_eq!(t.artist, "The Quiet Harbors");
    assert_eq!(t.album_artist, "The Quiet Harbors");
    assert_eq!(t.album, "Paper Lanterns");
    assert_eq!((t.track, t.year), (Some(1), Some(2019)));
    assert_eq!(t.genres, ["indie pop", "dream pop"]);
    assert!(t.duration > 0 && t.size > 0 && t.added_at > 0.0);
    assert!(t.id.starts_with("t_"));
    let ids: HashSet<_> = lib.tracks.iter().map(|t| &t.id).collect();
    assert_eq!(ids.len(), 48);

    let arts: HashSet<_> = lib
        .tracks
        .iter()
        .filter_map(|t| t.art_path.clone())
        .collect();
    assert_eq!(arts.len(), 8, "one cover per album");
    assert!(
        arts.iter()
            .all(|a| a.starts_with(data.path().join("artcache")))
    );
    check_thumbs(data.path(), lib);

    let saved = index::load(data.path()).expect("index");
    assert_eq!(saved.tracks, lib.tracks);

    let (second, partials) = run(&options);
    assert_eq!(second.parsed, 0, "unchanged files are not parsed again");
    assert!(partials.is_empty());
    assert_eq!(second.library.tracks, lib.tracks);
}

#[test]
fn partial_results_have_final_ids() {
    let data = tempfile::tempdir().expect("temp");
    let music = tempfile::tempdir().expect("temp");
    for copy in ["a", "b", "c", "d"] {
        common::copy_tree(&common::demo(), &music.path().join(copy));
    }
    let options = ScanOptions::new(music.path().into(), data.path().into());
    let (first, partials) = run(&options);
    assert_eq!(first.library.len(), 192);
    let early = partials.first().expect("a partial result");
    assert!(!early.is_empty() && early.len() < 192);
    check_thumbs(data.path(), early);
    for t in &early.tracks {
        let full = first.library.get_by_path(&t.path).expect("kept");
        assert_eq!((&t.id, &t.art_path), (&full.id, &full.art_path));
    }
}

#[test]
fn a_moved_file_waits_for_the_full_pass_and_keeps_its_id() {
    let data = tempfile::tempdir().expect("temp");
    let music = tempfile::tempdir().expect("temp");
    for copy in ["a", "b", "c", "d"] {
        common::copy_tree(&common::demo(), &music.path().join(copy));
    }
    let options = ScanOptions::new(music.path().into(), data.path().into());
    let (first, _) = run(&options);
    // Lose the index, move a folder: a partial result must not mint new ids.
    fs::remove_file(data.path().join(index::INDEX_FILE)).expect("index");
    fs::rename(music.path().join("d"), music.path().join("0moved")).expect("move");
    let (second, partials) = run(&options);
    let before: HashSet<_> = first.library.tracks.iter().map(|t| &t.id).collect();
    for library in partials.iter().map(|p| p.as_ref()).chain([&second.library]) {
        assert!(library.tracks.iter().all(|t| before.contains(&t.id)));
    }
}

#[test]
fn duplicates_are_trashed_and_live_on_as_ghosts() {
    let data = tempfile::tempdir().expect("temp");
    let music = tempfile::tempdir().expect("temp");
    let bin = tempfile::tempdir().expect("temp");
    let big = music.path().join("Album/01 Song.flac");
    let small = music.path().join("Best Of/07. Song.mp3");
    fs::create_dir_all(big.parent().expect("parent")).expect("folder");
    fs::create_dir_all(small.parent().expect("parent")).expect("folder");
    common::tone(
        &big,
        2,
        &[("title", "Song"), ("artist", "A"), ("album", "Album")],
    );
    common::tone(
        &small,
        2,
        &[("title", "Song"), ("artist", "A"), ("album", "Best Of")],
    );
    let options = ScanOptions::new(music.path().into(), data.path().into());
    let (first, _) = run(&options);
    let lib = first.library;
    assert_eq!(lib.duplicates.len(), 1);
    assert_eq!(lib.duplicates[0].path, small);
    let dup = lib.get_by_path(&small).expect("still listed");
    assert_eq!(dup.source_path.as_deref(), Some(big.as_path()));
    let id = dup.id.clone();

    let move_away = |p: &Path| fs::rename(p, bin.path().join(p.file_name().expect("name")));
    // Nothing goes if the kept file is missing or the entry is stale.
    let mut stale = lib.duplicates.clone();
    stale[0].linked_to = music.path().join("gone.flac");
    let none = duplicates::trash_duplicates(data.path(), &stale, &move_away).expect("ran");
    assert!(none.is_empty() && small.is_file());
    stale[0] = lib.duplicates[0].clone();
    stale[0].size += 1;
    let none = duplicates::trash_duplicates(data.path(), &stale, &move_away).expect("ran");
    assert!(none.is_empty() && small.is_file());
    // A pair pointing at each other must not lose both files.
    let mut pair = lib.duplicates.clone();
    pair.push(mp_core::Duplicate {
        path: big.clone(),
        linked_to: small.clone(),
        size: fs::metadata(&big).expect("big").len(),
        ..Default::default()
    });
    let trashed = duplicates::trash_duplicates(data.path(), &pair, &move_away).expect("ran");
    assert_eq!(trashed, std::slice::from_ref(&small));
    assert!(big.is_file() && !small.exists());

    let (after, _) = run(&options);
    let ghost = after.library.get(&id).expect("same id");
    assert!(ghost.ghost);
    assert_eq!(ghost.stream_path(), big);
    assert_eq!((ghost.album.as_str(), ghost.track), ("Best Of", Some(7)));
    assert!(after.library.duplicates.is_empty());
    assert_eq!(after.library.len(), 2);

    // The ghost goes with its kept file.
    fs::remove_file(&big).expect("remove");
    let (gone, _) = run(&options);
    assert!(gone.library.is_empty());
    assert!(
        Store::open(data.path().into())
            .expect("store")
            .load_ghosts()
            .expect("ghosts")
            .is_empty()
    );
}

/// Records that must never cost the only copy of a file.
#[test]
fn trash_refuses_one_file_under_two_names() {
    let data = tempfile::tempdir().expect("temp");
    let music = tempfile::tempdir().expect("temp");
    let path = |name: &str| music.path().join(name);
    let record = |copy: &str, kept: &str| mp_core::Duplicate {
        path: path(copy),
        linked_to: path(kept),
        size: 4,
        ..Default::default()
    };
    fs::write(path("Song.mp3"), "song").expect("write");
    fs::write(path("other.mp3"), "song").expect("write");
    fs::hard_link(path("Song.mp3"), path("link.mp3")).expect("link");
    std::os::unix::fs::symlink(path("Song.mp3"), path("soft.mp3")).expect("link");
    fs::create_dir(path("folder.mp3")).expect("folder");
    for (why, records) in [
        ("a hard link", record("link.mp3", "Song.mp3")),
        ("another spelling", record("song.mp3", "Song.mp3")),
        ("itself", record("Song.mp3", "Song.mp3")),
        ("kept is a link", record("other.mp3", "soft.mp3")),
        ("kept is a folder", record("other.mp3", "folder.mp3")),
    ] {
        let trashed = duplicates::trash_duplicates(data.path(), &[records], &|p| {
            panic!("{why}: would trash {}", p.display())
        })
        .expect("ran");
        assert!(trashed.is_empty(), "{why}");
    }
}

#[test]
fn imports_outside_files_without_forgetting_the_library() {
    let data = tempfile::tempdir().expect("temp");
    let music = tempfile::tempdir().expect("temp");
    let outside = tempfile::tempdir().expect("temp");
    common::tone(&music.path().join("01 In.flac"), 1, &[]);
    common::tone(&outside.path().join("02 - Dropped Tune.mp3"), 1, &[]);
    fs::write(outside.path().join("notes.txt"), "x").expect("write");
    fs::write(outside.path().join("broken.flac"), "not audio").expect("write");
    let mut options = ScanOptions::new(music.path().into(), data.path().into());
    let (first, _) = run(&options);

    let dropped = vec![outside.path().to_path_buf()];
    let imported = import_paths(&options, &dropped).expect("import");
    assert_eq!(imported.len(), 2);
    let tune = imported
        .iter()
        .find(|t| t.title == "Dropped Tune")
        .expect("named by file");
    assert_eq!(
        (tune.track, tune.artist.as_str()),
        (Some(2), "Unknown Artist")
    );
    assert!(
        imported
            .iter()
            .any(|t| t.title == "broken" && t.duration == 0)
    );
    let merged = merge(&first.library, &imported);
    assert_eq!(merged.len(), 3);
    assert_eq!(merge(&merged, &imported).len(), 3);

    options.imported_paths = dropped;
    let (second, _) = run(&options);
    assert_eq!(second.library.len(), 3);
    for t in &merged.tracks {
        assert_eq!(
            second.library.get_by_path(&t.path).map(|x| &x.id),
            Some(&t.id)
        );
    }
}

#[test]
fn an_unreadable_root_changes_nothing() {
    let data = tempfile::tempdir().expect("temp");
    let options = ScanOptions::new(data.path().join("unmounted"), data.path().join("d"));
    assert!(scan(&options, &mut |_| {}).is_err());
    assert!(!data.path().join("d").exists());
}

#[test]
fn walk_skips_what_electron_skips() {
    let dir = tempfile::tempdir().expect("temp");
    let root = dir.path();
    let deep: std::path::PathBuf = std::iter::once(root.to_path_buf())
        .chain((0..15).map(|i| format!("d{i}").into()))
        .collect();
    for folder in ["Library", ".hidden", "node_modules", "ok"] {
        fs::create_dir_all(root.join(folder)).expect("folder");
        fs::write(root.join(folder).join("a.MP3"), "x").expect("file");
    }
    fs::create_dir_all(&deep).expect("folder");
    fs::write(deep.join("too-deep.mp3"), "x").expect("file");
    fs::write(deep.parent().expect("parent").join("deep.wma"), "x").expect("file");
    fs::write(root.join("._a.flac"), "x").expect("file");
    fs::write(root.join("cover.jpg"), "x").expect("file");
    std::os::unix::fs::symlink(root.join("ok/a.MP3"), root.join("link.mp3")).expect("link");
    let mut found: Vec<_> = mp_library::scan::walk(root)
        .iter()
        .map(|p| p.file_name().expect("name").to_string_lossy().into_owned())
        .collect();
    found.sort();
    assert_eq!(found, ["a.MP3", "deep.wma"]);
}

#[test]
fn folder_image_is_used_when_nothing_is_embedded() {
    let data = tempfile::tempdir().expect("temp");
    let music = tempfile::tempdir().expect("temp");
    common::tone(&music.path().join("a.flac"), 1, &[]);
    image::RgbImage::new(10, 20)
        .save(music.path().join("zz.png"))
        .expect("png");
    image::RgbImage::new(100, 50)
        .save(music.path().join("Cover.jpg"))
        .expect("jpg");
    let (out, _) = run(&ScanOptions::new(music.path().into(), data.path().into()));
    assert_eq!(
        out.library.tracks[0].art_path,
        Some(music.path().join("Cover.jpg"))
    );
    check_thumbs(data.path(), &out.library);
}

/// Leaves a tiny file in the user's Trash, so it only runs when asked for.
#[test]
#[ignore = "puts a file in the Trash"]
fn the_system_trash_moves_a_file_away() {
    let file = common::testdata().join(format!("mp-trash-test-{}.txt", std::process::id()));
    fs::write(&file, "mp-library trash test; safe to delete\n").expect("write");
    duplicates::system_trash(&file).expect("trashed");
    assert!(!file.exists());
}

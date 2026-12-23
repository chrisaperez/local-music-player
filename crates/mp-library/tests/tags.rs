//! Tag writing on copies: untouched fields must stay.

mod common;

use std::fs;
use std::path::Path;

use lofty::file::TaggedFileExt;
use mp_library::tags::{TagPatch, read_raw, read_tags, write_tags};

/// Every text item and picture, however lofty names them.
fn dump(path: &Path) -> Vec<String> {
    let file = lofty::read_from_path(path).expect("readable");
    let mut out: Vec<String> = file
        .tags()
        .iter()
        .flat_map(|tag| {
            let items = tag
                .items()
                .map(move |i| format!("{:?} {:?} {:?}", tag.tag_type(), i.key(), i.value()));
            let pictures = tag
                .pictures()
                .iter()
                .map(|p| format!("picture {}", mp_library::art::fingerprint(p.data())));
            items.chain(pictures).collect::<Vec<_>>()
        })
        .collect();
    out.sort();
    out
}

fn without<'a>(dump: &'a [String], keys: &[&str]) -> Vec<&'a String> {
    dump.iter()
        .filter(|line| !keys.iter().any(|k| line.contains(k)))
        .collect()
}

/// Edits a copy of `original` through every operation of the editor.
fn exercise(original: &Path) {
    let dir = tempfile::tempdir().expect("temp");
    let file = dir.path().join(original.file_name().expect("name"));
    fs::copy(original, &file).expect("copy");
    let name = file.display();
    let before = dump(&file);
    let seconds = read_raw(&file).duration;

    let patch = TagPatch {
        title: Some("Nëw Títle 日本".into()),
        genre: Some(" R&B , Pop ".into()),
        ..TagPatch::default()
    };
    write_tags(&file, &patch).expect("write");
    let after = dump(&file);
    let changed = ["TrackTitle", "Genre"];
    // WAV and AIFF gain an ID3v2 chunk; compare the tags that were there.
    let had: Vec<&str> = before.iter().filter_map(|l| l.split(' ').next()).collect();
    let kept: Vec<String> = after
        .iter()
        .filter(|l| had.iter().any(|t| l.starts_with(t)))
        .cloned()
        .collect();
    assert_eq!(
        without(&before, &changed),
        without(&kept, &changed),
        "{name}"
    );
    let raw = read_raw(&file);
    assert_eq!(raw.title.as_deref(), Some("Nëw Títle 日本"), "{name}");
    assert_eq!(raw.genre.as_deref(), Some("R&B, Pop"), "{name}");
    assert_eq!(raw.duration, seconds, "{name}");

    let cover = dir.path().join("cover.png");
    image::RgbImage::from_pixel(8, 8, image::Rgb([9, 99, 199]))
        .save(&cover)
        .expect("png");
    let art = mp_library::art::fingerprint(&fs::read(&cover).expect("png"));
    let patch = TagPatch {
        artist: Some("Artist".into()),
        album_artist: Some("Album Artist".into()),
        album: Some("Album".into()),
        year: Some("1987".into()),
        track: Some("4".into()),
        disc: Some("2".into()),
        comment: Some("a comment".into()),
        cover: Some(Some(cover)),
        ..TagPatch::default()
    };
    write_tags(&file, &patch).expect("write");
    let shown = read_tags(&file).expect("read");
    assert_eq!(shown.title, "Nëw Títle 日本", "{name}");
    assert_eq!(shown.artist, "Artist", "{name}");
    assert_eq!(shown.album_artist, "Album Artist", "{name}");
    assert_eq!(shown.album, "Album", "{name}");
    assert_eq!(
        (
            shown.year.as_str(),
            shown.track.as_str(),
            shown.disc.as_str()
        ),
        ("1987", "4", "2"),
        "{name}"
    );
    assert_eq!(shown.genre, "R&B, Pop", "{name}");
    assert_eq!(shown.comment, "a comment", "{name}");
    assert_eq!(
        read_raw(&file).art_fp.as_deref(),
        Some(art.as_str()),
        "{name}"
    );
    assert_eq!(
        dump(&file)
            .iter()
            .filter(|l| l.starts_with("picture"))
            .count(),
        1,
        "{name}"
    );

    let patch = TagPatch {
        album: Some(String::new()),
        year: Some(String::new()),
        track: Some(String::new()),
        disc: Some(String::new()),
        genre: Some(String::new()),
        comment: Some(String::new()),
        cover: Some(None),
        ..TagPatch::default()
    };
    write_tags(&file, &patch).expect("write");
    let shown = read_tags(&file).expect("read");
    for (field, value) in [
        ("album", &shown.album),
        ("year", &shown.year),
        ("track", &shown.track),
        ("disc", &shown.disc),
        ("genre", &shown.genre),
        ("comment", &shown.comment),
    ] {
        assert_eq!(value, "", "{field} of {name}");
    }
    assert!(!shown.has_cover, "{name}");
    assert_eq!(shown.artist, "Artist", "{name}");
    assert_eq!(read_raw(&file).duration, seconds, "{name}");
}

#[test]
fn writes_made_files_of_every_format() {
    let dir = tempfile::tempdir().expect("temp");
    for ext in ["flac", "mp3", "m4a", "opus", "ogg", "wav", "aiff"] {
        let file = dir.path().join(format!("tone.{ext}"));
        common::tone(
            &file,
            2,
            &[
                ("title", "Old"),
                ("artist", "Old Artist"),
                ("composer", "Someone Else"),
            ],
        );
        exercise(&file);
    }
}

#[test]
#[ignore = "needs copies of real files in target/testdata/audio"]
fn writes_copies_of_real_files() {
    for name in ["real.flac", "real.mp3", "real.m4a", "real.opus"] {
        let file = common::testdata().join("audio").join(name);
        assert!(file.is_file(), "{} is not there", file.display());
        exercise(&file);
    }
}

#[test]
fn refuses_bad_input_without_touching_the_file() {
    let dir = tempfile::tempdir().expect("temp");
    let file = dir.path().join("a.flac");
    common::tone(&file, 1, &[]);
    let bytes = fs::read(&file).expect("read");
    for patch in [
        TagPatch {
            year: Some("next year".into()),
            ..TagPatch::default()
        },
        TagPatch {
            cover: Some(Some(file.clone())),
            ..TagPatch::default()
        },
    ] {
        assert!(write_tags(&file, &patch).is_err());
    }
    let wma = dir.path().join("a.wma");
    fs::write(&wma, "x").expect("write");
    assert!(write_tags(&wma, &TagPatch::default()).is_err());
    assert_eq!(fs::read(&file).expect("read"), bytes);
}

fn synchsafe(n: usize) -> [u8; 4] {
    [21, 14, 7, 0].map(|shift| ((n >> shift) & 0x7f) as u8)
}

fn frame(id: &str, flags: u8, data: &[u8]) -> Vec<u8> {
    let mut out = id.as_bytes().to_vec();
    out.extend(synchsafe(data.len()));
    out.extend([0, flags]);
    out.extend(data);
    out
}

/// An unsynchronised ID3v2.4 tag, as found in the real library.
#[test]
fn an_unsynchronised_tag_survives_an_edit() {
    let dir = tempfile::tempdir().expect("temp");
    let plain = dir.path().join("plain.mp3");
    common::tone(&plain, 1, &[]);
    let audio = fs::read(&plain).expect("read");
    let audio = &audio[10
        + audio[6..10]
            .iter()
            .fold(0, |n, &b| (n << 7) | usize::from(b))..];

    // UTF-16 "Ab": the byte order mark FF FE is stored as FF 00 FE.
    let mut artist = synchsafe(7).to_vec();
    artist.extend([1, 0xff, 0x00, 0xfe, b'A', 0, b'b', 0]);
    // A "picture" full of FF bytes, unsynchronised.
    let image = [0xff, 0xd8, 0xff, 0xe0, 1, 2, 0xff, 0x00, 3];
    let mut picture = b"\0image/jpeg\0\x03\0".to_vec();
    for byte in image {
        picture.push(byte);
        if byte == 0xff {
            picture.push(0);
        }
    }
    let mut frames = frame("TPE1", 3, &artist);
    frames.extend(frame("APIC", 2, &picture));
    let mut bytes = b"ID3\x04\x00\x80".to_vec();
    bytes.extend(synchsafe(frames.len()));
    bytes.extend(frames);
    bytes.extend(audio);
    let file = dir.path().join("unsync.mp3");
    fs::write(&file, bytes).expect("write");

    let art = mp_library::art::fingerprint(&image);
    let before = read_raw(&file);
    assert_eq!(before.artist.as_deref(), Some("Ab"));
    assert_eq!(before.art_fp.as_deref(), Some(art.as_str()));

    let patch = TagPatch {
        title: Some("New".into()),
        ..TagPatch::default()
    };
    write_tags(&file, &patch).expect("write");
    let after = read_raw(&file);
    assert_eq!(after.title.as_deref(), Some("New"));
    assert_eq!(after.artist.as_deref(), Some("Ab"));
    assert_eq!(after.art_fp, before.art_fp);
    assert!(fs::read(&file).expect("read").ends_with(audio));
}

#[test]
fn an_id3v23_tag_stays_one() {
    let dir = tempfile::tempdir().expect("temp");
    let file = dir.path().join("old.mp3");
    common::tone(&file, 1, &[("artist", "BTS/Other"), ("date", "1999")]);
    // ffmpeg writes 2.4; make it 2.3, where "/" separates artists.
    let status = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-i"])
        .arg(&file)
        .args(["-c", "copy", "-id3v2_version", "3"])
        .arg(dir.path().join("v23.mp3"))
        .status()
        .expect("ffmpeg");
    assert!(status.success());
    let file = dir.path().join("v23.mp3");
    assert_eq!(read_raw(&file).artist.as_deref(), Some("BTS"));

    let patch = TagPatch {
        genre: Some("R&B, Pop".into()),
        year: Some("2001".into()),
        ..TagPatch::default()
    };
    write_tags(&file, &patch).expect("write");
    assert_eq!(fs::read(&file).expect("read")[3], 3, "still 2.3");
    let raw = read_raw(&file);
    assert_eq!(raw.genre.as_deref(), Some("R&B, Pop"));
    assert_eq!((raw.year, raw.artist.as_deref()), (Some(2001), Some("BTS")));

    // A new artist with a slash must not be cut in two.
    let patch = TagPatch {
        artist: Some("AC/DC".into()),
        ..TagPatch::default()
    };
    write_tags(&file, &patch).expect("write");
    assert_eq!(read_raw(&file).artist.as_deref(), Some("AC/DC"));
}

/// An ID3v2.3 frame, built by hand so the checks do not rest on any library.
fn frame23(id: &str, data: &[u8]) -> Vec<u8> {
    let mut out = id.as_bytes().to_vec();
    out.extend((data.len() as u32).to_be_bytes());
    out.extend([0, 0]);
    out.extend(data);
    out
}

fn apic(image: &[u8]) -> Vec<u8> {
    let mut data = b"\0image/jpeg\0\x03\0".to_vec();
    data.extend(image);
    frame23("APIC", &data)
}

fn tag23(frames: &[Vec<u8>]) -> Vec<u8> {
    let body = frames.concat();
    let mut out = b"ID3\x03\0\0".to_vec();
    out.extend(synchsafe(body.len() + 100));
    out.extend(body);
    out.extend([0; 100]);
    out
}

/// The frames of a 2.3 tag as they are stored, and what follows the tag.
fn split23(bytes: &[u8]) -> (Vec<&[u8]>, &[u8]) {
    assert_eq!(&bytes[..4], b"ID3\x03", "still 2.3");
    let size = bytes[6..10]
        .iter()
        .fold(0, |n, &b| (n << 7) | usize::from(b));
    let (mut body, rest) = bytes[10..].split_at(size);
    let mut frames = Vec::new();
    while body.first().is_some_and(|&b| b != 0) {
        let length = u32::from_be_bytes(body[4..8].try_into().expect("size")) as usize;
        let (frame, tail) = body.split_at(10 + length);
        frames.push(frame);
        body = tail;
    }
    (frames, rest)
}

/// Stand-in audio, an APE tag, a Lyrics3 block and ID3v1.
fn after_tag(dir: &Path) -> Vec<u8> {
    let plain = dir.join("plain.mp3");
    common::tone(&plain, 1, &[]);
    let bytes = fs::read(&plain).expect("read");
    let skip = 10
        + bytes[6..10]
            .iter()
            .fold(0, |n, &b| (n << 7) | usize::from(b));
    let mut out = bytes[skip..].to_vec();

    let mut item = 3u32.to_le_bytes().to_vec();
    item.extend([0; 4]);
    item.extend(b"MusicBrainz Id\0abc");
    let ape = |flags: u32| {
        let mut block = b"APETAGEX".to_vec();
        for n in [2000, item.len() as u32 + 32, 1, flags] {
            block.extend(n.to_le_bytes());
        }
        block.extend([0; 8]);
        block
    };
    out.extend(ape(0xa000_0000));
    out.extend(&item);
    out.extend(ape(0x8000_0000));

    let lyrics = b"LYRICSBEGININD0000210EAR00004Trio";
    out.extend(lyrics);
    out.extend(format!("{:06}LYRICS200", lyrics.len()).bytes());

    let mut v1 = [0u8; 128];
    v1[..3].copy_from_slice(b"TAG");
    v1[3..6].copy_from_slice(b"Old");
    v1[97..104].copy_from_slice(b"FREGON ");
    v1[127] = 12;
    out.extend(v1);
    out
}

#[test]
fn an_edit_copies_every_other_byte() {
    let dir = tempfile::tempdir().expect("temp");
    let (a, b): (&[u8], &[u8]) = (b"\xff\xd8first image", b"\xff\xd8second image");
    let frames = [
        apic(a),
        apic(b),
        apic(a),
        frame23("TIT2", b"\0Song"),
        frame23("TPE1", b"\0AC/DC"),
        frame23("TCOM", b"\0A/B"),
        frame23("TCON", b"\0Rock"),
        frame23("PRIV", b"owner\0\x01\x02"),
    ];
    let tail = after_tag(dir.path());
    let file = dir.path().join("a.mp3");
    let mut bytes = tag23(&frames);
    bytes.extend(&tail);
    fs::write(&file, &bytes).expect("write");

    // The first picture in the file, as Electron picks it.
    let art = mp_library::art::fingerprint(a);
    assert_eq!(read_raw(&file).art_fp.as_deref(), Some(art.as_str()));

    // The editor sends every field back; only the genre was changed.
    let shown = read_tags(&file).expect("read");
    assert_eq!(shown.artist, "AC");
    let patch = TagPatch {
        title: Some(shown.title),
        artist: Some(shown.artist),
        genre: Some("Hip-Hop/Rap".into()),
        ..TagPatch::default()
    };
    write_tags(&file, &patch).expect("write");

    let written = fs::read(&file).expect("read");
    let (after, rest) = split23(&written);
    assert_eq!(after.len(), frames.len());
    for (i, (before, after)) in frames.iter().zip(&after).enumerate() {
        if i == 6 {
            assert_eq!(&after[10..], b"\0Hip-Hop/Rap");
        } else {
            assert_eq!(before, after, "frame {i}");
        }
    }
    // Only the ID3v1 genre differs after the tag.
    let mut expected = tail.clone();
    *expected.last_mut().expect("genre") = 0xff;
    assert_eq!(rest, expected);
    assert_eq!(read_raw(&file).art_fp.as_deref(), Some(art.as_str()));
}

#[test]
fn a_slash_in_a_new_artist_converts_an_old_tag_or_refuses() {
    let dir = tempfile::tempdir().expect("temp");
    let file = dir.path().join("a.mp3");
    let patch = TagPatch {
        artist: Some("AC/DC".into()),
        ..TagPatch::default()
    };
    let tail = after_tag(dir.path());
    let write = |frames: &[Vec<u8>]| {
        let mut bytes = tag23(frames);
        bytes.extend(&tail);
        fs::write(&file, &bytes).expect("write");
        bytes
    };

    write(&[
        frame23("TPE1", b"\0Old"),
        frame23("TCOM", b"\0A/B"),
        apic(b"x"),
    ]);
    write_tags(&file, &patch).expect("write");
    let written = fs::read(&file).expect("read");
    assert_eq!(written[3], 4);
    assert_eq!(read_raw(&file).artist.as_deref(), Some("AC/DC"));
    // Both composers are still there.
    assert!(written.windows(4).any(|w| w == b"\x03A\0B"));

    // TDAT has no 2.4 form.
    let bytes = write(&[frame23("TPE1", b"\0Old"), frame23("TDAT", b"\x000101")]);
    let why = write_tags(&file, &patch).expect_err("refused").to_string();
    assert!(why.contains("left as it was"), "{why}");
    assert_eq!(fs::read(&file).expect("read"), bytes);
}

#[test]
fn a_write_keeps_permissions_and_the_creation_date() {
    use std::os::macos::fs::FileTimesExt as _;
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::{Duration, SystemTime};

    let dir = tempfile::tempdir().expect("temp");
    let file = dir.path().join("a.flac");
    common::tone(&file, 1, &[("title", "Old")]);
    let created = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    fs::File::options()
        .write(true)
        .open(&file)
        .and_then(|f| f.set_times(fs::FileTimes::new().set_created(created)))
        .expect("date");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).expect("mode");
    let link = dir.path().join("link.flac");
    std::os::unix::fs::symlink(&file, &link).expect("link");

    let patch = TagPatch {
        title: Some("New".into()),
        ..TagPatch::default()
    };
    write_tags(&link, &patch).expect("write");
    let meta = fs::metadata(&file).expect("meta");
    assert_eq!(meta.created().expect("created"), created);
    assert_eq!(meta.permissions().mode() & 0o777, 0o640);
    assert!(fs::symlink_metadata(&link).expect("link").is_symlink());
    assert_eq!(read_tags(&file).expect("read").title, "New");
    assert_eq!(fs::read_dir(dir.path()).expect("list").count(), 2);
}

/// A FLAC whose first block of audio happens to contain "ID3".
#[test]
fn a_flac_that_contains_the_letters_id3_is_written() {
    let dir = tempfile::tempdir().expect("temp");
    let file = dir.path().join("a.flac");
    common::tone(&file, 1, &[]);
    let mut bytes = fs::read(&file).expect("read");
    // A padding block after STREAMINFO: an ID3v2 header claiming 256 MB.
    let mut padding = vec![1, 0, 8, 0];
    padding.resize(1000, 0);
    padding.extend(b"ID3\x04\0\0\x7f\x7f\x7f\x7f");
    padding.resize(4 + 2048, 0);
    bytes.splice(42..42, padding);
    fs::write(&file, bytes).expect("write");
    let patch = TagPatch {
        title: Some("New".into()),
        ..TagPatch::default()
    };
    write_tags(&file, &patch).expect("write");
    assert_eq!(read_tags(&file).expect("read").title, "New");
}

/// The comment entries and the other metadata blocks of a FLAC file.
fn flac_parts(bytes: &[u8]) -> (Vec<String>, Vec<&[u8]>, &[u8]) {
    let mut at = 4;
    let (mut comments, mut blocks) = (Vec::new(), Vec::new());
    loop {
        let head = &bytes[at..at + 4];
        let length = u32::from_be_bytes([0, head[1], head[2], head[3]]) as usize;
        let body = &bytes[at + 4..at + 4 + length];
        at += 4 + length;
        match head[0] & 0x7f {
            1 => {}
            4 => {
                let number = |i: usize| {
                    u32::from_le_bytes(body[i..i + 4].try_into().expect("number")) as usize
                };
                let mut i = 4 + number(0);
                let count = number(i);
                i += 4;
                for _ in 0..count {
                    let n = number(i);
                    comments.push(String::from_utf8_lossy(&body[i + 4..i + 4 + n]).into_owned());
                    i += 4 + n;
                }
            }
            _ => blocks.push(body),
        }
        if head[0] & 0x80 != 0 {
            break;
        }
    }
    (comments, blocks, &bytes[at..])
}

/// Empty values, repeated names and odd pictures, as real files have them.
#[test]
fn a_flac_edit_copies_every_other_comment_and_block() {
    let dir = tempfile::tempdir().expect("temp");
    let file = dir.path().join("a.flac");
    common::tone(&file, 1, &[]);
    let original = fs::read(&file).expect("read");
    let entries = [
        "TITLE=Old",
        "COMMENT=",
        "comment=second",
        "LYRICS=",
        "ACOUSTID_FINGERPRINT=AQADtEm",
        "COMPOSER=A",
        "COMPOSER=A",
        "STYLE=Swing",
        "GENRE=Jazz",
    ];
    let mut comments = 1u32.to_le_bytes().to_vec();
    comments.push(b'v');
    comments.extend((entries.len() as u32).to_le_bytes());
    for entry in entries {
        comments.extend((entry.len() as u32).to_le_bytes());
        comments.extend(entry.as_bytes());
    }
    let block = |kind: u8, body: &[u8]| {
        let mut out = vec![kind];
        out.extend(&(body.len() as u32).to_be_bytes()[1..]);
        out.extend(body);
        out
    };
    let mut bytes = original[..42].to_vec();
    bytes.extend(block(4, &comments));
    // A picture block no reader understands, and an application block.
    bytes.extend(block(6, b"not a picture"));
    bytes.extend(block(2, b"appdata"));
    // Then the blocks and audio the encoder wrote.
    bytes.extend(&original[42..]);
    // Only one comment block: drop the encoder's.
    let at = bytes.len() - original[42..].len();
    if bytes[at] & 0x7f == 4 {
        let n = u32::from_be_bytes([0, bytes[at + 1], bytes[at + 2], bytes[at + 3]]) as usize;
        bytes.drain(at..at + 4 + n);
    }
    fs::write(&file, &bytes).expect("write");
    let (before, blocks, audio) = flac_parts(&bytes);

    let patch = TagPatch {
        title: Some("New".into()),
        genre: Some("Pop".into()),
        ..TagPatch::default()
    };
    write_tags(&file, &patch).expect("write");
    let written = fs::read(&file).expect("read");
    let (after, after_blocks, after_audio) = flac_parts(&written);
    let kept = |list: &[String]| -> Vec<String> {
        list.iter()
            .filter(|e| !e.starts_with("TITLE=") && !e.starts_with("GENRE="))
            .cloned()
            .collect()
    };
    assert_eq!(kept(&before), kept(&after));
    assert!(after.contains(&"TITLE=New".to_string()));
    assert_eq!(after_blocks, blocks);
    assert_eq!(after_audio, audio);
    // STYLE still adds to the genres: that is not the edited field.
    assert_eq!(read_tags(&file).expect("read").genre, "Swing, Pop");
}

/// Numbered genres are named as the old app (music-metadata) names them.
#[test]
fn numbered_genres_have_the_old_apps_names() {
    let dir = tempfile::tempdir().expect("temp");
    let audio = {
        let plain = dir.path().join("plain.mp3");
        common::tone(&plain, 1, &[]);
        let bytes = fs::read(&plain).expect("read");
        let skip = 10
            + bytes[6..10]
                .iter()
                .fold(0, |n, &b| (n << 7) | usize::from(b));
        bytes[skip..].to_vec()
    };
    let file = dir.path().join("a.mp3");
    let genre = |bytes: &[u8]| {
        fs::write(&file, bytes).expect("write");
        let raw = read_raw(&file).genre;
        assert_eq!(
            read_tags(&file).expect("read").genre,
            raw.clone().unwrap_or_default()
        );
        raw
    };
    for (version, text, expected) in [
        (3, "(40)", "Alt. Rock"),
        (3, "40", "Alt. Rock"),
        (3, "(40)Refinement", "Alt. Rock, Refinement"),
        (3, "(81)(59)", "Folk/Rock, Gangsta Rap"),
        (4, "40", "Alt. Rock"),
        (4, "(40)\x0033", "Alt. Rock, Instrumental"),
    ] {
        let mut data = vec![0];
        data.extend(text.as_bytes());
        let mut bytes = tag23(&[frame23("TCON", &data)]);
        // These frames are short enough to be the same in 2.4.
        bytes[3] = version;
        bytes.extend(&audio);
        assert_eq!(
            genre(&bytes).as_deref(),
            Some(expected),
            "2.{version} {text}"
        );
    }

    // ID3v1 alone, and it keeps its name when a tag is added in front.
    let mut v1 = [0; 128];
    v1[..3].copy_from_slice(b"TAG");
    v1[127] = 40;
    let mut bytes = audio.clone();
    bytes.extend(v1);
    assert_eq!(genre(&bytes).as_deref(), Some("Alt. Rock"));
    let patch = TagPatch {
        title: Some("New".into()),
        ..TagPatch::default()
    };
    write_tags(&file, &patch).expect("write");
    assert_eq!(read_raw(&file).genre.as_deref(), Some("Alt. Rock"));
}

#[test]
fn an_mp4_numbered_genre_has_the_old_apps_name() {
    let dir = tempfile::tempdir().expect("temp");
    let file = dir.path().join("a.m4a");
    common::tone(&file, 1, &[("genre", "zz")]);
    // Turn the text atom into the numbered one, which is the same size.
    let mut bytes = fs::read(&file).expect("read");
    let at = bytes
        .windows(4)
        .position(|w| w == b"\xa9gen")
        .expect("genre");
    bytes[at..at + 4].copy_from_slice(b"gnre");
    // Past the name: the data box's size and name, then type, locale, value.
    bytes[at + 15] = 0;
    bytes[at + 20..at + 22].copy_from_slice(&[0, 41]);
    fs::write(&file, bytes).expect("write");
    assert_eq!(read_raw(&file).genre.as_deref(), Some("Alt. Rock"));

    let patch = TagPatch {
        title: Some("New".into()),
        ..TagPatch::default()
    };
    write_tags(&file, &patch).expect("write");
    assert_eq!(read_raw(&file).genre.as_deref(), Some("Alt. Rock"));
}

/// Tags that lofty or another reader makes sense of, but whose frames cannot
/// all be followed. Rewriting one would drop what follows.
#[test]
fn a_malformed_id3_tag_is_not_rewritten() {
    let dir = tempfile::tempdir().expect("temp");
    let file = dir.path().join("a.mp3");
    let audio = after_tag(dir.path());
    let text = |id: &str, value: &str| {
        let mut data = vec![0];
        data.extend(value.as_bytes());
        frame23(id, &data)
    };
    let title = text("TIT2", "Old");
    let artist = text("TPE1", "Artist");
    // 2.4 with a plain size over 127, as old iTunes wrote.
    let long = text("TALB", &"a".repeat(299));
    let mut itunes = tag23(&[title.clone(), long.clone(), artist.clone()]);
    itunes[3] = 4;
    // Zeros between frames.
    let gap = tag23(&[title.clone(), vec![0; 32], artist.clone()]);
    // A size that runs past the tag.
    let mut long_size = artist.clone();
    long_size[6] = 0x7f;
    let overrun = tag23(&[title.clone(), long_size]);
    // A header this cannot read at all.
    let mut header = tag23(std::slice::from_ref(&title));
    header[9] |= 0x80;

    let patch = TagPatch {
        title: Some("New".into()),
        ..TagPatch::default()
    };
    for (why, tag) in [
        ("iTunes sizes", itunes),
        ("a gap", gap),
        ("an overrun", overrun),
        ("a bad header", header),
    ] {
        let mut bytes = tag;
        bytes.extend(&audio);
        fs::write(&file, &bytes).expect("write");
        let error = write_tags(&file, &patch).expect_err(why).to_string();
        assert!(
            error.contains("left as it was") || error.contains("cannot be read"),
            "{why}: {error}"
        );
        assert_eq!(fs::read(&file).expect("read"), bytes, "{why}");
    }
}

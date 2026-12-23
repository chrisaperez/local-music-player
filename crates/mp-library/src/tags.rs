//! Tag reading and writing with lofty.

use std::fs::{self, File, FileTimes};
use std::io::{self, BufReader, Read as _, Seek};
use std::os::macos::fs::FileTimesExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use lofty::aac::AacFile;
use lofty::ape::ApeTag;
use lofty::config::{ParseOptions, ParsingMode, WriteOptions};
use lofty::file::{AudioFile, FileType};
use lofty::flac::FlacFile;
use lofty::id3::v1::Id3v1Tag;
use lofty::id3::v2::{Frame, Id3v2Tag, Id3v2Version};
use lofty::iff::aiff::AiffFile;
use lofty::iff::wav::WavFile;
use lofty::mp4::{Atom, AtomData, AtomIdent, Ilst, Mp4File};
use lofty::mpeg::MpegFile;
use lofty::ogg::tag::VorbisComments;
use lofty::ogg::{OggPictureStorage, OpusFile, VorbisFile};
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, ItemValue, Tag};
use mp_core::metadata::js_trim;
use serde::{Deserialize, Serialize};

use crate::genres::GENRES;
use crate::{art, guard, raw};

// ---- Reading --------------------------------------------------------------

/// What a file's tags say, before any fallback. This is what the scan caches.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RawTags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub album: Option<String>,
    pub track: Option<u32>,
    pub disc: Option<u32>,
    pub year: Option<i32>,
    /// Multiple values joined with ", ".
    pub genre: Option<String>,
    /// Whole seconds, 0 when unknown.
    pub duration: u32,
    /// Fingerprint of the first embedded picture.
    pub art_fp: Option<String>,
}

/// One tag, or several merged, read the way music-metadata reads them.
#[derive(Default)]
struct Meta {
    title: Option<String>,
    artist: Option<String>,
    /// `ARTISTS` values, used when there is no artist.
    artists: Vec<String>,
    album_artist: Option<String>,
    album: Option<String>,
    track: Option<u32>,
    disc: Option<u32>,
    year: Option<u32>,
    genre: Vec<String>,
    comment: Option<String>,
    /// Fingerprint of the picture.
    art_fp: Option<String>,
    /// Image bytes and MIME type, only when asked for: covers are large and
    /// the scan reads many files at once.
    picture: Option<(Vec<u8>, String)>,
}

/// `parseInt`: the leading digits.
fn number(text: &str) -> Option<u32> {
    let text = js_trim(text);
    let end = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    text[..end].parse().ok().filter(|&n| n > 0)
}

fn date_year(text: &str) -> Option<u32> {
    number(&text.chars().take(4).collect::<String>())
}

impl Meta {
    /// Takes from a lower-ranked tag whatever this one lacks.
    fn fill(&mut self, lower: Meta) {
        self.title = self.title.take().or(lower.title);
        self.artist = self.artist.take().or(lower.artist);
        self.album_artist = self.album_artist.take().or(lower.album_artist);
        self.album = self.album.take().or(lower.album);
        self.track = self.track.or(lower.track);
        self.disc = self.disc.or(lower.disc);
        self.year = self.year.or(lower.year);
        self.comment = self.comment.take().or(lower.comment);
        if self.art_fp.is_none() {
            self.art_fp = lower.art_fp;
            self.picture = lower.picture;
        }
        if self.genre.is_empty() {
            self.genre = lower.genre;
        }
        if self.artists.is_empty() {
            self.artists = lower.artists;
        }
    }

    /// One value of one field. Single-valued fields keep the last, except the
    /// artist, which keeps the first.
    fn add(&mut self, field: Field, value: &str) {
        let value = js_trim(value);
        if value.is_empty() {
            return;
        }
        let text = || Some(value.to_string());
        match field {
            Field::Title => self.title = text(),
            Field::Artist => self.artist = self.artist.take().or_else(text),
            Field::Artists => self.artists.push(value.to_string()),
            Field::AlbumArtist => self.album_artist = text(),
            Field::Album => self.album = text(),
            Field::Track => self.track = number(value),
            Field::Disc => self.disc = number(value),
            Field::Date => self.year = date_year(value).or(self.year),
            Field::Genre => self.genre.push(value.to_string()),
            Field::Comment => self.comment = self.comment.take().or_else(text),
        }
    }

    fn add_image(&mut self, data: &[u8], mime: &str, keep: bool) {
        if self.art_fp.is_none() && !data.is_empty() {
            self.art_fp = Some(art::fingerprint(data));
            self.picture = keep.then(|| (data.to_vec(), mime.to_string()));
        }
    }

    fn add_picture(&mut self, picture: &Picture, keep: bool) {
        let mime = picture.mime_type().map_or("", MimeType::as_str);
        self.add_image(picture.data(), mime, keep);
    }

    fn artist_or_artists(&self) -> Option<String> {
        self.artist
            .clone()
            .or_else(|| match self.artists.as_slice() {
                [] => None,
                [one] => Some(one.clone()),
                [most @ .., last] => Some(format!("{} & {last}", most.join(", "))),
            })
    }
}

#[derive(Clone, Copy)]
enum Field {
    Title,
    Artist,
    Artists,
    AlbumArtist,
    Album,
    Track,
    Disc,
    Date,
    Genre,
    Comment,
}

fn vorbis_field(key: &str) -> Option<Field> {
    Some(match key.to_ascii_uppercase().as_str() {
        "TITLE" => Field::Title,
        "ARTIST" => Field::Artist,
        "ARTISTS" | "DISCOGS_ARTISTS" | "DISCOGS_ARTIST_NAME" => Field::Artists,
        "ALBUMARTIST" | "ALBUM ARTIST" | "DISCOGS_ALBUM_ARTISTS" => Field::AlbumArtist,
        "ALBUM" => Field::Album,
        "TRACKNUMBER" => Field::Track,
        "DISCNUMBER" => Field::Disc,
        "DATE" | "DISCOGS_RELEASED" => Field::Date,
        "GENRE" | "STYLE" => Field::Genre,
        "COMMENT" | "DESCRIPTION" => Field::Comment,
        _ => return None,
    })
}

fn vorbis_meta<'a>(
    items: impl Iterator<Item = (&'a str, &'a str)>,
    pictures: impl Iterator<Item = &'a Picture>,
    keep: bool,
) -> Meta {
    let mut meta = Meta::default();
    for (key, value) in items {
        if let Some(field) = vorbis_field(key) {
            meta.add(field, value);
        }
    }
    for picture in pictures {
        meta.add_picture(picture, keep);
    }
    meta
}

/// An ID3 genre: names, with `(17)` or a bare number for the numbered list.
fn id3_genres(text: &str) -> Vec<String> {
    let numbered = |code: &str| -> Option<String> {
        match code {
            "RX" => Some("Remix".into()),
            "CR" => Some("Cover".into()),
            _ if code.bytes().all(|b| b.is_ascii_digit()) => code
                .parse::<usize>()
                .ok()
                .and_then(|i| GENRES.get(i))
                .map(|g| g.to_string()),
            _ => None,
        }
    };
    let mut out = Vec::new();
    let mut code: Option<String> = None;
    let mut word = String::new();
    for c in text.chars() {
        match &mut code {
            Some(inner) if c == '(' && inner.is_empty() => {
                word.push('(');
                code = None;
            }
            Some(inner) if c == ')' => {
                if !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
                out.extend(numbered(inner));
                code = None;
            }
            Some(inner) => inner.push(c),
            None if c == '(' => code = Some(String::new()),
            None => word.push(c),
        }
    }
    if !word.is_empty() {
        if out.is_empty() && word.bytes().all(|b| b.is_ascii_digit()) {
            out.extend(numbered(&word));
        } else {
            out.push(word);
        }
    }
    out
}

/// `path` is the file the tag came from.
fn id3v2_meta(tag: &Id3v2Tag, path: &Path, keep: bool) -> Meta {
    // ID3v2.2 and 2.3 separate several values with "/".
    let old = tag.original_version() != Id3v2Version::V4;
    let split = |value: &str| -> Vec<String> {
        let separator = if old && !value.trim_end_matches('\0').contains('\0') {
            '/'
        } else {
            '\0'
        };
        value
            .split(separator)
            .map(|v| js_trim(v.trim_end_matches('\0')).to_string())
            .collect()
    };
    let mut meta = Meta::default();
    // lofty drops and reorders repeated pictures: take the file's first one.
    if tag.into_iter().any(|f| matches!(f, Frame::Picture(_)))
        && let Some((data, mime)) = raw::first_picture(path)
    {
        meta.add_image(&data, &mime, keep);
    }
    for frame in tag {
        match frame {
            Frame::Text(f) => {
                let field = match frame.id_str() {
                    "TIT2" => Field::Title,
                    "TPE1" => Field::Artist,
                    "TPE2" => Field::AlbumArtist,
                    "TALB" => Field::Album,
                    "TRCK" => Field::Track,
                    "TPOS" => Field::Disc,
                    "TDRC" | "TYER" => Field::Date,
                    "TCON" => Field::Genre,
                    _ => continue,
                };
                match field {
                    Field::Genre => {
                        for part in split(&f.value) {
                            for genre in id3_genres(&part) {
                                meta.add(field, &genre);
                            }
                        }
                    }
                    Field::Artist => split(&f.value).iter().for_each(|v| meta.add(field, v)),
                    Field::Track | Field::Disc => meta.add(field, &f.value),
                    _ if old => meta.add(field, f.value.trim_end_matches('\0')),
                    _ => split(&f.value).iter().for_each(|v| meta.add(field, v)),
                }
            }
            Frame::Timestamp(f) if frame.id_str() == "TDRC" => {
                meta.add(Field::Date, &f.timestamp.to_string());
            }
            Frame::UserText(f) => {
                let field = match f.description.to_ascii_uppercase().as_str() {
                    "ARTISTS" | "DISCOGS_ARTISTS" | "DISCOGS_ARTIST_NAME" => Field::Artists,
                    "DISCOGS_ALBUM_ARTISTS" => Field::AlbumArtist,
                    "DISCOGS_RELEASED" => Field::Date,
                    "STYLE" => Field::Genre,
                    _ => continue,
                };
                split(&f.content).iter().for_each(|v| meta.add(field, v));
            }
            Frame::Comment(f) if f.description.is_empty() => meta.add(Field::Comment, &f.content),
            Frame::Picture(f) => meta.add_picture(&f.picture, keep),
            _ => {}
        }
    }
    meta
}

fn ape_meta(tag: &ApeTag, keep: bool) -> Meta {
    let mut meta = Meta::default();
    for item in tag {
        let key = item.key().to_ascii_uppercase();
        match item.value() {
            ItemValue::Text(text) => {
                let field = match key.as_str() {
                    "TITLE" => Field::Title,
                    "ARTIST" => Field::Artist,
                    "ARTISTS" => Field::Artists,
                    "ALBUM ARTIST" => Field::AlbumArtist,
                    "ALBUM" => Field::Album,
                    "TRACK" => Field::Track,
                    "DISC" | "DISCNUMBER" => Field::Disc,
                    "YEAR" => Field::Date,
                    "GENRE" => Field::Genre,
                    "COMMENT" => Field::Comment,
                    _ => continue,
                };
                text.split('\0').for_each(|v| meta.add(field, v));
            }
            // A description, a NUL, then the image.
            ItemValue::Binary(data) if key == "COVER ART (FRONT)" => {
                let start = data.iter().position(|&b| b == 0).map_or(0, |i| i + 1);
                let image = &data[start..];
                if let Ok(format) = image::guess_format(image) {
                    meta.add_image(image, format.to_mime_type(), keep);
                }
            }
            _ => {}
        }
    }
    meta
}

/// MP4, RIFF, AIFF and ID3v1 tags, through lofty's common names.
fn generic_meta(tag: &Tag, keep: bool) -> Meta {
    let mut meta = Meta::default();
    for (key, field) in [
        (ItemKey::TrackTitle, Field::Title),
        (ItemKey::TrackArtist, Field::Artist),
        (ItemKey::TrackArtists, Field::Artists),
        (ItemKey::AlbumArtist, Field::AlbumArtist),
        (ItemKey::AlbumTitle, Field::Album),
        (ItemKey::TrackNumber, Field::Track),
        (ItemKey::DiscNumber, Field::Disc),
        (ItemKey::Year, Field::Date),
        (ItemKey::RecordingDate, Field::Date),
        (ItemKey::Genre, Field::Genre),
        (ItemKey::Comment, Field::Comment),
    ] {
        tag.get_strings(key).for_each(|v| meta.add(field, v));
    }
    tag.pictures()
        .iter()
        .for_each(|p| meta.add_picture(p, keep));
    meta
}

/// ID3v1, with its numbered genre named as music-metadata names it.
fn id3v1_meta(tag: &Id3v1Tag, keep: bool) -> Meta {
    let mut meta = generic_meta(&Tag::from(tag.clone()), keep);
    meta.genre = tag
        .genre
        .and_then(|i| GENRES.get(usize::from(i)))
        .map(|g| g.to_string())
        .into_iter()
        .collect();
    meta
}

/// MP4. The old `gnre` atom holds a number, one above ID3's.
fn ilst_meta(tag: &Ilst, keep: bool) -> Meta {
    const GENRE: AtomIdent<'static> = AtomIdent::Fourcc(*b"\xa9gen");
    const NUMBERED: AtomIdent<'static> = AtomIdent::Fourcc(*b"gnre");
    let mut meta = generic_meta(&Tag::from(tag.clone()), keep);
    if tag.get(&NUMBERED).is_none() {
        return meta;
    }
    // Both kinds of atom, in the file's order.
    meta.genre.clear();
    for atom in tag {
        for data in atom.data() {
            match data {
                AtomData::UTF8(name) if *atom.ident() == GENRE => meta.add(Field::Genre, name),
                AtomData::Unknown { data, .. } if *atom.ident() == NUMBERED => {
                    let number = data.get(1).and_then(|&n| usize::from(n).checked_sub(1));
                    if let Some(name) = number.and_then(|i| GENRES.get(i)) {
                        meta.add(Field::Genre, name);
                    }
                }
                _ => {}
            }
        }
    }
    meta
}

fn kind_of(path: &Path) -> Option<FileType> {
    Probe::open(path).ok()?.guess_file_type().ok()?.file_type()
}

/// Every tag of the file merged, best first, and the length in seconds.
fn parse(path: &Path, kind: FileType, mode: ParsingMode, keep: bool) -> Option<(Meta, f64)> {
    let mut file = BufReader::new(File::open(path).ok()?);
    let options = ParseOptions::new().parsing_mode(mode);
    let mut meta = Meta::default();
    macro_rules! read {
        ($t:ty) => {
            <$t>::read_from(&mut file, options).ok()?
        };
    }
    macro_rules! fill {
        ($tag:expr, $how:expr) => {
            if let Some(tag) = $tag {
                meta.fill($how(tag, keep));
            }
        };
    }
    let generic = |tag: Tag, keep| generic_meta(&tag, keep);
    let id3 = |tag: &Id3v2Tag, keep| id3v2_meta(tag, path, keep);
    let vorbis =
        |tag: &VorbisComments| vorbis_meta(tag.items(), tag.pictures().iter().map(|p| &p.0), keep);
    let seconds = match kind {
        FileType::Flac => {
            let f = read!(FlacFile);
            meta = vorbis_meta(
                f.vorbis_comments()
                    .into_iter()
                    .flat_map(VorbisComments::items),
                f.pictures().iter().map(|p| &p.0).chain(
                    f.vorbis_comments()
                        .into_iter()
                        .flat_map(|t| t.pictures().iter().map(|p| &p.0)),
                ),
                keep,
            );
            fill!(f.id3v2(), id3);
            f.properties().duration()
        }
        FileType::Opus => {
            let f = read!(OpusFile);
            meta = vorbis(f.vorbis_comments());
            f.properties().duration()
        }
        FileType::Vorbis => {
            let f = read!(VorbisFile);
            meta = vorbis(f.vorbis_comments());
            f.properties().duration()
        }
        FileType::Mpeg => {
            let f = read!(MpegFile);
            fill!(f.ape(), ape_meta);
            fill!(f.id3v2(), id3);
            fill!(f.id3v1(), id3v1_meta);
            f.properties().duration()
        }
        FileType::Aac => {
            let f = read!(AacFile);
            fill!(f.id3v2(), id3);
            fill!(f.id3v1(), id3v1_meta);
            f.properties().duration()
        }
        FileType::Mp4 => {
            // Converting would rename a `gnre` genre in lofty's words.
            let options = ParseOptions::new()
                .parsing_mode(mode)
                .implicit_conversions(false);
            let f = Mp4File::read_from(&mut file, options).ok()?;
            fill!(f.ilst(), ilst_meta);
            f.properties().duration()
        }
        FileType::Wav => {
            let f = read!(WavFile);
            fill!(f.id3v2(), id3);
            fill!(f.riff_info().cloned().map(Tag::from), generic);
            f.properties().duration()
        }
        FileType::Aiff => {
            let f = read!(AiffFile);
            fill!(f.id3v2(), id3);
            fill!(f.text_chunks().cloned().map(Tag::from), generic);
            f.properties().duration()
        }
        _ => return None,
    };
    Some((meta, seconds.as_secs_f64()))
}

/// The metadata blocks of a FLAC file that lofty rejects for a damaged block:
/// whatever comes before the damage is still good.
fn damaged_flac(path: &Path, keep: bool) -> Option<(Meta, f64)> {
    let mut file = BufReader::new(File::open(path).ok()?);
    let mut head = [0; 4];
    file.read_exact(&mut head).ok()?;
    if &head != b"fLaC" {
        return None;
    }
    let mut meta = Meta::default();
    let mut seconds = 0.0;
    while file.read_exact(&mut head).is_ok() {
        let (kind, last) = (head[0] & 0x7f, head[0] & 0x80 != 0);
        let length = u32::from_be_bytes([0, head[1], head[2], head[3]]) as usize;
        if kind > 6 {
            break;
        }
        let mut block = vec![0; length];
        if file.read_exact(&mut block).is_err() {
            break;
        }
        match kind {
            // STREAMINFO: 20 bits of rate, 36 of sample count.
            0 if length >= 18 => {
                let bits = u64::from_be_bytes(block[10..18].try_into().ok()?);
                let rate = bits >> 44;
                if rate > 0 {
                    seconds = (bits & 0xF_FFFF_FFFF) as f64 / rate as f64;
                }
            }
            4 => flac_comments(&block, &mut meta),
            6 => {
                if let Ok((picture, _)) =
                    Picture::from_flac_bytes(&block, false, ParsingMode::Relaxed)
                {
                    meta.add_picture(&picture, keep);
                }
            }
            _ => {}
        }
        if last {
            break;
        }
    }
    Some((meta, seconds))
}

fn flac_comments(block: &[u8], meta: &mut Meta) {
    let mut rest = block;
    let mut next = |length: Option<usize>| -> Option<&[u8]> {
        let length = match length {
            Some(n) => n,
            None => {
                let (bytes, tail) = rest.split_first_chunk::<4>()?;
                rest = tail;
                u32::from_le_bytes(*bytes) as usize
            }
        };
        let (value, tail) = rest.split_at_checked(length)?;
        rest = tail;
        Some(value)
    };
    // The vendor string, then the number of comments.
    if next(None).is_none() || next(Some(4)).is_none() {
        return;
    }
    while let Some(comment) = next(None) {
        let comment = String::from_utf8_lossy(comment);
        if let Some((key, value)) = comment.split_once('=')
            && let Some(field) = vorbis_field(key)
        {
            meta.add(field, value);
        }
    }
}

fn read_meta(path: &Path, keep_picture: bool) -> Option<(Meta, f64)> {
    read_as_kind(path, kind_of(path)?, keep_picture)
}

fn read_as_kind(path: &Path, kind: FileType, keep_picture: bool) -> Option<(Meta, f64)> {
    parse(path, kind, ParsingMode::BestAttempt, keep_picture)
        .or_else(|| parse(path, kind, ParsingMode::Relaxed, keep_picture))
        .or_else(|| damaged_flac(path, keep_picture).filter(|_| kind == FileType::Flac))
}

/// Reads a file for the scan. An unreadable one gives empty tags, so that it is
/// still listed under its file name.
pub fn read_raw(path: &Path) -> RawTags {
    let Some((meta, seconds)) = read_meta(path, false) else {
        return RawTags::default();
    };
    RawTags {
        artist: meta.artist_or_artists(),
        title: meta.title,
        album_artist: meta.album_artist,
        album: meta.album,
        track: meta.track,
        disc: meta.disc,
        year: meta.year.and_then(|y| i32::try_from(y).ok()),
        genre: (!meta.genre.is_empty()).then(|| meta.genre.join(", ")),
        duration: seconds.round() as u32,
        art_fp: meta.art_fp,
    }
}

/// The picture [`read_raw`] fingerprinted, and its MIME type.
pub fn read_picture(path: &Path) -> Option<(Vec<u8>, String)> {
    read_meta(path, true)?.0.picture
}

/// The values the tag editor shows (`readTags`). Absent is empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EditableTags {
    pub title: String,
    pub artist: String,
    pub album_artist: String,
    pub album: String,
    pub year: String,
    pub track: String,
    pub disc: String,
    /// Every value, joined with ", ".
    pub genre: String,
    pub comment: String,
    pub has_cover: bool,
}

pub fn read_tags(path: &Path) -> io::Result<EditableTags> {
    File::open(path)?;
    let (meta, _) = read_meta(path, false).ok_or_else(|| invalid("the tags cannot be read"))?;
    Ok(editable(&meta))
}

fn editable(meta: &Meta) -> EditableTags {
    let count = |n: Option<u32>| n.map_or_else(String::new, |n| n.to_string());
    let text = |v: &Option<String>| v.clone().unwrap_or_default();
    EditableTags {
        artist: meta.artist_or_artists().unwrap_or_default(),
        title: text(&meta.title),
        album_artist: text(&meta.album_artist),
        album: text(&meta.album),
        year: count(meta.year),
        track: count(meta.track),
        disc: count(meta.disc),
        genre: meta.genre.join(", "),
        comment: text(&meta.comment),
        has_cover: meta.art_fp.is_some(),
    }
}

// ---- Writing --------------------------------------------------------------

/// Only the fields that are `Some` are written.
#[derive(Clone, Debug, Default)]
pub struct TagPatch {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album_artist: Option<String>,
    pub album: Option<String>,
    /// Empty removes the value, as for the number fields below.
    pub year: Option<String>,
    pub track: Option<String>,
    pub disc: Option<String>,
    /// Comma-separated, stored as multiple values.
    pub genre: Option<String>,
    pub comment: Option<String>,
    /// `Some(None)` removes the cover.
    pub cover: Option<Option<PathBuf>>,
}

const WRITABLE: [&str; 9] = [
    "mp3", "flac", "m4a", "aac", "ogg", "opus", "wav", "aiff", "aif",
];

/// A patch with every value checked. `Some(None)` removes a field.
pub(crate) struct Change {
    pub title: Option<Option<String>>,
    pub artist: Option<Option<String>>,
    pub album_artist: Option<Option<String>>,
    pub album: Option<Option<String>>,
    pub year: Option<Option<u32>>,
    pub track: Option<Option<u32>>,
    pub disc: Option<Option<u32>>,
    pub genre: Option<Vec<String>>,
    pub comment: Option<Option<String>>,
    pub cover: Option<Option<Picture>>,
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

impl Change {
    fn new(patch: &TagPatch) -> io::Result<Self> {
        let text = |v: &Option<String>| {
            v.as_ref()
                .map(|s| Some(s.clone()).filter(|s| !s.is_empty()))
        };
        let count = |v: &Option<String>, name: &str, max: u32| -> io::Result<Option<Option<u32>>> {
            let Some(v) = v else { return Ok(None) };
            match js_trim(v) {
                "" | "0" => Ok(Some(None)),
                v => match v.parse() {
                    Ok(n) if n <= max => Ok(Some(Some(n))),
                    _ => Err(invalid(format!("{name} is not a number: {v}"))),
                },
            }
        };
        let cover = match &patch.cover {
            None => None,
            Some(None) => Some(None),
            Some(Some(file)) => Some(Some(picture(file)?)),
        };
        Ok(Self {
            title: text(&patch.title),
            artist: text(&patch.artist),
            album_artist: text(&patch.album_artist),
            album: text(&patch.album),
            year: count(&patch.year, "year", 9999)?,
            track: count(&patch.track, "track", u32::from(u16::MAX))?,
            disc: count(&patch.disc, "disc", u32::from(u16::MAX))?,
            genre: patch.genre.as_ref().map(|g| {
                g.split(',')
                    .map(js_trim)
                    .filter(|g| !g.is_empty())
                    .map(str::to_string)
                    .collect()
            }),
            comment: text(&patch.comment),
            cover,
        })
    }
}

impl Change {
    /// Forgets the values the file already shows. An editor sends every field
    /// back, and rewriting one the user did not touch could change what it
    /// says: the artist shown for a "/" list is only its first name.
    fn drop_unchanged(&mut self, now: &EditableTags) {
        let text = |field: &mut Option<Option<String>>, now: &str| {
            if field
                .as_ref()
                .is_some_and(|v| js_trim(v.as_deref().unwrap_or_default()) == now)
            {
                *field = None;
            }
        };
        let count = |field: &mut Option<Option<u32>>, now: &str| {
            if field.is_some_and(|v| v.map_or_else(String::new, |n| n.to_string()) == now) {
                *field = None;
            }
        };
        text(&mut self.title, &now.title);
        text(&mut self.artist, &now.artist);
        text(&mut self.album_artist, &now.album_artist);
        text(&mut self.album, &now.album);
        // A text box hands line breaks back as "\n".
        let lines = |s: &str| s.replace("\r\n", "\n").replace('\r', "\n");
        if let Some(comment) = &self.comment
            && lines(js_trim(comment.as_deref().unwrap_or_default())) == lines(&now.comment)
        {
            self.comment = None;
        }
        count(&mut self.year, &now.year);
        count(&mut self.track, &now.track);
        count(&mut self.disc, &now.disc);
        if self
            .genre
            .as_ref()
            .is_some_and(|g| g.join(", ") == now.genre)
        {
            self.genre = None;
        }
    }

    fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.artist.is_none()
            && self.album_artist.is_none()
            && self.album.is_none()
            && self.year.is_none()
            && self.track.is_none()
            && self.disc.is_none()
            && self.genre.is_none()
            && self.comment.is_none()
            && self.cover.is_none()
    }

    /// Whether a written file reads back as asked.
    fn applied(&self, after: &Meta) -> bool {
        let text = |want: &Option<Option<String>>, got: &Option<String>| {
            want.as_ref().is_none_or(|want| {
                let want = want.as_deref().map(js_trim).filter(|w| !w.is_empty());
                want == got.as_deref()
            })
        };
        let count = |want: Option<Option<u32>>, got: Option<u32>| {
            want.is_none_or(|want| want.filter(|&n| n > 0) == got)
        };
        // An old tag keeps "A/B" as one value that reads as two.
        let names = |list: &[String]| -> Vec<String> {
            list.iter()
                .flat_map(|g| g.split('/'))
                .map(|g| js_trim(g).to_string())
                .collect()
        };
        text(&self.title, &after.title)
            && text(&self.artist, &after.artist)
            && text(&self.album_artist, &after.album_artist)
            && text(&self.album, &after.album)
            // A removed year can still show from DISCOGS_RELEASED, and STYLE
            // adds to the genres: neither is the field being edited.
            && (self.year == Some(None) || count(self.year, after.year))
            && count(self.track, after.track)
            && count(self.disc, after.disc)
            && self.genre.as_ref().is_none_or(|g| {
                let read = names(&after.genre);
                names(g).iter().all(|name| read.contains(name))
            })
            && self.cover.as_ref().is_none_or(|cover| {
                cover.as_ref().map(|p| art::fingerprint(p.data())) == after.art_fp
            })
    }
}

fn picture(file: &Path) -> io::Result<Picture> {
    let data = std::fs::read(file)?;
    let mime = match image::guess_format(&data) {
        Ok(image::ImageFormat::Jpeg) => MimeType::Jpeg,
        Ok(image::ImageFormat::Png) => MimeType::Png,
        Ok(image::ImageFormat::Gif) => MimeType::Gif,
        Ok(image::ImageFormat::Bmp) => MimeType::Bmp,
        Ok(image::ImageFormat::WebP) => MimeType::from_str("image/webp"),
        _ => return Err(invalid("the cover is not an image")),
    };
    Ok(Picture::unchecked(data)
        .pic_type(PictureType::CoverFront)
        .mime_type(mime)
        .build())
}

fn vorbis(tag: &mut VorbisComments, c: &Change) {
    // `VorbisComments::remove` matches case; field names do not.
    let remove = |tag: &mut VorbisComments, keys: &[&str]| {
        let items: Vec<(String, String)> = tag.take_items().collect();
        for (k, v) in items {
            if !keys.iter().any(|x| k.eq_ignore_ascii_case(x)) {
                tag.push(k, v);
            }
        }
    };
    let set = |tag: &mut VorbisComments, keys: &[&str], value: Option<String>| {
        remove(tag, keys);
        if let Some(v) = value {
            tag.push(keys[0].to_string(), v);
        }
    };
    if let Some(v) = &c.title {
        set(tag, &["TITLE"], v.clone());
    }
    if let Some(v) = &c.artist {
        set(tag, &["ARTIST"], v.clone());
    }
    if let Some(v) = &c.album_artist {
        set(tag, &["ALBUMARTIST", "ALBUM ARTIST"], v.clone());
    }
    if let Some(v) = &c.album {
        set(tag, &["ALBUM"], v.clone());
    }
    if let Some(v) = c.year {
        set(tag, &["DATE", "YEAR"], v.map(|n| n.to_string()));
    }
    for (value, key, alias, total) in [
        (c.track, "TRACKNUMBER", "TRACKNUM", "TRACKTOTAL"),
        (c.disc, "DISCNUMBER", "DISC", "DISCTOTAL"),
    ] {
        let Some(value) = value else { continue };
        // Keep the total of a "3/12" value.
        let of = tag
            .get(key)
            .and_then(|v| v.split_once('/'))
            .map(|(_, of)| of.to_string());
        if let Some(of) = of
            && tag.get(total).is_none()
        {
            tag.push(total.to_string(), of);
        }
        set(tag, &[key, alias], value.map(|n| n.to_string()));
    }
    if let Some(genres) = &c.genre {
        remove(tag, &["GENRE"]);
        for g in genres {
            tag.push("GENRE".to_string(), g.clone());
        }
    }
    if let Some(v) = &c.comment {
        set(tag, &["COMMENT", "DESCRIPTION"], v.clone());
    }
}

fn remove_pictures(tag: &mut impl OggPictureStorage) {
    let types: Vec<PictureType> = tag.pictures().iter().map(|(p, _)| p.pic_type()).collect();
    for t in types {
        tag.remove_picture_type(t);
    }
}

/// Replaces every picture in `tag` with the patch's, if it has one.
fn set_cover(tag: &mut impl OggPictureStorage, cover: Option<&Picture>) -> io::Result<()> {
    remove_pictures(tag);
    if let Some(picture) = cover {
        tag.insert_picture(picture.clone(), None)
            .map_err(io::Error::other)?;
    }
    Ok(())
}

fn ilst(tag: &mut Ilst, c: &Change) {
    const ALBUM_ARTIST: AtomIdent<'static> = AtomIdent::Fourcc(*b"aART");
    const GENRE: AtomIdent<'static> = AtomIdent::Fourcc(*b"\xa9gen");
    const GENRE_ID: AtomIdent<'static> = AtomIdent::Fourcc(*b"gnre");
    macro_rules! accessor {
        ($value:expr, $set:ident, $remove:ident) => {
            match $value {
                Some(Some(v)) => tag.$set(v),
                Some(None) => tag.$remove(),
                None => {}
            }
        };
    }
    accessor!(c.title.clone(), set_title, remove_title);
    accessor!(c.artist.clone(), set_artist, remove_artist);
    accessor!(c.album.clone(), set_album, remove_album);
    accessor!(c.track, set_track, remove_track);
    accessor!(c.disc, set_disk, remove_disk);
    accessor!(c.comment.clone(), set_comment, remove_comment);
    if let Some(v) = &c.album_artist {
        tag.remove(&ALBUM_ARTIST).for_each(drop);
        if let Some(v) = v {
            tag.insert(Atom::new(ALBUM_ARTIST, AtomData::UTF8(v.clone())));
        }
    }
    if let Some(v) = c.year {
        const DAY: AtomIdent<'static> = AtomIdent::Fourcc(*b"\xa9day");
        tag.remove(&DAY).for_each(drop);
        if let Some(v) = v {
            tag.insert(Atom::new(DAY, AtomData::UTF8(v.to_string())));
        }
    }
    if let Some(genres) = &c.genre {
        tag.remove(&GENRE).for_each(drop);
        tag.remove(&GENRE_ID).for_each(drop);
        let data = genres.iter().cloned().map(AtomData::UTF8).collect();
        if let Some(atom) = Atom::from_collection(GENRE, data) {
            tag.insert(atom);
        }
    }
    if let Some(cover) = &c.cover {
        tag.remove_pictures();
        if let Some(picture) = cover {
            tag.insert_picture(picture.clone());
        }
    }
}

/// Writes the patch into the file, leaving every other tag as it was. A value
/// equal to what the file already shows is not rewritten.
///
/// The change is made to a copy beside the file, checked, and only then renamed
/// over it: on any failure the file is untouched. Permissions and the creation
/// date are kept.
pub fn write_tags(path: &Path, patch: &TagPatch) -> io::Result<()> {
    write_with(path, patch, apply)
}

/// A copy being edited, removed unless it took the original's place.
struct Draft(PathBuf);

impl Drop for Draft {
    fn drop(&mut self) {
        // Already gone once renamed.
        let _ = fs::remove_file(&self.0);
    }
}

type Writer = fn(&Path, FileType, &Change) -> io::Result<()>;

fn write_with(path: &Path, patch: &TagPatch, writer: Writer) -> io::Result<()> {
    let supported = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| WRITABLE.iter().any(|x| e.eq_ignore_ascii_case(x)));
    if !supported {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "tags cannot be written to this format",
        ));
    }
    let mut change = Change::new(patch)?;
    // A link stays a link: the file it points at is the one rewritten.
    let path = fs::canonicalize(path)?;
    let original = fs::metadata(&path)?;
    let kind = kind_of(&path).ok_or_else(|| invalid("the tags cannot be read"))?;
    let (before, _) =
        read_as_kind(&path, kind, false).ok_or_else(|| invalid("the tags cannot be read"))?;
    change.drop_unchanged(&editable(&before));
    if change.is_empty() {
        return Ok(());
    }

    static DRAFTS: AtomicU32 = AtomicU32::new(0);
    let n = DRAFTS.fetch_add(1, Ordering::Relaxed);
    let folder = path.parent().ok_or_else(|| invalid("not a file"))?;
    let draft = Draft(folder.join(format!(".mp-tag-{}-{n}.tmp", std::process::id())));
    fs::copy(&path, &draft.0)?;
    writer(&draft.0, kind, &change)?;

    guard::check(kind, &fs::read(&path)?, &fs::read(&draft.0)?, &change)?;
    let written = read_as_kind(&draft.0, kind, false);
    if !written.is_some_and(|(after, _)| change.applied(&after)) {
        return Err(raw::refuse("the new values would not read back as typed"));
    }

    let file = File::options().write(true).open(&draft.0)?;
    file.set_times(FileTimes::new().set_created(original.created()?))?;
    file.set_permissions(original.permissions())?;
    file.sync_all()?;
    fs::rename(&draft.0, &path)
}

/// Errors from lofty, without losing their cause.
fn lofty_error(e: impl std::error::Error + Send + Sync + 'static) -> io::Error {
    io::Error::other(e)
}

fn writing_options() -> ParseOptions {
    ParseOptions::new().implicit_conversions(false)
}

fn read_as<T: AudioFile>(file: &mut File) -> io::Result<T> {
    file.rewind()?;
    T::read_from(file, writing_options()).map_err(lofty_error)
}

/// Edits the file at `path`, which is a copy.
fn apply(path: &Path, kind: FileType, change: &Change) -> io::Result<()> {
    // ID3, RIFF and FLAC are edited by hand, so that nothing is lost on the way.
    match kind {
        FileType::Mpeg | FileType::Aac => {
            return fs::write(path, raw::edit_stream(&fs::read(path)?, change)?);
        }
        FileType::Wav | FileType::Aiff => {
            return fs::write(path, raw::edit_form(&fs::read(path)?, change)?);
        }
        FileType::Flac => return fs::write(path, raw::edit_flac(&fs::read(path)?, change)?),
        _ => {}
    }
    let mut file = File::options().read(true).write(true).open(path)?;

    macro_rules! save {
        ($tagged:expr) => {{
            file.rewind()?;
            $tagged
                .save_to(&mut file, WriteOptions::new())
                .map_err(lofty_error)
        }};
    }
    macro_rules! vorbis_file {
        ($t:ty) => {{
            let mut tagged: $t = read_as(&mut file)?;
            let tag = tagged.vorbis_comments_mut();
            vorbis(tag, change);
            if let Some(cover) = &change.cover {
                set_cover(tag, cover.as_ref())?;
            }
            save!(tagged)
        }};
    }

    match kind {
        FileType::Opus => vorbis_file!(OpusFile),
        FileType::Vorbis => vorbis_file!(VorbisFile),
        FileType::Mp4 => {
            let mut tagged: Mp4File = read_as(&mut file)?;
            if tagged.ilst().is_none() {
                tagged.set_ilst(Ilst::default());
            }
            if let Some(tag) = tagged.ilst_mut() {
                ilst(tag, change);
            }
            save!(tagged)
        }
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "the file's content is not a supported format",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2.3 tag holding a private frame nothing here reads, then stand-in audio.
    fn file(dir: &Path) -> PathBuf {
        let mut frames = Vec::new();
        for (id, body) in [("TIT2", &b"\0Old"[..]), ("PRIV", b"owner\0\x01\x02\x03")] {
            frames.extend(id.as_bytes());
            frames.extend((body.len() as u32).to_be_bytes());
            frames.extend([0, 0]);
            frames.extend(body);
        }
        let mut bytes = b"ID3\x03\0\0\0\0\0".to_vec();
        bytes.push(frames.len() as u8);
        bytes.extend(frames);
        // Silent MPEG-1 layer III frames, 128 kbit/s at 44.1 kHz.
        for _ in 0..4 {
            bytes.extend([0xff, 0xfb, 0x90, 0x00]);
            bytes.extend([0; 413]);
        }
        let path = dir.join("a.mp3");
        fs::write(&path, bytes).expect("write");
        path
    }

    fn title(text: &str) -> TagPatch {
        TagPatch {
            title: Some(text.into()),
            ..TagPatch::default()
        }
    }

    /// Runs a write that must fail, and returns why. The file must be as it
    /// was, with nothing left beside it.
    fn refused(writer: Writer) -> String {
        let dir = tempfile::tempdir().expect("temp");
        let path = file(dir.path());
        let bytes = fs::read(&path).expect("read");
        let error = write_with(&path, &title("New"), writer).expect_err("refused");
        assert_eq!(fs::read(&path).expect("read"), bytes);
        assert_eq!(fs::read_dir(dir.path()).expect("list").count(), 1);
        error.to_string()
    }

    #[test]
    fn a_good_write_goes_through() {
        let dir = tempfile::tempdir().expect("temp");
        let path = file(dir.path());
        write_with(&path, &title("New"), apply).expect("write");
        assert_eq!(read_tags(&path).expect("read").title, "New");
    }

    #[test]
    fn the_new_file_takes_the_old_ones_mode_and_creation_date() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().expect("temp");
        let path = file(dir.path());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).expect("mode");
        let created = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        File::options()
            .write(true)
            .open(&path)
            .and_then(|f| f.set_times(FileTimes::new().set_created(created)))
            .expect("date");
        // A copy that kept neither, as on a disk that cannot clone files.
        write_with(&path, &title("New"), |draft, kind, change| {
            apply(draft, kind, change)?;
            let bytes = fs::read(draft)?;
            fs::remove_file(draft)?;
            fs::write(draft, bytes)
        })
        .expect("write");
        let meta = fs::metadata(&path).expect("meta");
        assert_eq!(meta.created().expect("created"), created);
        assert_eq!(meta.permissions().mode() & 0o777, 0o640);
    }

    #[test]
    fn a_write_that_loses_a_frame_is_refused() {
        // Only the byte comparison can see this: nothing reads a PRIV frame.
        let why = refused(|path, kind, change| {
            apply(path, kind, change)?;
            let mut bytes = fs::read(path)?;
            let at = bytes.windows(4).position(|w| w == b"PRIV").expect("there");
            bytes[at..at + 4].copy_from_slice(&[0; 4]);
            fs::write(path, bytes)
        });
        assert!(why.contains("PRIV"), "{why}");
    }

    #[test]
    fn a_write_that_touches_the_audio_is_refused() {
        refused(|path, kind, change| {
            apply(path, kind, change)?;
            let mut bytes = fs::read(path)?;
            *bytes.last_mut().expect("audio") ^= 1;
            fs::write(path, bytes)
        });
    }

    #[test]
    fn a_write_that_does_not_take_is_refused() {
        refused(|_, _, _| Ok(()));
    }

    #[test]
    fn a_write_that_fails_halfway_leaves_the_file_alone() {
        let why = refused(|path, _, _| {
            fs::write(path, b"half")?;
            Err(io::Error::other("disk full"))
        });
        assert_eq!(why, "disk full");
    }

    /// A file ffmpeg made, with an artist nothing below edits.
    fn made(dir: &Path, ext: &str) -> PathBuf {
        let path = dir.join(format!("a.{ext}"));
        let codec: &[&str] = match ext {
            "opus" => &["-c:a", "libopus"],
            "ogg" => &["-c:a", "vorbis", "-strict", "experimental", "-ac", "2"],
            _ => &[],
        };
        let status = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "sine=duration=1"])
            .args(codec)
            .args(["-metadata", "artist=Keep", "-metadata", "title=Old"])
            .arg(&path)
            .status()
            .expect("ffmpeg");
        assert!(status.success());
        path
    }

    /// Changes the bytes of a draft after a proper write.
    fn sabotage(
        draft: &Path,
        kind: FileType,
        change: &Change,
        harm: fn(&mut Vec<u8>),
    ) -> io::Result<()> {
        apply(draft, kind, change)?;
        let mut bytes = fs::read(draft)?;
        harm(&mut bytes);
        fs::write(draft, bytes)
    }

    fn at(bytes: &[u8], what: &[u8]) -> usize {
        bytes
            .windows(what.len())
            .position(|w| w == what)
            .expect("in the file")
    }

    /// The write must be refused, naming `what`, and change nothing.
    fn caught(ext: &str, writer: Writer, what: &str) {
        let dir = tempfile::tempdir().expect("temp");
        let path = made(dir.path(), ext);
        let bytes = fs::read(&path).expect("read");
        let why = write_with(&path, &title("New"), writer)
            .expect_err("refused")
            .to_string();
        assert!(why.contains(what), "{ext}: {why}");
        assert_eq!(fs::read(&path).expect("read"), bytes, "{ext}");
    }

    macro_rules! harmed {
        ($harm:expr) => {
            |draft: &Path, kind: FileType, change: &Change| sabotage(draft, kind, change, $harm)
        };
    }

    #[test]
    fn a_damaging_flac_write_is_refused() {
        let audio = harmed!(|b| *b.last_mut().expect("audio") ^= 1);
        caught("flac", audio, "the audio");
        let comment = harmed!(|b| {
            let i = at(b, b"=Keep");
            b[i + 4] = b't';
        });
        caught("flac", comment, "ARTIST comment");
        // The sample rate in STREAMINFO.
        caught("flac", harmed!(|b| b[18] ^= 1), "metadata block");
        let tag = harmed!(|b| {
            b.splice(0..0, *b"ID3\x04\0\0\0\0\0\0");
        });
        caught("flac", tag, "in front of the audio");
    }

    #[test]
    fn a_damaging_ogg_or_opus_write_is_refused() {
        for ext in ["ogg", "opus"] {
            let comment = harmed!(|b| {
                let i = at(b, b"=Keep");
                b[i + 4] = b't';
            });
            caught(ext, comment, "ARTIST comment");
            let audio = harmed!(|b| *b.last_mut().expect("audio") ^= 1);
            caught(ext, audio, "the audio");
        }
    }

    /// As found in 242 files of a real library.
    #[test]
    fn an_opus_file_with_a_stray_framing_bit_is_written() {
        let dir = tempfile::tempdir().expect("temp");
        let path = made(dir.path(), "opus");
        let mut bytes = fs::read(&path).expect("read");
        // The comments are the whole second page: add a byte to its packet.
        let page = 1 + at(&bytes[1..], b"OggS");
        let segments = usize::from(bytes[page + 26]);
        let last = page + 26 + segments;
        let end = page
            + 27
            + segments
            + bytes[page + 27..=last]
                .iter()
                .map(|&n| usize::from(n))
                .sum::<usize>();
        assert!(bytes[last] < 254);
        bytes[last] += 1;
        bytes.insert(end, 1);
        // The page's checksum covers the new byte.
        bytes[page + 22..page + 26].fill(0);
        let crc = ogg_crc(&bytes[page..=end]);
        bytes[page + 22..page + 26].copy_from_slice(&crc.to_le_bytes());
        fs::write(&path, bytes).expect("write");
        write_with(&path, &title("New"), apply).expect("write");
        assert_eq!(read_tags(&path).expect("read").title, "New");
    }

    fn ogg_crc(page: &[u8]) -> u32 {
        page.iter().fold(0, |crc, &byte| {
            (0..8).fold(crc ^ u32::from(byte) << 24, |c, _| {
                if c & 0x8000_0000 != 0 {
                    c << 1 ^ 0x04c1_1db7
                } else {
                    c << 1
                }
            })
        })
    }

    #[test]
    fn a_damaging_mp4_write_is_refused() {
        let item = harmed!(|b| {
            let i = at(b, b"Keep");
            b[i] = b'J';
        });
        caught("m4a", item, "item");
        let audio = harmed!(|b| {
            let i = at(b, b"mdat");
            b[i + 40] ^= 1;
        });
        caught("m4a", audio, "the audio");
        // The first chunk offset: past the name, version and count.
        let offset = harmed!(|b| {
            let i = at(b, b"stco");
            b[i + 15] ^= 1;
        });
        caught("m4a", offset, "where its audio starts");
    }

    #[test]
    fn a_damaging_wav_write_is_refused() {
        let audio = harmed!(|b| {
            let i = at(b, b"data");
            b[i + 100] ^= 1;
        });
        caught("wav", audio, "a chunk");
    }
}

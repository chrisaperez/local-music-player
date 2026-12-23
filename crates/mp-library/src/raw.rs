//! The containers' own layout, read and edited byte by byte: ID3v2 frames,
//! ID3v1, APE, Lyrics3, the chunks of WAV and AIFF and the blocks of FLAC. Whatever is not edited
//! is copied as it is, so nothing depends on what a tag library understands.

use std::borrow::Cow;
use std::fs::File;
use std::io::{self, Read as _, Seek, SeekFrom};
use std::path::Path;

use crate::genres::GENRES;
use crate::tags::Change;

pub(crate) fn refuse(why: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("{why}, so the file was left as it was"))
}

fn damaged() -> io::Error {
    refuse("the tag is damaged and cannot be rewritten safely")
}

/// How far into a file a tag preceded by junk is looked for.
const JUNK: usize = 1 << 16;

// ---- ID3v2 ----------------------------------------------------------------

#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Frame {
    /// Three characters in ID3v2.2, padded with a zero.
    pub id: [u8; 4],
    pub flags: u16,
    pub body: Vec<u8>,
}

impl Frame {
    /// The body without the grouping byte, length indicator and
    /// unsynchronisation. `None` when compressed or encrypted.
    pub fn payload(&self, major: u8) -> Option<Cow<'_, [u8]>> {
        let (group, packed, unsync, length) = match major {
            3 => (0x20, 0xc0, 0, 0),
            4 => (0x40, 0x0c, 0x02, 0x01),
            _ => (0, 0, 0, 0),
        };
        if self.flags & packed != 0 {
            return None;
        }
        let mut body = self.body.as_slice();
        if self.flags & group != 0 {
            body = body.get(1..)?;
        }
        if self.flags & length != 0 {
            body = body.get(4..)?;
        }
        Some(if self.flags & unsync != 0 {
            Cow::Owned(deunsync(body))
        } else {
            Cow::Borrowed(body)
        })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Id3 {
    pub major: u8,
    flags: u8,
    pub frames: Vec<Frame>,
    /// Bytes the tag took in the file, header and footer included.
    size: usize,
    /// Set when something in the tag could not be read as a frame: it can
    /// still be read up to there, but rewriting it would lose the rest.
    broken: bool,
}

fn deunsync(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut after_ff = false;
    for &b in data {
        if !(after_ff && b == 0) {
            out.push(b);
        }
        after_ff = b == 0xff;
    }
    out
}

fn synchsafe(bytes: &[u8]) -> Option<usize> {
    bytes
        .iter()
        .try_fold(0, |n, &b| (b < 0x80).then_some(n << 7 | usize::from(b)))
}

fn to_synchsafe(n: usize) -> [u8; 4] {
    [21, 14, 7, 0].map(|s| (n >> s & 0x7f) as u8)
}

/// The size of the whole tag whose header starts `data`.
fn tag_size(data: &[u8]) -> Option<usize> {
    let header = data.get(..10)?;
    if !header.starts_with(b"ID3") || !(2..=4).contains(&header[3]) || header[4] == 0xff {
        return None;
    }
    let footer = if header[3] == 4 && header[5] & 0x10 != 0 {
        10
    } else {
        0
    };
    Some(10 + synchsafe(&header[6..10])? + footer)
}

/// The tag starting `data`, as far as it can be read.
pub(crate) fn parse_id3(data: &[u8]) -> io::Result<Id3> {
    let size = tag_size(data).ok_or_else(damaged)?;
    let (major, flags) = (data[3], data[5]);
    let length = synchsafe(&data[6..10]).ok_or_else(damaged)?;
    let mut body = Cow::Borrowed(data.get(10..10 + length).ok_or_else(damaged)?);
    // 2.4 unsynchronises frame by frame instead.
    if major < 4 && flags & 0x80 != 0 {
        body = Cow::Owned(deunsync(&body));
    }
    let mut pos = 0;
    if flags & 0x40 != 0 {
        if major == 2 {
            return Err(refuse("the tag is compressed"));
        }
        let head = body.get(..4).ok_or_else(damaged)?;
        pos = if major == 4 {
            synchsafe(head).ok_or_else(damaged)?
        } else {
            4 + u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize
        };
    }
    let (id_len, header) = if major == 2 { (3, 6) } else { (4, 10) };
    let frame_at = |pos: usize| -> Option<(Frame, usize)> {
        let head = body.get(pos..pos + header)?;
        if !head[..id_len]
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            return None;
        }
        let mut id = [0; 4];
        id[..id_len].copy_from_slice(&head[..id_len]);
        let n = match major {
            2 => u32::from_be_bytes([0, head[3], head[4], head[5]]) as usize,
            3 => u32::from_be_bytes([head[4], head[5], head[6], head[7]]) as usize,
            _ => synchsafe(&head[4..8])?,
        };
        let flags = if major == 2 {
            0
        } else {
            u16::from_be_bytes([head[8], head[9]])
        };
        let start = pos + header;
        let content = body.get(start..start.checked_add(n)?)?.to_vec();
        let frame = Frame {
            id,
            flags,
            body: content,
        };
        Some((frame, start + n))
    };
    let mut frames = Vec::new();
    // A zero where a name should be is the padding.
    while body.get(pos).is_some_and(|&b| b != 0) {
        let Some((frame, next)) = frame_at(pos) else {
            break;
        };
        frames.push(frame);
        pos = next;
    }
    // Padding is zeros to the end. Anything else is a frame this cannot see:
    // a wrong size, or zeros in the middle of the tag.
    let broken = body.get(pos..).is_none_or(|rest| !blank(rest));
    Ok(Id3 {
        major,
        flags,
        frames,
        size,
        broken,
    })
}

fn blank(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| b == 0)
}

impl Id3 {
    /// Fails unless every byte of the tag was understood.
    pub fn whole(&self) -> io::Result<()> {
        if self.broken { Err(damaged()) } else { Ok(()) }
    }

    fn bytes(&self) -> io::Result<Vec<u8>> {
        let mut body = Vec::new();
        for f in &self.frames {
            let n = f.body.len();
            match self.major {
                2 => {
                    body.extend(&f.id[..3]);
                    body.extend(&u32::try_from(n).map_err(refuse)?.to_be_bytes()[1..]);
                }
                major => {
                    body.extend(f.id);
                    if major == 3 {
                        body.extend(u32::try_from(n).map_err(refuse)?.to_be_bytes());
                    } else {
                        body.extend(to_synchsafe(n));
                    }
                    body.extend(f.flags.to_be_bytes());
                }
            }
            body.extend(&f.body);
        }
        // Keep the tag its size when it fits, so the audio stays where it was.
        let room = self.size.saturating_sub(10);
        let length = if body.len() <= room {
            room
        } else {
            body.len() + 2048
        };
        if length >= 1 << 28 {
            return Err(refuse("the tag would be too large"));
        }
        body.resize(length, 0);
        // Written plain: no unsynchronisation, extended header or footer.
        let mut out = vec![b'I', b'D', b'3', self.major, 0, self.flags & 0x20];
        out.extend(to_synchsafe(length));
        out.extend(body);
        Ok(out)
    }
}

/// A string in the text encodings of ID3v2, up to but not past the end.
pub(crate) fn decode(encoding: u8, data: &[u8]) -> String {
    let wide = |big: bool, data: &[u8]| {
        let units = data.chunks_exact(2).map(|c| {
            let pair = [c[0], c[1]];
            if big {
                u16::from_be_bytes(pair)
            } else {
                u16::from_le_bytes(pair)
            }
        });
        String::from_utf16_lossy(&units.collect::<Vec<_>>())
    };
    match encoding {
        1 => {
            let big = data.starts_with(&[0xfe, 0xff]);
            let data = if big || data.starts_with(&[0xff, 0xfe]) {
                &data[2..]
            } else {
                data
            };
            wide(big, data).replace('\u{feff}', "")
        }
        2 => wide(true, data),
        3 => String::from_utf8_lossy(data).into_owned(),
        _ => data.iter().map(|&b| char::from(b)).collect(),
    }
}

/// The encoding byte and bytes of `text`, without a terminator.
fn encode(major: u8, text: &str) -> (u8, Vec<u8>) {
    if major == 4 {
        (3, text.as_bytes().to_vec())
    } else if text.is_ascii() {
        (0, text.as_bytes().to_vec())
    } else {
        let mut out = vec![0xff, 0xfe];
        out.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        (1, out)
    }
}

fn text_frame(major: u8, id: [u8; 4], text: &str) -> Frame {
    let (encoding, bytes) = encode(major, text);
    let mut body = vec![encoding];
    body.extend(bytes);
    Frame { id, flags: 0, body }
}

pub(crate) fn frame_text(frame: &Frame, major: u8) -> Option<String> {
    let body = frame.payload(major)?;
    let (&encoding, rest) = body.split_first()?;
    Some(decode(encoding, rest).trim_end_matches('\0').to_string())
}

/// The frames of one field, in ID3v2.3/2.4 and 2.2 spelling.
pub(crate) const TITLE: [&[u8]; 2] = [b"TIT2", b"TT2"];
pub(crate) const ARTIST: [&[u8]; 2] = [b"TPE1", b"TP1"];
pub(crate) const ALBUM_ARTIST: [&[u8]; 2] = [b"TPE2", b"TP2"];
pub(crate) const ALBUM: [&[u8]; 2] = [b"TALB", b"TAL"];
pub(crate) const TRACK: [&[u8]; 2] = [b"TRCK", b"TRK"];
pub(crate) const DISC: [&[u8]; 2] = [b"TPOS", b"TPA"];
pub(crate) const GENRE: [&[u8]; 2] = [b"TCON", b"TCO"];
pub(crate) const YEAR: [&[u8]; 4] = [b"TDRC", b"TYER", b"TYE", b"TYER"];
pub(crate) const COMMENT: [&[u8]; 2] = [b"COMM", b"COM"];
pub(crate) const PICTURE: [&[u8]; 2] = [b"APIC", b"PIC"];

pub(crate) fn name(id: &[u8; 4]) -> &[u8] {
    id.strip_suffix(&[0]).unwrap_or(id)
}

fn id_of(major: u8, ids: [&[u8]; 2]) -> [u8; 4] {
    let mut id = [0; 4];
    let chosen = ids[usize::from(major == 2)];
    id[..chosen.len()].copy_from_slice(chosen);
    id
}

/// Whether the patch replaces this frame.
pub(crate) fn edits_frame(change: &Change, frame: &Frame, major: u8) -> bool {
    let id = name(&frame.id);
    let is = |ids: &[&[u8]]| ids.contains(&id);
    (change.title.is_some() && is(&TITLE))
        || (change.artist.is_some() && is(&ARTIST))
        || (change.album_artist.is_some() && is(&ALBUM_ARTIST))
        || (change.album.is_some() && is(&ALBUM))
        || (change.track.is_some() && is(&TRACK))
        || (change.disc.is_some() && is(&DISC))
        || (change.genre.is_some() && is(&GENRE))
        || (change.year.is_some() && is(&YEAR))
        || (change.cover.is_some() && is(&PICTURE))
        // Only the comment without a description is the comment.
        || (change.comment.is_some() && is(&COMMENT) && plain_comment(frame, major))
}

fn plain_comment(frame: &Frame, major: u8) -> bool {
    let Some(body) = frame.payload(major) else {
        return false;
    };
    // Encoding, language, then the description and its terminator.
    let (Some(&encoding), Some(rest)) = (body.first(), body.get(4..)) else {
        return false;
    };
    match encoding {
        1 => rest.starts_with(&[0, 0]) || rest.get(2..4) == Some(&[0, 0]),
        2 => rest.starts_with(&[0, 0]),
        _ => rest.first() == Some(&0),
    }
}

/// Replaces the frames that match with `new`, where the first of them was.
fn replace(tag: &mut Id3, matches: impl Fn(&Frame) -> bool, new: Option<Frame>) {
    let at = tag.frames.iter().position(&matches);
    tag.frames.retain(|f| !matches(f));
    if let Some(new) = new {
        let at = at.unwrap_or(tag.frames.len()).min(tag.frames.len());
        tag.frames.insert(at, new);
    }
}

/// The 2.2/2.3 frames that separate several values with "/".
pub(crate) const SLASH_LISTS: [&[u8]; 6] = [b"TCOM", b"TEXT", b"TOLY", b"TOPE", b"TPE1", b"TCON"];

/// The values of a frame of a 2.2/2.3 slash list.
pub(crate) fn slash_values(text: &str) -> Vec<String> {
    let separator = if text.contains('\0') { '\0' } else { '/' };
    text.split(separator).map(str::to_string).collect()
}

/// Rewrites a 2.3 tag as 2.4, the only way to hold an artist with a "/" in it.
/// The other lists keep their values.
fn upgrade(tag: &mut Id3) -> io::Result<()> {
    const ONLY_2_3: [&[u8]; 8] = [
        b"TDAT", b"TIME", b"TORY", b"TRDA", b"TSIZ", b"IPLS", b"RVAD", b"EQUA",
    ];
    let cannot = || {
        refuse(
            "this file's tag uses \"/\" to separate artists and cannot be converted to hold one in a name",
        )
    };
    if tag.major != 3 {
        return Err(cannot());
    }
    for frame in &mut tag.frames {
        let id = name(&frame.id);
        if frame.flags != 0 || ONLY_2_3.contains(&id) {
            return Err(cannot());
        }
        if SLASH_LISTS.contains(&id) || id == b"TYER" {
            let text = frame_text(frame, 3).ok_or_else(cannot)?;
            let (id, text) = if id == b"TYER" {
                (*b"TDRC", text)
            } else {
                (frame.id, slash_values(&text).join("\0"))
            };
            *frame = text_frame(4, id, &text);
        }
    }
    tag.major = 4;
    Ok(())
}

pub(crate) fn edit_id3(tag: &mut Id3, change: &Change) -> io::Result<()> {
    tag.whole()?;
    if tag.major < 4
        && let Some(Some(artist)) = &change.artist
        && artist.contains('/')
    {
        // The artist itself is replaced below.
        tag.frames.retain(|f| !ARTIST.contains(&name(&f.id)));
        upgrade(tag)?;
    }
    let major = tag.major;
    let set = |tag: &mut Id3, ids: [&[u8]; 2], value: Option<String>| {
        let new = value
            .filter(|v| !v.is_empty())
            .map(|v| text_frame(major, id_of(major, ids), &v));
        replace(tag, |f| ids.contains(&name(&f.id)), new);
    };
    if let Some(v) = &change.title {
        set(tag, TITLE, v.clone());
    }
    if let Some(v) = &change.artist {
        set(tag, ARTIST, v.clone());
    }
    if let Some(v) = &change.album_artist {
        set(tag, ALBUM_ARTIST, v.clone());
    }
    if let Some(v) = &change.album {
        set(tag, ALBUM, v.clone());
    }
    for (value, ids) in [(change.track, TRACK), (change.disc, DISC)] {
        let Some(value) = value else { continue };
        // Keep the total of a "3/12" value.
        let total = tag
            .frames
            .iter()
            .find(|f| ids.contains(&name(&f.id)))
            .and_then(|f| frame_text(f, major))
            .and_then(|v| v.split_once('/').map(|(_, of)| of.to_string()));
        set(
            tag,
            ids,
            value.map(|n| match &total {
                Some(of) => format!("{n}/{of}"),
                None => n.to_string(),
            }),
        );
    }
    if let Some(genres) = &change.genre {
        let separator = if major < 4 { "/" } else { "\0" };
        set(tag, GENRE, Some(genres.join(separator)));
    }
    if let Some(year) = change.year {
        let ids: [&[u8]; 2] = if major == 4 {
            [b"TDRC", b"TYE"]
        } else {
            [b"TYER", b"TYE"]
        };
        let new = year.map(|n| text_frame(major, id_of(major, ids), &n.to_string()));
        replace(tag, |f| YEAR.contains(&name(&f.id)), new);
    }
    if let Some(comment) = &change.comment {
        let new = comment.as_ref().map(|text| {
            let (encoding, bytes) = encode(major, text);
            let mut body = vec![encoding];
            body.extend(b"eng");
            if encoding == 1 {
                body.extend([0xff, 0xfe, 0, 0]);
            } else {
                body.push(0);
            }
            body.extend(bytes);
            Frame {
                id: id_of(major, COMMENT),
                flags: 0,
                body,
            }
        });
        replace(
            tag,
            |f| COMMENT.contains(&name(&f.id)) && plain_comment(f, major),
            new,
        );
    }
    if let Some(cover) = &change.cover {
        let new = match cover {
            None => None,
            Some(picture) => {
                let mime = picture.mime_type().map_or("", |m| m.as_str());
                let mut body = vec![0];
                if major == 2 {
                    body.extend(match mime {
                        "image/jpeg" => b"JPG",
                        "image/png" => b"PNG",
                        _ => return Err(refuse("this tag only holds JPEG and PNG covers")),
                    });
                } else {
                    body.extend(mime.as_bytes());
                    body.push(0);
                }
                // Front cover, no description.
                body.extend([3, 0]);
                body.extend(picture.data());
                Some(Frame {
                    id: id_of(major, PICTURE),
                    flags: 0,
                    body,
                })
            }
        };
        replace(tag, |f| PICTURE.contains(&name(&f.id)), new);
    }
    Ok(())
}

// ---- The first picture ----------------------------------------------------

/// The image and MIME type of an `APIC` or `PIC` frame.
fn picture_of(frame: &Frame, major: u8) -> Option<(Vec<u8>, String)> {
    let body = frame.payload(major)?;
    let (&encoding, rest) = body.split_first()?;
    let (mime, rest) = if major == 2 {
        let (format, rest) = rest.split_at_checked(3)?;
        (decode(0, format), rest)
    } else {
        let end = rest.iter().position(|&b| b == 0)?;
        (decode(0, &rest[..end]), &rest[end + 1..])
    };
    // The picture type, then the description and its terminator.
    let rest = rest.get(1..)?;
    let skip = if matches!(encoding, 1 | 2) {
        rest.chunks_exact(2).position(|c| c == [0, 0])? * 2 + 2
    } else {
        rest.iter().position(|&b| b == 0)? + 1
    };
    let mime = match mime.to_ascii_lowercase().as_str() {
        "jpg" => "image/jpeg".to_string(),
        "png" => "image/png".to_string(),
        other => other.to_string(),
    };
    let data = rest.get(skip..)?;
    (!data.is_empty()).then(|| (data.to_vec(), mime))
}

/// The first picture in the file's ID3v2 tag, in file order, as
/// music-metadata picks it. (lofty drops and reorders repeated pictures.)
pub(crate) fn first_picture(path: &Path) -> Option<(Vec<u8>, String)> {
    let mut file = File::open(path).ok()?;
    let end = file.metadata().ok()?.len();
    let mut head = [0; 12];
    file.read_exact(&mut head).ok()?;
    let mut at = 0;
    // WAV and AIFF keep the tag in a chunk.
    let big = head.starts_with(b"FORM");
    if big || head.starts_with(b"RIFF") {
        at = 12;
        loop {
            let mut chunk = [0; 8];
            file.seek(SeekFrom::Start(at)).ok()?;
            file.read_exact(&mut chunk).ok()?;
            if chunk[..4].eq_ignore_ascii_case(b"id3 ") {
                at += 8;
                break;
            }
            let size = [chunk[4], chunk[5], chunk[6], chunk[7]];
            let size = u64::from(if big {
                u32::from_be_bytes(size)
            } else {
                u32::from_le_bytes(size)
            });
            at += 8 + size + (size & 1);
            if at >= end {
                return None;
            }
        }
    }
    let mut header = [0; 10];
    file.seek(SeekFrom::Start(at)).ok()?;
    file.read_exact(&mut header).ok()?;
    let size = tag_size(&header)?;
    if at + size as u64 > end {
        return None;
    }
    let mut data = vec![0; size];
    file.seek(SeekFrom::Start(at)).ok()?;
    file.read_exact(&mut data).ok()?;
    let tag = parse_id3(&data).ok()?;
    tag.frames
        .iter()
        .filter(|f| PICTURE.contains(&name(&f.id)))
        .find_map(|f| picture_of(f, tag.major))
}

// ---- MP3 and AAC ----------------------------------------------------------

#[derive(Clone, PartialEq, Debug)]
pub(crate) struct ApeItem {
    pub key: Vec<u8>,
    pub flags: u32,
    pub value: Vec<u8>,
}

#[derive(Clone, Debug)]
pub(crate) struct Ape {
    pub items: Vec<ApeItem>,
    flags: u32,
    header: bool,
}

/// An MP3 or AAC file: `prefix, id3, audio, ape, suffix, id3v1`.
pub(crate) struct Stream<'a> {
    pub prefix: &'a [u8],
    pub id3: Option<Id3>,
    pub audio: &'a [u8],
    pub ape: Option<Ape>,
    /// A Lyrics3 block between the APE tag and ID3v1.
    pub suffix: &'a [u8],
    pub v1: &'a [u8],
}

fn le32(data: &[u8]) -> Option<u32> {
    data.first_chunk::<4>().map(|b| u32::from_le_bytes(*b))
}

/// An APEv2 tag ending `data`, and how many bytes it takes.
fn parse_ape(data: &[u8]) -> Option<(Ape, usize)> {
    let footer = data.len().checked_sub(32)?;
    let foot = &data[footer..];
    if !foot.starts_with(b"APETAGEX") {
        return None;
    }
    let size = le32(&foot[12..])? as usize;
    let count = le32(&foot[16..])?;
    let flags = le32(&foot[20..])?;
    let start = data.len().checked_sub(size)?;
    let mut rest = data.get(start..footer)?;
    let mut items = Vec::new();
    for _ in 0..count {
        let length = le32(rest)? as usize;
        let flags = le32(rest.get(4..)?)?;
        rest = rest.get(8..)?;
        let end = rest.iter().position(|&b| b == 0)?;
        let key = rest[..end].to_vec();
        let value = rest.get(end + 1..end + 1 + length)?.to_vec();
        rest = &rest[end + 1 + length..];
        items.push(ApeItem { key, flags, value });
    }
    // More than the count says: leave the whole tag as it is.
    if !rest.is_empty() {
        return None;
    }
    let header =
        flags & 0x8000_0000 != 0 && start >= 32 && data[start - 32..].starts_with(b"APETAGEX");
    let total = size + if header { 32 } else { 0 };
    Some((
        Ape {
            items,
            flags,
            header,
        },
        total,
    ))
}

impl Ape {
    fn bytes(&self) -> io::Result<Vec<u8>> {
        let mut items = Vec::new();
        for item in &self.items {
            items.extend(
                u32::try_from(item.value.len())
                    .map_err(refuse)?
                    .to_le_bytes(),
            );
            items.extend(item.flags.to_le_bytes());
            items.extend(&item.key);
            items.push(0);
            items.extend(&item.value);
        }
        let size = u32::try_from(items.len() + 32).map_err(refuse)?;
        let count = u32::try_from(self.items.len()).map_err(refuse)?;
        let block = |flags: u32| {
            let mut out = b"APETAGEX".to_vec();
            for n in [2000, size, count, flags] {
                out.extend(n.to_le_bytes());
            }
            out.extend([0; 8]);
            out
        };
        let mut out = Vec::new();
        if self.header {
            out.extend(block(self.flags | 0x2000_0000));
        }
        out.extend(items);
        out.extend(block(self.flags & !0x2000_0000));
        Ok(out)
    }
}

/// The length of a Lyrics3 block ending `data`.
fn lyrics3(data: &[u8]) -> usize {
    if data.ends_with(b"LYRICS200") && data.len() >= 15 {
        let digits = &data[data.len() - 15..data.len() - 9];
        let size = std::str::from_utf8(digits)
            .ok()
            .and_then(|d| d.parse::<usize>().ok());
        if let Some(total) = size.map(|n| n + 15)
            && total <= data.len()
            && data[data.len() - total..].starts_with(b"LYRICSBEGIN")
        {
            return total;
        }
    }
    0
}

pub(crate) fn parse_stream(data: &[u8]) -> io::Result<Stream<'_>> {
    // A new tag in front of an unreadable one would hide all it says.
    if data.starts_with(b"ID3") && tag_size(data).is_none() {
        return Err(damaged());
    }
    let start = (0..data.len().min(JUNK)).find(|&i| {
        data[i..].starts_with(b"ID3")
            && tag_size(&data[i..]).is_some()
            // Further in, the letters could be chance: the tag must parse.
            && (i == 0 || parse_id3(&data[i..]).is_ok_and(|t| !t.frames.is_empty()))
    });
    let (prefix, id3, rest) = match start {
        Some(start) => {
            let tag = parse_id3(&data[start..])?;
            let end = (start + tag.size).min(data.len());
            (&data[..start], Some(tag), &data[end..])
        }
        None => (&data[..0], None, data),
    };
    let tail = rest.len().checked_sub(128);
    let (rest, v1) = match tail {
        Some(at) if rest[at..].starts_with(b"TAG") => rest.split_at(at),
        _ => (rest, &rest[rest.len()..]),
    };
    let lyrics = lyrics3(rest);
    let (ape, audio, suffix) = if let Some((ape, size)) = parse_ape(rest) {
        (Some(ape), &rest[..rest.len() - size], &rest[rest.len()..])
    } else if let Some((ape, size)) = parse_ape(&rest[..rest.len() - lyrics]) {
        let end = rest.len() - lyrics;
        (Some(ape), &rest[..end - size], &rest[end..])
    } else {
        (None, rest, &rest[rest.len()..])
    };
    Ok(Stream {
        prefix,
        id3,
        audio,
        ape,
        suffix,
        v1,
    })
}

/// Whether the patch replaces this APE item.
pub(crate) fn edits_ape(change: &Change, key: &[u8]) -> bool {
    let is = |k: &str| key.eq_ignore_ascii_case(k.as_bytes());
    (change.title.is_some() && is("Title"))
        || (change.artist.is_some() && is("Artist"))
        || (change.album_artist.is_some() && is("Album Artist"))
        || (change.album.is_some() && is("Album"))
        || (change.year.is_some() && is("Year"))
        || (change.track.is_some() && is("Track"))
        || (change.disc.is_some() && (is("Disc") || is("Discnumber")))
        || (change.genre.is_some() && is("Genre"))
        || (change.comment.is_some() && is("Comment"))
        || (change.cover.is_some() && is("Cover Art (Front)"))
}

/// Only the APE items already there, or their removal: ID3v2 holds the rest.
fn edit_ape(ape: &mut Ape, change: &Change) {
    let number = |v: Option<Option<u32>>| v.map(|v| v.map(|n| n.to_string()));
    let values: [(&str, Option<Option<String>>); 10] = [
        ("Title", change.title.clone()),
        ("Artist", change.artist.clone()),
        ("Album Artist", change.album_artist.clone()),
        ("Album", change.album.clone()),
        ("Year", number(change.year)),
        ("Track", number(change.track)),
        ("Disc", number(change.disc)),
        ("Discnumber", number(change.disc)),
        (
            "Genre",
            change
                .genre
                .as_ref()
                .map(|g| Some(g.join("\0")).filter(|g| !g.is_empty())),
        ),
        ("Comment", change.comment.clone()),
    ];
    for (key, value) in values {
        let Some(value) = value else { continue };
        let same = |i: &ApeItem| i.key.eq_ignore_ascii_case(key.as_bytes());
        match value {
            Some(value) => {
                if let Some(item) = ape.items.iter_mut().find(|i| same(i)) {
                    item.value = value.into_bytes();
                    item.flags = 0;
                }
            }
            None => ape.items.retain(|i| !same(i)),
        }
    }
    if change.cover.is_some() {
        ape.items
            .retain(|i| !i.key.eq_ignore_ascii_case(b"Cover Art (Front)"));
    }
}

/// The byte ranges of ID3v1: title, artist, album, year, comment, track, genre.
/// The comment gives up its last two bytes when a track number is stored.
pub(crate) fn v1_fields(v1: &[u8]) -> [(usize, usize); 7] {
    let numbered = v1.get(125) == Some(&0) && v1.get(126) != Some(&0);
    [
        (3, 33),
        (33, 63),
        (63, 93),
        (93, 97),
        (97, if numbered { 125 } else { 127 }),
        (if numbered { 125 } else { 127 }, 127),
        (127, 128),
    ]
}

fn edit_v1(v1: &mut [u8], change: &Change) {
    if v1.len() != 128 {
        return;
    }
    let put = |field: &mut [u8], value: &str| {
        field.fill(0);
        for (to, c) in field.iter_mut().zip(value.chars()) {
            *to = u8::try_from(c).unwrap_or(b'?');
        }
    };
    for (value, range) in [
        (&change.title, 3..33),
        (&change.artist, 33..63),
        (&change.album, 63..93),
    ] {
        if let Some(value) = value {
            put(&mut v1[range], value.as_deref().unwrap_or_default());
        }
    }
    if let Some(year) = change.year {
        put(
            &mut v1[93..97],
            &year.map_or_else(String::new, |y| y.to_string()),
        );
    }
    if let Some(track) = change.track {
        v1[125] = 0;
        v1[126] = track.and_then(|n| u8::try_from(n).ok()).unwrap_or(0);
    }
    if let Some(comment) = &change.comment {
        let end = if v1[125] == 0 && v1[126] != 0 {
            125
        } else {
            127
        };
        put(&mut v1[97..end], comment.as_deref().unwrap_or_default());
    }
    if change.genre.is_some() {
        v1[127] = 0xff;
    }
}

/// What a file with no ID3v2 tag of its own starts one with: the values it
/// already has elsewhere, so they are not lost behind the new tag.
fn seed(values: &[([&[u8]; 2], String)]) -> Id3 {
    Id3 {
        major: 4,
        flags: 0,
        frames: values
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(ids, v)| text_frame(4, id_of(4, *ids), v))
            .collect(),
        size: 0,
        broken: false,
    }
}

fn v1_values(v1: &[u8]) -> Vec<([&[u8]; 2], String)> {
    if v1.len() != 128 {
        return Vec::new();
    }
    let fields = v1_fields(v1);
    let text = |i: usize| {
        let (from, to) = fields[i];
        decode(
            0,
            v1[from..to].split(|&b| b == 0).next().unwrap_or_default(),
        )
        .trim()
        .to_string()
    };
    let track = if fields[5].0 == 125 {
        v1[126].to_string()
    } else {
        String::new()
    };
    let genre = GENRES
        .get(usize::from(v1[127]))
        .map_or_else(String::new, |g| g.to_string());
    let [from, to]: [&[u8]; 2] = [b"TDRC", b"TYE"];
    vec![
        (TITLE, text(0)),
        (ARTIST, text(1)),
        (ALBUM, text(2)),
        ([from, to], text(3)),
        (TRACK, track),
        (GENRE, genre),
    ]
}

pub(crate) fn edit_stream(data: &[u8], change: &Change) -> io::Result<Vec<u8>> {
    let stream = parse_stream(data)?;
    let mut tag = stream.id3.unwrap_or_else(|| seed(&v1_values(stream.v1)));
    edit_id3(&mut tag, change)?;
    let mut out = stream.prefix.to_vec();
    out.extend(tag.bytes()?);
    out.extend(stream.audio);
    if let Some(mut ape) = stream.ape {
        edit_ape(&mut ape, change);
        out.extend(ape.bytes()?);
    }
    out.extend(stream.suffix);
    let mut v1 = stream.v1.to_vec();
    edit_v1(&mut v1, change);
    out.extend(v1);
    Ok(out)
}

// ---- WAV and AIFF ---------------------------------------------------------

/// One chunk, kept whole: name, size, data and pad byte.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Chunk<'a>(pub Cow<'a, [u8]>);

impl Chunk<'_> {
    pub fn id(&self) -> &[u8] {
        &self.0[..4]
    }

    pub fn data(&self, big: bool) -> &[u8] {
        let size = [self.0[4], self.0[5], self.0[6], self.0[7]];
        let size = if big {
            u32::from_be_bytes(size)
        } else {
            u32::from_le_bytes(size)
        } as usize;
        &self.0[8..(8 + size).min(self.0.len())]
    }

    fn new(id: &[u8], data: &[u8], big: bool) -> io::Result<Chunk<'static>> {
        let size = u32::try_from(data.len()).map_err(refuse)?;
        let mut out = id.to_vec();
        out.extend(if big {
            size.to_be_bytes()
        } else {
            size.to_le_bytes()
        });
        out.extend(data);
        if data.len() % 2 == 1 {
            out.push(0);
        }
        Ok(Chunk(Cow::Owned(out)))
    }
}

pub(crate) fn chunks(mut data: &[u8], big: bool) -> io::Result<Vec<Chunk<'_>>> {
    let mut out = Vec::new();
    while data.len() >= 8 {
        let size = [data[4], data[5], data[6], data[7]];
        let size = if big {
            u32::from_be_bytes(size)
        } else {
            u32::from_le_bytes(size)
        } as usize;
        if size > data.len() - 8 {
            return Err(refuse("the file's chunks are damaged"));
        }
        // The last chunk may lack its pad byte.
        let (chunk, rest) = data.split_at((8 + size + size % 2).min(data.len()));
        out.push(Chunk(Cow::Borrowed(chunk)));
        data = rest;
    }
    if !data.is_empty() {
        return Err(refuse("the file's chunks are damaged"));
    }
    Ok(out)
}

/// Big-endian or not, the 12-byte header, the chunks and what follows.
type Form<'a> = (bool, &'a [u8], Vec<Chunk<'a>>, &'a [u8]);

pub(crate) fn form(data: &[u8]) -> io::Result<Form<'_>> {
    let big = data.starts_with(b"FORM");
    if data.len() < 12 || !(big || data.starts_with(b"RIFF")) {
        return Err(refuse("this is not a WAV or AIFF file"));
    }
    let size = [data[4], data[5], data[6], data[7]];
    let size = if big {
        u32::from_be_bytes(size)
    } else {
        u32::from_le_bytes(size)
    } as usize;
    let end = 8 + size;
    if end < 12 || end > data.len() {
        return Err(refuse("the file is cut short"));
    }
    Ok((big, &data[..12], chunks(&data[12..end], big)?, &data[end..]))
}

/// The text chunks that repeat a field beside ID3: WAV's INFO list and AIFF's.
pub(crate) fn info_fields(change: &Change, big: bool) -> Vec<(&'static [u8], Option<String>)> {
    let mut out: Vec<(&[u8], Option<String>)> = Vec::new();
    let mut add = |id: &'static [u8], value: Option<Option<String>>| {
        if let Some(value) = value {
            out.push((id, value));
        }
    };
    if big {
        add(b"NAME", change.title.clone());
        add(b"AUTH", change.artist.clone());
        add(b"ANNO", change.comment.clone());
    } else {
        let number = |v: Option<Option<u32>>| v.map(|v| v.map(|n| n.to_string()));
        add(b"INAM", change.title.clone());
        add(b"IART", change.artist.clone());
        add(b"IPRD", change.album.clone());
        add(b"ICRD", number(change.year));
        add(b"ITRK", number(change.track));
        add(b"IPRT", number(change.track));
        add(
            b"IGNR",
            change
                .genre
                .as_ref()
                .map(|g| Some(g.join(", ")).filter(|g| !g.is_empty())),
        );
        add(b"ICMT", change.comment.clone());
    }
    out
}

/// Replaces or removes the text chunks that are there.
fn edit_text_chunks(list: &mut Vec<Chunk<'_>>, change: &Change, big: bool) -> io::Result<()> {
    for (id, value) in info_fields(change, big) {
        match value {
            Some(value) => {
                let mut data = value.into_bytes();
                if !big {
                    data.push(0);
                }
                for chunk in list.iter_mut().filter(|c| c.id() == id) {
                    *chunk = Chunk::new(id, &data, big)?;
                }
            }
            None => list.retain(|c| c.id() != id),
        }
    }
    Ok(())
}

pub(crate) fn edit_form(data: &[u8], change: &Change) -> io::Result<Vec<u8>> {
    let (big, header, mut list, trailing) = form(data)?;
    let tag_at = list
        .iter()
        .position(|c| c.id().eq_ignore_ascii_case(b"id3 "));
    let mut tag = match tag_at {
        Some(at) => {
            let data = list[at].data(big);
            let tag = parse_id3(data)?;
            // Bytes in the chunk past the tag would be dropped.
            if !data.get(tag.size..).is_none_or(blank) {
                return Err(damaged());
            }
            tag
        }
        None => {
            let mut values = Vec::new();
            for chunk in list.iter().filter(|c| c.id() == b"LIST") {
                let info = chunk.data(big);
                let Some(inner) = info.strip_prefix(b"INFO") else {
                    continue;
                };
                for part in chunks(inner, big)? {
                    let ids = match part.id() {
                        b"INAM" => TITLE,
                        b"IART" => ARTIST,
                        b"IPRD" => ALBUM,
                        b"IGNR" => GENRE,
                        b"ITRK" => TRACK,
                        _ => continue,
                    };
                    let text = String::from_utf8_lossy(part.data(big));
                    values.push((ids, text.trim_end_matches('\0').to_string()));
                }
            }
            seed(&values)
        }
    };
    edit_id3(&mut tag, change)?;
    let chunk_id: &[u8] = tag_at.map_or(if big { b"ID3 " } else { b"id3 " }, |_| b"");
    let bytes = tag.bytes()?;
    match tag_at {
        Some(at) => {
            let id = list[at].id().to_vec();
            list[at] = Chunk::new(&id, &bytes, big)?;
        }
        None => list.push(Chunk::new(chunk_id, &bytes, big)?),
    }
    if big {
        edit_text_chunks(&mut list, change, big)?;
    } else {
        for chunk in &mut list {
            if chunk.id() != b"LIST" {
                continue;
            }
            let Some(inner) = chunk.data(big).strip_prefix(b"INFO") else {
                continue;
            };
            let mut parts = chunks(inner, big)?;
            let before = parts.clone();
            edit_text_chunks(&mut parts, change, big)?;
            if parts == before {
                continue;
            }
            let mut data = b"INFO".to_vec();
            parts.iter().for_each(|p| data.extend(p.0.iter()));
            *chunk = Chunk::new(b"LIST", &data, big)?;
        }
    }
    let mut body = header[8..].to_vec();
    list.iter().for_each(|c| body.extend(c.0.iter()));
    let size = u32::try_from(body.len()).map_err(refuse)?;
    let mut out = header[..4].to_vec();
    out.extend(if big {
        size.to_be_bytes()
    } else {
        size.to_le_bytes()
    });
    out.extend(body);
    out.extend(trailing);
    Ok(out)
}

// ---- FLAC -----------------------------------------------------------------

fn damaged_flac() -> io::Error {
    refuse("the FLAC blocks are damaged and cannot be rewritten safely")
}

/// The entries of a Vorbis comment block, and its vendor string.
fn comment_list(body: &[u8]) -> io::Result<(&[u8], Vec<Vec<u8>>)> {
    let mut rest = body;
    let mut take = |n: usize| -> io::Result<&[u8]> {
        let (value, tail) = rest.split_at_checked(n).ok_or_else(damaged_flac)?;
        rest = tail;
        Ok(value)
    };
    let number = |b: &[u8]| le32(b).unwrap_or_default() as usize;
    let vendor = number(take(4)?);
    let vendor = take(vendor)?;
    let count = number(take(4)?);
    let mut entries = Vec::new();
    for _ in 0..count {
        let length = number(take(4)?);
        entries.push(take(length)?.to_vec());
    }
    // More than the count says would be dropped.
    if !blank(rest) {
        return Err(damaged_flac());
    }
    Ok((vendor, entries))
}

fn comment_block(vendor: &[u8], entries: &[Vec<u8>]) -> io::Result<Vec<u8>> {
    let length = |n: usize| u32::try_from(n).map(u32::to_le_bytes).map_err(refuse);
    let mut out = length(vendor.len())?.to_vec();
    out.extend(vendor);
    out.extend(length(entries.len())?);
    for entry in entries {
        out.extend(length(entry.len())?);
        out.extend(entry);
    }
    Ok(out)
}

fn key_of(entry: &[u8]) -> &[u8] {
    entry.split(|&b| b == b'=').next().unwrap_or_default()
}

/// Puts `values` under `keys[0]`, where the first entry of any of `keys` was.
fn set_comment(entries: &mut Vec<Vec<u8>>, keys: &[&str], values: &[String]) {
    let matches = |e: &[u8]| {
        keys.iter()
            .any(|k| key_of(e).eq_ignore_ascii_case(k.as_bytes()))
    };
    let at = entries.iter().position(|e| matches(e));
    entries.retain(|e| !matches(e));
    let at = at.unwrap_or(entries.len()).min(entries.len());
    let new = values
        .iter()
        .map(|v| format!("{}={v}", keys[0]).into_bytes());
    entries.splice(at..at, new);
}

fn edit_comments(entries: &mut Vec<Vec<u8>>, change: &Change) {
    let one = |v: &Option<String>| v.iter().cloned().collect::<Vec<_>>();
    let number = |v: Option<u32>| v.iter().map(u32::to_string).collect::<Vec<_>>();
    if let Some(v) = &change.title {
        set_comment(entries, &["TITLE"], &one(v));
    }
    if let Some(v) = &change.artist {
        set_comment(entries, &["ARTIST"], &one(v));
    }
    if let Some(v) = &change.album_artist {
        set_comment(entries, &["ALBUMARTIST", "ALBUM ARTIST"], &one(v));
    }
    if let Some(v) = &change.album {
        set_comment(entries, &["ALBUM"], &one(v));
    }
    if let Some(v) = change.year {
        set_comment(entries, &["DATE", "YEAR"], &number(v));
    }
    for (value, key, alias, total) in [
        (change.track, "TRACKNUMBER", "TRACKNUM", "TRACKTOTAL"),
        (change.disc, "DISCNUMBER", "DISC", "DISCTOTAL"),
    ] {
        let Some(value) = value else { continue };
        // Keep the total of a "3/12" value.
        let is = |e: &[u8], k: &str| key_of(e).eq_ignore_ascii_case(k.as_bytes());
        let of = entries.iter().find(|e| is(e, key)).and_then(|e| {
            e.iter()
                .position(|&b| b == b'/')
                .map(|i| e[i + 1..].to_vec())
        });
        if let Some(of) = of
            && !entries.iter().any(|e| is(e, total))
        {
            let mut entry = format!("{total}=").into_bytes();
            entry.extend(of);
            entries.push(entry);
        }
        set_comment(entries, &[key, alias], &number(value));
    }
    if let Some(genres) = &change.genre {
        set_comment(entries, &["GENRE"], genres);
    }
    if let Some(v) = &change.comment {
        set_comment(entries, &["COMMENT", "DESCRIPTION"], &one(v));
    }
    if change.cover.is_some() {
        entries.retain(|e| {
            !["METADATA_BLOCK_PICTURE", "COVERART", "COVERARTMIME"]
                .iter()
                .any(|k| key_of(e).eq_ignore_ascii_case(k.as_bytes()))
        });
    }
}

/// A picture block: front cover, no description, size unstated.
fn picture_block(mime: &str, data: &[u8]) -> io::Result<Vec<u8>> {
    let length = |n: usize| u32::try_from(n).map(u32::to_be_bytes).map_err(refuse);
    let mut out = 3u32.to_be_bytes().to_vec();
    out.extend(length(mime.len())?);
    out.extend(mime.as_bytes());
    // Description length, width, height, depth and colours.
    out.extend([0; 20]);
    out.extend(length(data.len())?);
    out.extend(data);
    Ok(out)
}

/// Edits the comment and picture blocks. Every other block, any tag in front
/// and the audio are copied.
pub(crate) fn edit_flac(data: &[u8], change: &Change) -> io::Result<Vec<u8>> {
    const PADDING: u8 = 1;
    const COMMENTS: u8 = 4;
    const PICTURE: u8 = 6;
    let start = data
        .windows(4)
        .take(1 << 20)
        .position(|w| w == b"fLaC")
        .ok_or_else(damaged_flac)?
        + 4;
    let mut pos = start;
    let mut blocks: Vec<(u8, Cow<[u8]>)> = Vec::new();
    loop {
        let head = data.get(pos..pos + 4).ok_or_else(damaged_flac)?;
        let length = u32::from_be_bytes([0, head[1], head[2], head[3]]) as usize;
        let body = data
            .get(pos + 4..pos + 4 + length)
            .ok_or_else(damaged_flac)?;
        pos += 4 + length;
        let kind = head[0] & 0x7f;
        if kind != PADDING || !blank(body) {
            blocks.push((kind, Cow::Borrowed(body)));
        }
        if head[0] & 0x80 != 0 {
            break;
        }
    }
    let room = pos - start;

    let at = match blocks.iter().position(|b| b.0 == COMMENTS) {
        Some(at) => at,
        None => {
            let at = blocks.len().min(1);
            let empty = comment_block(b"", &[])?;
            blocks.insert(at, (COMMENTS, Cow::Owned(empty)));
            at
        }
    };
    let (vendor, mut entries) = comment_list(&blocks[at].1)?;
    let vendor = vendor.to_vec();
    edit_comments(&mut entries, change);
    blocks[at].1 = Cow::Owned(comment_block(&vendor, &entries)?);
    if let Some(cover) = &change.cover {
        blocks.retain(|b| b.0 != PICTURE);
        if let Some(picture) = cover {
            let mime = picture.mime_type().map_or("", |m| m.as_str());
            let block = picture_block(mime, picture.data())?;
            let at = blocks.len();
            blocks.insert(at, (PICTURE, Cow::Owned(block)));
        }
    }

    // Keep the metadata its size when it fits, so the audio stays where it was.
    let used: usize = blocks.iter().map(|b| 4 + b.1.len()).sum();
    let padding = match room.checked_sub(used) {
        Some(0) => None,
        Some(spare @ 4..) => Some(spare - 4),
        _ => Some(8192),
    };
    if let Some(n) = padding {
        // A block holds at most 16 MB.
        blocks.push((PADDING, Cow::Owned(vec![0; n.min(0xff_ffff)])));
    }
    let mut out = data[..start].to_vec();
    let count = blocks.len();
    for (i, (kind, body)) in blocks.into_iter().enumerate() {
        if body.len() > 0xff_ffff {
            return Err(refuse("the cover or comments are too large for FLAC"));
        }
        let last = if i + 1 == count { 0x80 } else { 0 };
        out.push(kind | last);
        out.extend(&(body.len() as u32).to_be_bytes()[1..]);
        out.extend(body.iter());
    }
    out.extend(&data[pos..]);
    Ok(out)
}

//! Compares a file before and after a tag write, byte by byte and with no help
//! from lofty, which cannot report what it drops while reading. Anything the
//! patch did not name must still be there.

use std::collections::BTreeMap;
use std::io;

use lofty::file::FileType;

use crate::raw::{self, Frame, Id3, refuse};
use crate::tags::Change;

fn lost(what: &str) -> io::Error {
    refuse(format!("writing would have lost or changed {what}"))
}

fn same<T: PartialEq>(before: T, after: T, what: &str) -> io::Result<()> {
    if before == after {
        Ok(())
    } else {
        Err(lost(what))
    }
}

/// Fails unless `after` is `before` with only the patched fields changed.
pub(crate) fn check(
    kind: FileType,
    before: &[u8],
    after: &[u8],
    change: &Change,
) -> io::Result<()> {
    match kind {
        FileType::Mpeg | FileType::Aac => stream(before, after, change),
        FileType::Wav | FileType::Aiff => form(before, after, change),
        FileType::Flac => flac(before, after, change),
        FileType::Opus | FileType::Vorbis => ogg(before, after, change),
        FileType::Mp4 => mp4(before, after, change),
        _ => Err(refuse("this format cannot be checked")),
    }
}

// ---- ID3 ------------------------------------------------------------------

/// A frame as it must survive: its bytes, or, when the tag changed version,
/// its name and values.
fn meaning(frame: &Frame, major: u8, converted: bool) -> (Vec<u8>, u16, Vec<u8>) {
    let id = raw::name(&frame.id);
    if converted {
        let id = if id == b"TYER" { b"TDRC" } else { id };
        if id.first() == Some(&b'T')
            && id != b"TXXX"
            && let Some(text) = raw::frame_text(frame, major)
        {
            let values = if major < 4 && raw::SLASH_LISTS.contains(&id) {
                raw::slash_values(&text).join("\0")
            } else {
                text
            };
            return (id.to_vec(), 0, values.into_bytes());
        }
    }
    (id.to_vec(), frame.flags, frame.body.clone())
}

fn id3(before: Option<&Id3>, after: Option<&Id3>, change: &Change) -> io::Result<()> {
    let Some(before) = before else {
        return Ok(());
    };
    let after = after.ok_or_else(|| lost("the ID3 tag"))?;
    let converted = before.major != after.major;
    if converted && !matches!(change.artist, Some(Some(_))) {
        return Err(lost("the ID3 version"));
    }
    let kept = |tag: &Id3| -> Vec<(Vec<u8>, u16, Vec<u8>)> {
        tag.frames
            .iter()
            .filter(|f| !raw::edits_frame(change, f, tag.major))
            .map(|f| meaning(f, tag.major, converted))
            .collect()
    };
    let (a, b) = (kept(before), kept(after));
    let missing = a.iter().zip(&b).find(|(a, b)| a != b).map(|(a, _)| a);
    if let Some((id, ..)) = missing.or_else(|| a.get(b.len())) {
        return Err(lost(&format!("the {} frame", String::from_utf8_lossy(id))));
    }
    same(a.len(), b.len(), "the ID3 frames")
}

fn stream(before: &[u8], after: &[u8], change: &Change) -> io::Result<()> {
    let (a, b) = (raw::parse_stream(before)?, raw::parse_stream(after)?);
    same(a.prefix, b.prefix, "the start of the file")?;
    id3(a.id3.as_ref(), b.id3.as_ref(), change)?;
    same(a.audio, b.audio, "the audio or a tag block beside it")?;
    same(a.suffix, b.suffix, "the Lyrics3 tag")?;
    let ape = |s: &raw::Stream| {
        s.ape.as_ref().map(|ape| {
            ape.items
                .iter()
                .filter(|i| !raw::edits_ape(change, &i.key))
                .cloned()
                .collect::<Vec<_>>()
        })
    };
    same(ape(&a), ape(&b), "the APE tag")?;
    same(a.v1.len(), b.v1.len(), "the ID3v1 tag")?;
    if a.v1.len() != 128 {
        return Ok(());
    }
    // A new track number takes the end of a long comment.
    let edited = [
        change.title.is_some(),
        change.artist.is_some(),
        change.album.is_some(),
        change.year.is_some(),
        change.comment.is_some() || change.track.is_some(),
        change.track.is_some(),
        change.genre.is_some(),
    ];
    for ((from, to), edited) in raw::v1_fields(a.v1).into_iter().zip(edited) {
        if !edited {
            same(&a.v1[from..to], &b.v1[from..to], "the ID3v1 tag")?;
        }
    }
    Ok(())
}

// ---- WAV and AIFF ---------------------------------------------------------

fn form(before: &[u8], after: &[u8], change: &Change) -> io::Result<()> {
    let (big, _, a, a_end) = raw::form(before)?;
    let (_, _, b, b_end) = raw::form(after)?;
    same(a_end, b_end, "the end of the file")?;
    let is_tag = |c: &raw::Chunk| c.id().eq_ignore_ascii_case(b"id3 ");
    let tag = |list: &[raw::Chunk]| -> io::Result<Option<Id3>> {
        list.iter()
            .find(|c| is_tag(c))
            .map(|c| raw::parse_id3(c.data(big)))
            .transpose()
    };
    id3(tag(&a)?.as_ref(), tag(&b)?.as_ref(), change)?;
    let fields = raw::info_fields(change, big);
    let edited = |id: &[u8]| fields.iter().any(|(f, _)| *f == id);
    let kept = |list: &[raw::Chunk]| -> io::Result<Vec<Vec<u8>>> {
        let mut out = Vec::new();
        for c in list.iter().filter(|c| !is_tag(c)) {
            if !big
                && c.id() == b"LIST"
                && let Some(inner) = c.data(big).strip_prefix(b"INFO")
            {
                for part in raw::chunks(inner, big)? {
                    if !edited(part.id()) {
                        out.push(part.0.to_vec());
                    }
                }
            } else if !(big && edited(c.id())) {
                out.push(c.0.to_vec());
            }
        }
        Ok(out)
    };
    same(kept(&a)?, kept(&b)?, "a chunk of the file")
}

// ---- Vorbis comments ------------------------------------------------------

/// The values under each name the patch leaves alone, in order.
type Comments = BTreeMap<String, Vec<Vec<u8>>>;

fn edits_comment(change: &Change, key: &str) -> bool {
    let is = |keys: &[&str]| keys.contains(&key);
    (change.title.is_some() && is(&["TITLE"]))
        || (change.artist.is_some() && is(&["ARTIST"]))
        || (change.album_artist.is_some() && is(&["ALBUMARTIST", "ALBUM ARTIST"]))
        || (change.album.is_some() && is(&["ALBUM"]))
        || (change.year.is_some() && is(&["DATE", "YEAR"]))
        || (change.track.is_some() && is(&["TRACKNUMBER", "TRACKNUM", "TRACKTOTAL"]))
        || (change.disc.is_some() && is(&["DISCNUMBER", "DISC", "DISCTOTAL"]))
        || (change.genre.is_some() && is(&["GENRE"]))
        || (change.comment.is_some() && is(&["COMMENT", "DESCRIPTION"]))
        || (change.cover.is_some() && is(&["METADATA_BLOCK_PICTURE", "COVERART", "COVERARTMIME"]))
}

/// A Vorbis comment list: vendor, count, then `KEY=value` entries.
///
/// Also gives what follows the entries, without padding.
fn comments<'a>(mut data: &'a [u8], change: &Change) -> io::Result<(Comments, &'a [u8])> {
    let damaged = || refuse("the comments are damaged and cannot be rewritten safely");
    let mut next = |length: Option<usize>| -> io::Result<&'a [u8]> {
        let length = match length {
            Some(n) => n,
            None => {
                let (n, rest) = data.split_first_chunk::<4>().ok_or_else(damaged)?;
                data = rest;
                u32::from_le_bytes(*n) as usize
            }
        };
        let (value, rest) = data.split_at_checked(length).ok_or_else(damaged)?;
        data = rest;
        Ok(value)
    };
    next(None)?;
    let count = next(Some(4))?;
    let count = u32::from_le_bytes([count[0], count[1], count[2], count[3]]);
    let mut out = Comments::new();
    for _ in 0..count {
        let entry = next(None)?;
        let at = entry.iter().position(|&b| b == b'=').unwrap_or(entry.len());
        let key = String::from_utf8_lossy(&entry[..at]).to_ascii_uppercase();
        if !edits_comment(change, &key) {
            let value = entry.get(at + 1..).unwrap_or_default().to_vec();
            out.entry(key).or_default().push(value);
        }
    }
    let end = data.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    // A lone framing bit says nothing: Vorbis ends with one, and some files
    // carry it over into Opus, where lofty leaves it out.
    let rest = match &data[..end] {
        [1] => &[],
        rest => rest,
    };
    Ok((out, rest))
}

fn same_comments(before: &Comments, after: &Comments) -> io::Result<()> {
    let changed = before
        .iter()
        .find(|(k, v)| after.get(*k) != Some(v))
        .map(|(k, _)| k);
    if let Some(key) = changed {
        return Err(lost(&format!("the {key} comment")));
    }
    same(before.len(), after.len(), "the comments")
}

// ---- FLAC -----------------------------------------------------------------

struct Flac<'a> {
    /// An ID3v2 tag or junk in front.
    prefix: &'a [u8],
    /// Every block but comments and padding.
    blocks: Vec<(u8, &'a [u8])>,
    comments: Comments,
    audio: &'a [u8],
}

fn parse_flac<'a>(data: &'a [u8], change: &Change) -> io::Result<Flac<'a>> {
    let damaged = || refuse("the FLAC blocks are damaged and cannot be rewritten safely");
    let start = data
        .windows(4)
        .take(1 << 20)
        .position(|w| w == b"fLaC")
        .ok_or_else(damaged)?;
    let mut pos = start + 4;
    let mut blocks = Vec::new();
    let mut list = Comments::new();
    loop {
        let head = data.get(pos..pos + 4).ok_or_else(damaged)?;
        let kind = head[0] & 0x7f;
        let length = u32::from_be_bytes([0, head[1], head[2], head[3]]) as usize;
        let body = data.get(pos + 4..pos + 4 + length).ok_or_else(damaged)?;
        pos += 4 + length;
        match kind {
            1 if body.iter().all(|&b| b == 0) => {}
            4 => {
                let (found, rest) = comments(body, change)?;
                if !rest.is_empty() {
                    return Err(refuse("the comment block holds more than it says"));
                }
                list = found;
            }
            6 if change.cover.is_some() => {}
            _ => blocks.push((kind, body)),
        }
        if head[0] & 0x80 != 0 {
            break;
        }
    }
    Ok(Flac {
        prefix: &data[..start],
        blocks,
        comments: list,
        audio: &data[pos..],
    })
}

fn flac(before: &[u8], after: &[u8], change: &Change) -> io::Result<()> {
    let (a, b) = (parse_flac(before, change)?, parse_flac(after, change)?);
    same(a.prefix, b.prefix, "the tag in front of the audio")?;
    same_comments(&a.comments, &b.comments)?;
    same(a.blocks, b.blocks, "a picture or other metadata block")?;
    same(a.audio, b.audio, "the audio")
}

// ---- Ogg ------------------------------------------------------------------

/// The packets of the first logical stream, and the bytes of any other.
fn packets(mut data: &[u8]) -> io::Result<(Vec<Vec<u8>>, Vec<u8>)> {
    let damaged = || refuse("the Ogg pages are damaged and cannot be rewritten safely");
    let mut serial = None;
    let mut out = Vec::new();
    let mut packet = Vec::new();
    let mut others = Vec::new();
    while !data.is_empty() {
        let head = data.get(..27).ok_or_else(damaged)?;
        if !head.starts_with(b"OggS") {
            return Err(damaged());
        }
        let table = data
            .get(27..27 + usize::from(head[26]))
            .ok_or_else(damaged)?;
        let length: usize = table.iter().map(|&n| usize::from(n)).sum();
        let start = 27 + table.len();
        let mut body = data.get(start..start + length).ok_or_else(damaged)?;
        if *serial.get_or_insert(&head[14..18]) == &head[14..18] {
            for &n in table {
                let (part, rest) = body.split_at(usize::from(n));
                packet.extend(part);
                body = rest;
                if n < 255 {
                    out.push(std::mem::take(&mut packet));
                }
            }
        } else {
            others.extend(body);
        }
        data = &data[start + length..];
    }
    Ok((out, others))
}

/// The comments of the second packet.
fn tags<'a>(packets: &'a [Vec<u8>], change: &Change) -> io::Result<(Comments, &'a [u8])> {
    let second = packets.get(1).map(Vec::as_slice).unwrap_or_default();
    let body = second
        .strip_prefix(b"OpusTags")
        .or_else(|| second.strip_prefix(b"\x03vorbis"))
        .ok_or_else(|| refuse("the comments were not found"))?;
    comments(body, change)
}

fn ogg(before: &[u8], after: &[u8], change: &Change) -> io::Result<()> {
    let ((a, a_others), (b, b_others)) = (packets(before)?, packets(after)?);
    let ((a_list, a_rest), (b_list, b_rest)) = (tags(&a, change)?, tags(&b, change)?);
    same_comments(&a_list, &b_list)?;
    // Opus may keep binary data there.
    same(a_rest, b_rest, "data after the comments")?;
    same(a.len(), b.len(), "audio packets")?;
    let rest = |p: &[Vec<u8>]| {
        p.iter()
            .enumerate()
            .filter(|(i, _)| *i != 1)
            .all(|(i, packet)| b.get(i) == Some(packet))
    };
    same(true, rest(&a), "the audio")?;
    same(a_others, b_others, "another stream")
}

// ---- MP4 ------------------------------------------------------------------

/// The boxes of `data`: name and contents.
fn boxes(mut data: &[u8]) -> io::Result<Vec<([u8; 4], &[u8])>> {
    let damaged = || refuse("the MP4 boxes are damaged and cannot be rewritten safely");
    let mut out = Vec::new();
    while data.len() >= 8 {
        let small = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
        let name = [data[4], data[5], data[6], data[7]];
        let (size, header) = match small {
            0 => (data.len(), 8),
            1 => {
                let large = data.get(8..16).ok_or_else(damaged)?;
                let large = large.iter().fold(0u64, |n, &b| n << 8 | u64::from(b));
                (usize::try_from(large).map_err(refuse)?, 16)
            }
            n => (n as usize, 8),
        };
        let body = data.get(header..size).ok_or_else(damaged)?;
        out.push((name, body));
        data = &data[size..];
    }
    // QuickTime may end a list with zeros; anything else is damage.
    if data.iter().any(|&b| b != 0) {
        return Err(damaged());
    }
    Ok(out)
}

#[derive(Default)]
struct Mp4<'a> {
    /// Media data, in order.
    media: Vec<&'a [u8]>,
    /// The metadata items the patch leaves alone, by name.
    items: BTreeMap<Vec<u8>, Vec<u8>>,
    /// Everything else under `udta`, such as chapters.
    others: Vec<([u8; 4], &'a [u8])>,
    /// For each track, where its chunks start, counted from the media data.
    tracks: Vec<Vec<u64>>,
}

fn edits_item(change: &Change, name: &[u8]) -> bool {
    (change.title.is_some() && name == b"\xa9nam")
        || (change.artist.is_some() && name == b"\xa9ART")
        || (change.album_artist.is_some() && name == b"aART")
        || (change.album.is_some() && name == b"\xa9alb")
        || (change.year.is_some() && name == b"\xa9day")
        || (change.track.is_some() && name == b"trkn")
        || (change.disc.is_some() && name == b"disk")
        || (change.genre.is_some() && (name == b"\xa9gen" || name == b"gnre"))
        || (change.comment.is_some() && name == b"\xa9cmt")
        || (change.cover.is_some() && name == b"covr")
}

fn parse_mp4<'a>(data: &'a [u8], change: &Change) -> io::Result<Mp4<'a>> {
    let mut out = Mp4::default();
    let mut chunks = Vec::new();
    // Where each media box's contents start in the file.
    let mut media_at = Vec::new();
    for (name, body) in boxes(data)? {
        match &name {
            b"mdat" => {
                media_at.push((body.as_ptr() as usize - data.as_ptr() as usize) as u64);
                out.media.push(body);
            }
            b"moov" => {
                for (name, body) in boxes(body)? {
                    match &name {
                        b"trak" => chunks.push(chunk_offsets(body)?),
                        b"udta" => udta(body, change, &mut out)?,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    out.tracks = chunks
        .into_iter()
        .map(|offsets| {
            offsets
                .into_iter()
                .map(|o| {
                    let before = media_at.iter().filter(|&&at| at <= o).count();
                    let at = before.checked_sub(1).map_or(0, |i| media_at[i]);
                    // Which media box, and where in it.
                    (before as u64) << 48 | (o - at)
                })
                .collect()
        })
        .collect();
    Ok(out)
}

/// The `stco` or `co64` table of a track.
fn chunk_offsets(trak: &[u8]) -> io::Result<Vec<u64>> {
    let mut data = trak;
    for wanted in [b"mdia", b"minf", b"stbl"] {
        data = boxes(data)?
            .into_iter()
            .find(|(name, _)| name == wanted)
            .map_or(&[][..], |(_, body)| body);
    }
    for (name, body) in boxes(data)? {
        let width = match &name {
            b"stco" => 4,
            b"co64" => 8,
            _ => continue,
        };
        // A version word and a count come first.
        return Ok(body
            .get(8..)
            .unwrap_or_default()
            .chunks_exact(width)
            .map(|c| c.iter().fold(0, |n, &b| n << 8 | u64::from(b)))
            .collect());
    }
    Ok(Vec::new())
}

fn udta<'a>(data: &'a [u8], change: &Change, out: &mut Mp4<'a>) -> io::Result<()> {
    for (name, body) in boxes(data)? {
        if &name != b"meta" {
            out.others.push((name, body));
            continue;
        }
        // `meta` starts with a version word.
        let inner = body.get(4..).unwrap_or_default();
        for (name, body) in boxes(inner)? {
            match &name {
                b"ilst" => {
                    for (name, body) in boxes(body)? {
                        item(name, body, change, out)?;
                    }
                }
                b"hdlr" | b"free" => {}
                _ => out.others.push((name, body)),
            }
        }
    }
    Ok(())
}

/// One item of `ilst`: the values of its `data` boxes, under its name.
fn item(name: [u8; 4], body: &[u8], change: &Change, out: &mut Mp4) -> io::Result<()> {
    if edits_item(change, &name) || &name == b"free" {
        return Ok(());
    }
    let mut key = name.to_vec();
    let mut value = Vec::new();
    for (part, data) in boxes(body)? {
        match &part {
            // Freeform items are told apart by these.
            b"mean" | b"name" => key.extend(data),
            // A type and a locale with nothing after them says nothing.
            _ if data.len() <= 8 => {}
            _ => {
                value.extend(part);
                value.extend(data);
            }
        }
    }
    if !value.is_empty() {
        out.items.entry(key).or_default().extend(value);
    }
    Ok(())
}

fn mp4(before: &[u8], after: &[u8], change: &Change) -> io::Result<()> {
    let (a, b) = (parse_mp4(before, change)?, parse_mp4(after, change)?);
    same(a.media, b.media, "the audio")?;
    same(a.tracks, b.tracks, "a track or where its audio starts")?;
    let changed = a
        .items
        .iter()
        .find(|(k, v)| b.items.get(*k) != Some(v))
        .map(|(k, _)| k);
    if let Some(key) = changed {
        return Err(lost(&format!("the {} item", String::from_utf8_lossy(key))));
    }
    same(a.items.len(), b.items.len(), "the metadata items")?;
    same(a.others, b.others, "chapters or other metadata")
}

//! Exportify CSV parsing and matching, and the Missing Songs playlist.
//!
//! [`import`] changes `playlists` in memory; the caller saves them with
//! `Store::save_playlists`, as it does after the `accept`/`dismiss` calls.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

use crate::ids::time_and_random;
use crate::metadata::js_trim;
use crate::store::{MissingEntry, PlRef, Playlist, Refs};
use crate::{Library, Random, Track};

/// Suggestions kept per missing song.
pub const MAX_SUGGESTIONS: usize = 4;

// ---- CSV ------------------------------------------------------------------

/// Quoted fields, doubled quotes, any line ending. Blank rows are dropped.
pub fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c != '"' {
                field.push(c);
            } else if chars.peek() == Some(&'"') {
                field.push('"');
                chars.next();
            } else {
                quoted = false;
            }
        } else {
            match c {
                '"' => quoted = true,
                ',' => row.push(std::mem::take(&mut field)),
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    rows.push(std::mem::take(&mut row));
                }
                _ => field.push(c),
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.retain(|r| r.iter().any(|f| !f.is_empty()));
    rows
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CsvColumns {
    pub title: Option<usize>,
    pub artist: Option<usize>,
    pub album: Option<usize>,
    pub duration: Option<usize>,
}

/// Finds the columns by header name (`mapCsvColumns`).
pub fn map_csv_columns(header: &[String]) -> CsvColumns {
    let names: Vec<String> = header
        .iter()
        .map(|h| js_trim(&h.to_lowercase()).to_string())
        .collect();
    let find = |tests: &[&dyn Fn(&str) -> bool]| {
        tests
            .iter()
            .find_map(|test| names.iter().position(|h| test(h)))
    };
    CsvColumns {
        title: find(&[
            &|h| h == "track name",
            &|h| h.contains("track name"),
            &|h| h == "name",
            &|h| h.contains("title"),
        ]),
        artist: find(&[&|h| h.contains("artist name"), &|h| h == "artist", &|h| {
            h.contains("artist")
        }]),
        album: find(&[&|h| h.contains("album name"), &|h| h == "album"]),
        duration: find(&[&|h| h.contains("duration")]),
    }
}

// ---- Normalising ----------------------------------------------------------

fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("fixed pattern")
}

static DIACRITIC: LazyLock<Regex> = LazyLock::new(|| pattern(r"\p{Diacritic}"));
static NOT_WORD: LazyLock<Regex> = LazyLock::new(|| pattern(r"[^\p{L}\p{N}]+"));

const VERSION_WORDS: &str = "feat|with|remaster|remastered|live|remix|edit|version|mono|stereo|acoustic|demo|bonus|deluxe|anniversary|instrumental|mix|radio|take|explicit";

/// `(… live …)`, `[… edit …]`, ` - … remaster …` and a trailing `feat. …`.
static TITLE_NOISE: LazyLock<[Regex; 4]> = LazyLock::new(|| {
    // ASCII word boundaries and JavaScript's `\s` and `.`.
    let word = format!(r"(?-u:\b)(?:{VERSION_WORDS})(?-u:\b)");
    let dot = r"[^\n\r\x{2028}\x{2029}]";
    let space = r"[\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}]";
    [
        pattern(&format!(r"\([^)]*{word}[^)]*\)")),
        pattern(&format!(r"\[[^\]]*{word}[^\]]*\]")),
        pattern(&format!(r"{space}[-–—]{space}{dot}*{word}{dot}*$")),
        pattern(&format!(r"(?-u:\b)feat\.?(?-u:\b){dot}*$")),
    ]
});

static ARTIST_SPLIT: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)[,;]|&|(?-u:\b)feat\.?(?-u:\b)|(?-u:\b)with(?-u:\b)"));

/// NFD without diacritics, lowercase, `&` as "and", letters and digits only.
pub fn norm_base(s: &str) -> String {
    let decomposed: String = s.nfd().collect();
    let lower = DIACRITIC
        .replace_all(&decomposed, "")
        .to_lowercase()
        .replace('&', " and ");
    js_trim(&NOT_WORD.replace_all(&lower, " ")).to_string()
}

pub fn norm_title(s: &str) -> String {
    let mut x = s.to_lowercase();
    for noise in TITLE_NOISE.iter() {
        x = noise.replace_all(&x, "").into_owned();
    }
    norm_base(&x)
}

/// The first artist only.
pub fn norm_artist(s: &str) -> String {
    norm_base(ARTIST_SPLIT.split(s).next().unwrap_or(""))
}

// ---- Similarity -----------------------------------------------------------

/// Edit distance over UTF-16 code units, as JavaScript counts.
fn distance(a: &[u16], b: &[u16], row: &mut Vec<usize>) -> usize {
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    row.clear();
    row.extend(0..=b.len());
    for (i, &x) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, &y) in b.iter().enumerate() {
            let up = row[j + 1];
            row[j + 1] = (up + 1).min(row[j] + 1).min(diagonal + usize::from(x != y));
            diagonal = up;
        }
    }
    row[b.len()]
}

fn similarity_utf16(a: &[u16], b: &[u16], row: &mut Vec<usize>) -> f64 {
    let longest = a.len().max(b.len());
    if longest == 0 {
        return 1.0;
    }
    1.0 - distance(a, b, row) as f64 / longest as f64
}

/// 1 for identical strings, 0 for nothing in common (`stringSim`).
pub fn string_sim(a: &str, b: &str) -> f64 {
    let a: Vec<u16> = a.encode_utf16().collect();
    let b: Vec<u16> = b.encode_utf16().collect();
    similarity_utf16(&a, &b, &mut Vec::new())
}

// ---- Matching -------------------------------------------------------------

/// One CSV row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpotifyRow {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: Option<f64>,
}

struct Local<'a> {
    track: &'a Track,
    title: String,
    title_units: Vec<u16>,
    artist: String,
    artist_units: Vec<u16>,
    album_artist: String,
    album: String,
}

/// The library normalised once, for matching many rows.
pub struct Matcher<'a> {
    tracks: Vec<Local<'a>>,
    by_title: HashMap<String, Vec<usize>>,
}

impl<'a> Matcher<'a> {
    pub fn new(library: &'a Library) -> Self {
        let tracks: Vec<Local<'a>> = library
            .tracks
            .iter()
            .map(|t| {
                let title = norm_title(&t.title);
                let artist = norm_artist(&t.artist);
                Local {
                    track: t,
                    title_units: title.encode_utf16().collect(),
                    title,
                    artist_units: artist.encode_utf16().collect(),
                    artist,
                    album_artist: norm_artist(&t.album_artist),
                    album: norm_title(&t.album),
                }
            })
            .collect();
        let mut by_title: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, l) in tracks.iter().enumerate() {
            if !l.title.is_empty() {
                by_title.entry(l.title.clone()).or_default().push(i);
            }
        }
        Self { tracks, by_title }
    }

    /// The best local track with the same title and a compatible artist
    /// (`matchSpotifyRow`).
    pub fn find(&self, row: &SpotifyRow) -> Option<&'a Track> {
        let candidates = self.by_title.get(&norm_title(&row.title))?;
        let a = norm_artist(&row.artist);
        let album = norm_title(&row.album);
        let mut best = None;
        let mut best_score = -1.0;
        for l in candidates.iter().map(|&i| &self.tracks[i]) {
            let (ta, taa) = (&l.artist, &l.album_artist);
            let exact = *ta == a || *taa == a;
            let artist_ok = a.is_empty()
                || exact
                || ta.contains(&a)
                || a.contains(ta)
                || taa.contains(&a)
                || a.contains(taa);
            if !artist_ok {
                continue;
            }
            let mut score = 2.0;
            if exact {
                score += 2.0;
            }
            if l.album == album {
                score += 1.0;
            }
            if let Some(ms) = row.duration_ms.filter(|&ms| ms != 0.0)
                && l.track.duration != 0
            {
                let diff = (f64::from(l.track.duration) - ms / 1000.0).abs();
                if diff <= 4.0 {
                    score += 1.0;
                }
                score -= diff * 0.02;
            }
            if score > best_score {
                best_score = score;
                best = Some(l.track);
            }
        }
        best
    }

    /// Paths of up to four tracks that look like the row (`closeMatches`).
    pub fn close_matches(&self, row: &SpotifyRow) -> Vec<String> {
        let title: Vec<u16> = norm_title(&row.title).encode_utf16().collect();
        if title.is_empty() {
            return Vec::new();
        }
        let artist: Vec<u16> = norm_artist(&row.artist).encode_utf16().collect();
        let mut buffer = Vec::new();
        let mut scored: Vec<(&Track, f64)> = Vec::new();
        for l in &self.tracks {
            let longest = title.len().max(l.title_units.len());
            if l.title_units.is_empty()
                || l.title_units.len().abs_diff(title.len()) as f64 > longest as f64 * 0.5
            {
                continue;
            }
            let ts = similarity_utf16(&title, &l.title_units, &mut buffer);
            if ts < 0.5 {
                continue;
            }
            // With no artist on either side, stay neutral.
            let artists = if artist.is_empty() || l.artist_units.is_empty() {
                0.5
            } else {
                similarity_utf16(&artist, &l.artist_units, &mut buffer)
            };
            let score = ts * 0.7 + artists * 0.3;
            if score >= 0.55 {
                scored.push((l.track, score));
            }
        }
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut seen = HashSet::new();
        scored
            .iter()
            .map(|(t, _)| t.path.to_string_lossy().into_owned())
            .filter(|p| seen.insert(p.clone()))
            .take(MAX_SUGGESTIONS)
            .collect()
    }
}

// ---- Import ---------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct CsvFile {
    /// The file name, which names the playlist.
    pub name: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Imported {
    pub playlist_id: String,
    pub total: usize,
    pub matched: usize,
    /// "Title — Artist" of each unmatched row.
    pub missing: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CsvResult {
    /// The playlist's name, or the file's when it failed.
    pub name: String,
    pub outcome: Result<Imported, String>,
}

/// What reached the Missing Songs playlist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingSummary {
    pub playlist_id: String,
    pub added: usize,
    pub total: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportReport {
    pub results: Vec<CsvResult>,
    pub missing: Option<MissingSummary>,
}

/// `parseInt(s, 10)`, `None` for NaN.
fn parse_int(s: &str) -> Option<f64> {
    let s = s.trim_start_matches(crate::metadata::is_js_space);
    let (sign, rest) = match s.as_bytes().first() {
        Some(b'-') => (-1.0, &s[1..]),
        Some(b'+') => (1.0, &s[1..]),
        _ => (1.0, s),
    };
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse::<f64>().ok().map(|n| sign * n)
}

/// The data rows that have a title, or why the file cannot be read.
pub fn read_rows(text: &str) -> Result<Vec<SpotifyRow>, String> {
    let rows = parse_csv(text);
    if rows.len() < 2 {
        return Err("Empty or unreadable CSV".to_string());
    }
    let cols = map_csv_columns(&rows[0]);
    let Some(title) = cols.title else {
        return Err("No “Track Name” column found".to_string());
    };
    let cell = |r: &[String], i: Option<usize>| i.and_then(|i| r.get(i)).cloned();
    Ok(rows[1..]
        .iter()
        .map(|r| SpotifyRow {
            title: cell(r, Some(title)).unwrap_or_default(),
            artist: cell(r, cols.artist).unwrap_or_default(),
            album: cell(r, cols.album).unwrap_or_default(),
            duration_ms: cell(r, cols.duration).and_then(|s| parse_int(&s)),
        })
        .filter(|r| !js_trim(&r.title).is_empty())
        .collect())
}

fn missing_key(title: &str, artist: &str) -> String {
    format!("{}\0{}", norm_title(title), norm_artist(artist))
}

/// Each CSV becomes a playlist; unmatched rows go to the Missing Songs
/// playlist, once per title and artist (`importSpotifyCSVs`).
pub fn import(
    files: &[CsvFile],
    playlists: &mut Vec<Playlist>,
    refs: &Refs,
    now_ms: f64,
    random: &mut dyn Random,
) -> ImportReport {
    let matcher = Matcher::new(refs.library);
    let mut report = ImportReport::default();
    let mut unmatched: Vec<SpotifyRow> = Vec::new();
    for file in files {
        let items = match read_rows(&file.text) {
            Ok(items) => items,
            Err(why) => {
                report.results.push(CsvResult {
                    name: file.name.clone(),
                    outcome: Err(why),
                });
                continue;
            }
        };
        let mut seen = HashSet::new();
        let mut matched: Vec<String> = Vec::new();
        let mut missing = Vec::new();
        for row in &items {
            let first_artist = row.artist.split(',').next().unwrap_or("");
            match matcher.find(row) {
                Some(t) => {
                    if seen.insert(&t.path) {
                        matched.push(t.path.to_string_lossy().into_owned());
                    }
                }
                None => {
                    let mut label = js_trim(&row.title).to_string();
                    if !row.artist.is_empty() {
                        label.push_str(" — ");
                        label.push_str(js_trim(first_artist));
                    }
                    missing.push(label);
                    unmatched.push(SpotifyRow {
                        artist: first_artist.to_string(),
                        ..row.clone()
                    });
                }
            }
        }
        let stem = match file.name.len().checked_sub(4) {
            Some(cut) if file.name.is_char_boundary(cut) => {
                if file.name[cut..].eq_ignore_ascii_case(".csv") {
                    &file.name[..cut]
                } else {
                    &file.name
                }
            }
            _ => &file.name,
        };
        let name = match js_trim(stem) {
            "" => "Imported Playlist",
            name => name,
        };
        let description = format!(
            "Imported from Spotify · {} of {} songs matched",
            matched.len(),
            items.len()
        );
        let list = Playlist::new(name, &description, &matched, refs, now_ms, random);
        report.results.push(CsvResult {
            name: list.name.clone(),
            outcome: Ok(Imported {
                playlist_id: list.id.clone(),
                total: items.len(),
                matched: matched.len(),
                missing,
            }),
        });
        playlists.push(list);
    }
    report.missing = add_missing(&unmatched, &matcher, playlists, now_ms, random);
    report
}

fn add_missing(
    rows: &[SpotifyRow],
    matcher: &Matcher,
    playlists: &mut Vec<Playlist>,
    now_ms: f64,
    random: &mut dyn Random,
) -> Option<MissingSummary> {
    if rows.is_empty() {
        return None;
    }
    let at = match playlists.iter().position(Playlist::is_missing_songs) {
        Some(at) => at,
        None => {
            playlists.push(Playlist::new_missing(now_ms));
            playlists.len() - 1
        }
    };
    let list = &mut playlists[at];
    let entries = list.missing.get_or_insert_default();
    let mut existing: HashSet<String> = entries
        .iter()
        .map(|m| missing_key(&m.title, &m.artist))
        .collect();
    let mut added = 0;
    for row in rows {
        if !existing.insert(missing_key(&row.title, &row.artist)) {
            continue;
        }
        entries.push(MissingEntry {
            id: format!("ms_{}{added}", time_and_random(now_ms, 4, random)),
            title: js_trim(&row.title).to_string(),
            artist: js_trim(&row.artist).to_string(),
            album: js_trim(&row.album).to_string(),
            suggestions: matcher.close_matches(row),
            ..MissingEntry::default()
        });
        added += 1;
    }
    let total = entries.len();
    Some(MissingSummary {
        playlist_id: list.id.clone(),
        added,
        total,
    })
}

// ---- Missing Songs actions ------------------------------------------------

/// The suggestions of an entry that are still in the library, as shown.
pub fn suggested_tracks<'a>(entry: &MissingEntry, refs: &Refs<'a>) -> Vec<&'a Track> {
    entry
        .suggestions
        .iter()
        .filter_map(|p| refs.get(p))
        .collect()
}

fn entry_mut<'a>(list: &'a mut Playlist, entry_id: &str) -> Option<&'a mut MissingEntry> {
    list.missing.as_mut()?.iter_mut().find(|m| m.id == entry_id)
}

/// Links the suggestion into the playlist and drops the entry. Returns the
/// linked track (`None` also when the file has gone: the entry is dropped all
/// the same).
pub fn accept_match<'a>(
    list: &mut Playlist,
    entry_id: &str,
    path: &str,
    refs: &Refs<'a>,
) -> Option<&'a Track> {
    entry_mut(list, entry_id)?;
    let track = refs.get(path);
    if let Some(t) = track {
        let ids = list.refs_mut(refs);
        let id = PlRef::Id(t.id.clone());
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    remove_missing(list, entry_id);
    track
}

pub fn dismiss_suggestion(list: &mut Playlist, entry_id: &str, path: &str) {
    if let Some(entry) = entry_mut(list, entry_id) {
        entry.suggestions.retain(|p| p != path);
    }
}

pub fn dismiss_all_suggestions(list: &mut Playlist, entry_id: &str) {
    if let Some(entry) = entry_mut(list, entry_id) {
        entry.suggestions.clear();
    }
}

pub fn remove_missing(list: &mut Playlist, entry_id: &str) {
    if let Some(entries) = &mut list.missing {
        entries.retain(|m| m.id != entry_id);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::grouping::tests::{library, track};

    #[test]
    fn csv_quoting_and_line_endings() {
        let got = parse_csv("a,b,c\r\n\"x, y\",\"say \"\"hi\"\"\",\r\r\n,,\nlast,\"two\nlines\"");
        assert_eq!(
            got,
            vec![
                vec!["a", "b", "c"],
                vec!["x, y", "say \"hi\"", ""],
                vec!["last", "two\nlines"],
            ]
        );
        assert!(parse_csv("").is_empty());
    }

    fn header(s: &str) -> CsvColumns {
        map_csv_columns(&parse_csv(s)[0])
    }

    #[test]
    fn exportify_headers() {
        let c = header("Track URI,Track Name,Album Name,Artist Name(s),Release Date,Duration (ms)");
        assert_eq!(
            c,
            CsvColumns {
                title: Some(1),
                artist: Some(3),
                album: Some(2),
                duration: Some(5),
            }
        );
        // The exact name wins over an earlier partial one.
        assert_eq!(header("Old Track Name, Track Name ").title, Some(1));
        assert_eq!(header("Title,Artist").title, Some(0));
        assert_eq!(header("x,y"), CsvColumns::default());
    }

    #[test]
    fn title_noise() {
        assert_eq!(norm_title("Song (feat. Y) [Live]"), "song");
        assert_eq!(norm_title("Song – 2011 Remaster"), "song");
        assert_eq!(norm_title("Alive (Delivery)"), "alive delivery");
        assert_eq!(norm_title("Featherweight"), "featherweight");
        assert_eq!(norm_artist("Daft Punk; X"), "daft punk");
        assert_eq!(norm_artist("Withers"), "withers");
    }

    #[test]
    fn parse_int_like_javascript() {
        assert_eq!(parse_int(" 200000.5x"), Some(200000.0));
        assert_eq!(parse_int("-5"), Some(-5.0));
        assert_eq!(parse_int("abc"), None);
        assert_eq!(parse_int(""), None);
    }

    #[test]
    fn similarity_counts_utf16_units() {
        assert_eq!(string_sim("a😀", "ab"), 1.0 - 2.0 / 3.0);
    }

    fn row(title: &str, artist: &str, album: &str, secs: u32) -> SpotifyRow {
        SpotifyRow {
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            duration_ms: (secs > 0).then(|| f64::from(secs) * 1000.0),
        }
    }

    fn local(id: &str, title: &str, artist: &str, album: &str, secs: u32) -> Track {
        let mut t = track(id, title, artist, album);
        t.album_artist = artist.into();
        t.duration = secs;
        t
    }

    fn found(tracks: Vec<Track>, r: &SpotifyRow) -> Option<String> {
        let lib = library(tracks);
        Matcher::new(&lib).find(r).map(|t| t.id.clone())
    }

    #[test]
    fn matching_prefers_artist_album_and_length() {
        let tracks = || {
            vec![
                local("partial", "Song", "Ann Band", "Al", 200),
                local("exact", "Song", "Ann", "Other", 260),
                local("album", "Song (Remastered)", "Ann", "Al", 201),
                local("else", "Song", "Zed", "Al", 200),
            ]
        };
        assert_eq!(
            found(tracks(), &row("Song", "Ann", "Al", 200)).as_deref(),
            Some("album")
        );
        assert_eq!(found(tracks(), &row("Song", "Nobody", "", 0)), None);
        assert_eq!(found(tracks(), &row("Missing", "Ann", "", 0)), None);
    }

    #[test]
    fn a_wildly_different_length_scores_below_the_floor() {
        // 2 + 2 + 0 - 0.02 * 300 = -2, not above -1.
        let tracks = vec![local("a", "Song", "Ann", "Al", 500)];
        assert_eq!(found(tracks, &row("Song", "Ann", "x", 200)), None);
    }

    #[test]
    fn the_same_album_breaks_a_tie() {
        let tracks = vec![
            local("other", "Song", "Ann", "Other", 200),
            local("album", "Song", "Ann", "Al", 200),
        ];
        assert_eq!(
            found(tracks, &row("Song", "Ann", "Al", 200)).as_deref(),
            Some("album")
        );
    }

    #[test]
    fn a_weak_likeness_is_not_suggested() {
        // Half the title and none of the artist: 0.5 * 0.7 = 0.35.
        let lib = library(vec![local("a", "abcdwxyz", "qqq", "", 0)]);
        let got = Matcher::new(&lib).close_matches(&row("abcdefgh", "zzz", "", 0));
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn close_matches_are_ranked_and_capped() {
        let lib = library(vec![
            local("far", "Completely Other", "Ann", "", 0),
            local("b", "Midnight Citi", "Ann", "", 0),
            local("a", "Midnight City", "M83", "", 0),
            local("c", "Midnight Cit", "M83", "", 0),
            local("d", "Midnight", "M83", "", 0),
            local("e", "Midnight Cxxy", "Zzz", "", 0),
        ]);
        let got = Matcher::new(&lib).close_matches(&row("Midnight City", "M83", "", 0));
        assert_eq!(got.len(), 4);
        assert_eq!(got[0], "/m/a.flac");
        assert_eq!(got[1], "/m/c.flac");
        assert!(!got.contains(&"/m/far.flac".to_string()));
    }

    #[test]
    fn import_makes_playlists_and_one_missing_list() {
        let lib = library(vec![
            local("a", "One", "Ann", "Al", 200),
            local("b", "Two", "Bo", "Al", 200),
            local("c", "Threes", "Cy", "Al", 200),
        ]);
        let aliases = BTreeMap::new();
        let refs = Refs {
            library: &lib,
            path_aliases: &aliases,
        };
        let csv = "Track Name,Artist Name(s),Album Name,Duration (ms)\n\
                   One,Ann,Al,200000\n\
                   One,Ann,Al,200000\n\
                   Three,\"Cy, Dee\",Al,200000\n\
                   Three (Live),Cy,Al,200000\n\
                   ,Nobody,,\n";
        let files = [
            CsvFile {
                name: "Road Trip.CSV".into(),
                text: csv.into(),
            },
            CsvFile {
                name: "bad.csv".into(),
                text: "Track Name\n".into(),
            },
            CsvFile {
                name: "odd.csv".into(),
                text: "x,y\n1,2\n".into(),
            },
        ];
        let mut playlists = Vec::new();
        let report = import(&files, &mut playlists, &refs, 1000.0, &mut || 0.0);

        assert_eq!(report.results[0].name, "Road Trip");
        let done = report.results[0].outcome.as_ref().expect("imported");
        assert_eq!((done.total, done.matched), (4, 1));
        assert_eq!(done.missing, ["Three — Cy", "Three (Live) — Cy"]);
        assert_eq!(
            report.results[1].outcome,
            Err("Empty or unreadable CSV".to_string())
        );
        assert_eq!(
            report.results[2].outcome,
            Err("No “Track Name” column found".to_string())
        );
        assert_eq!(playlists.len(), 2);
        assert_eq!(playlists[0].ids, Some(vec![PlRef::Id("a".into())]));
        assert_eq!(
            playlists[0].description,
            "Imported from Spotify · 1 of 4 songs matched"
        );
        let summary = report.missing.expect("missing list");
        // The live version is the same song.
        assert_eq!((summary.added, summary.total), (1, 1));
        let entry = playlists[1].missing.as_ref().expect("entries")[0].clone();
        assert_eq!(
            (entry.title.as_str(), entry.artist.as_str()),
            ("Three", "Cy")
        );
        assert_eq!(entry.suggestions, ["/m/c.flac"]);
        assert_eq!(suggested_tracks(&entry, &refs)[0].id, "c");

        // Importing again adds nothing to the same list.
        let again = import(&files[..1], &mut playlists, &refs, 2000.0, &mut || 0.0);
        assert_eq!(again.missing.expect("summary").added, 0);
        assert_eq!(playlists.len(), 3);

        let list = &mut playlists[1];
        dismiss_suggestion(list, &entry.id, "/m/c.flac");
        assert!(
            list.missing.as_ref().expect("entries")[0]
                .suggestions
                .is_empty()
        );
        let linked = accept_match(list, &entry.id, "/m/c.flac", &refs).map(|t| t.id.clone());
        assert_eq!(linked.as_deref(), Some("c"));
        assert_eq!(list.ids, Some(vec![PlRef::Id("c".into())]));
        assert_eq!(list.missing, Some(vec![]));
    }

    #[test]
    fn dismiss_all_and_remove() {
        let mut list = Playlist::new_missing(0.0);
        list.missing = Some(vec![MissingEntry {
            id: "m".into(),
            suggestions: vec!["/a".into()],
            ..MissingEntry::default()
        }]);
        dismiss_all_suggestions(&mut list, "m");
        assert!(
            list.missing.as_ref().expect("entries")[0]
                .suggestions
                .is_empty()
        );
        remove_missing(&mut list, "m");
        assert_eq!(list.missing, Some(vec![]));
    }
}

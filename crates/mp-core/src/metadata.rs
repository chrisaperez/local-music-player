//! Genre and artist rules, file-name
//! fallbacks, the track fingerprint, move re-linking and duplicate detection.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::{Duplicate, Track, TrackId};

/// The characters of JavaScript's `\s` and `String.prototype.trim`.
const JS_SPACE: &str = r"\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";

/// JavaScript's idea of white space: unlike `char::is_whitespace` it includes
/// U+FEFF and excludes U+0085.
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t'..='\r'
            | ' '
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

/// `String.prototype.trim`.
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// JavaScript's `<` on strings: by UTF-16 code unit.
pub fn cmp_utf16(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

fn pattern(source: &str) -> Regex {
    Regex::new(&source.replace("{S}", JS_SPACE)).expect("fixed pattern")
}

static DIACRITIC: LazyLock<Regex> = LazyLock::new(|| pattern(r"\p{Diacritic}"));

/// NFD, strip diacritics, lowercase, collapse white space. It does not
/// recompose, so it also drops Japanese voicing marks and `ー`.
pub fn norm_name(s: &str) -> String {
    let decomposed: String = s.nfd().collect();
    let lower = DIACRITIC.replace_all(&decomposed, "").to_lowercase();
    let mut out = String::with_capacity(lower.len());
    for word in lower.split(is_js_space).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

// ---- Genres ---------------------------------------------------------------

fn genre_alias(normalized: &str) -> Option<&'static str> {
    Some(match normalized {
        "rhythm and blues" | "rhythm & blues" | "rnb" | "r'n'b" | "r n b" | "r and b" => "r&b",
        "hip hop" | "hiphop" => "hip-hop",
        "lo fi" | "lofi" => "lo-fi",
        "drum and bass" | "dnb" | "d&b" | "drum n bass" | "drum'n'bass" => "drum & bass",
        "j pop" | "jpop" => "j-pop",
        "k pop" | "kpop" => "k-pop",
        "citypop" => "city pop",
        "synthpop" | "synth pop" => "synth-pop",
        "neo soul" | "neosoul" => "neo-soul",
        "electronica" => "electronic",
        "alt rock" => "alternative rock",
        "prog rock" => "progressive rock",
        "psych rock" => "psychedelic rock",
        "singer/songwriter" | "singer songwriter" => "singer-songwriter",
        "soundtracks" | "ost" | "original soundtrack" => "soundtrack",
        _ => return None,
    })
}

pub fn canonical_genre(genre: &str) -> String {
    let n = norm_name(genre);
    genre_alias(&n).map_or(n, str::to_string)
}

/// `"R&B, Pop, rock"` to `["r&b", "pop", "rock"]`. Multiple tag values are
/// joined with `,` or `;` before the call.
pub fn parse_genres(raw: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in raw.split([';', ',']) {
        let g = canonical_genre(part);
        if !g.is_empty() && !out.contains(&g) {
            out.push(g);
        }
    }
    out
}

static WORD_START: LazyLock<Regex> = LazyLock::new(|| pattern(r"(^|[{S}\-/&(])(\p{L})"));

/// Canonical id to the label shown (`hip-hop` to `Hip-Hop`).
pub fn display_genre(genre: &str) -> String {
    let id = canonical_genre(genre);
    let fixed = match id.as_str() {
        "r&b" => "R&B",
        "edm" => "EDM",
        "idm" => "IDM",
        "ost" => "OST",
        "j-pop" => "J-Pop",
        "k-pop" => "K-Pop",
        "uk garage" => "UK Garage",
        _ => {
            return WORD_START
                .replace_all(&id, |c: &regex::Captures| {
                    format!("{}{}", &c[1], c[2].to_uppercase())
                })
                .into_owned();
        }
    };
    fixed.to_string()
}

// ---- Artists --------------------------------------------------------------

// Never splits on a bare "&" or "/": those are part of real band names.
static PRIMARY_SPLIT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)[{S}]*(?:,|;|(?-u:\b)feat\.?[{S}]|(?-u:\b)featuring[{S}]|(?-u:\b)ft\.?[{S}])[{S}]*",
    )
});

static CREDIT_SPLIT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)[{S}]*(?:,|;|(?-u:\b)feat\.?[{S}]|(?-u:\b)featuring[{S}]|(?-u:\b)ft\.?[{S}]|&|(?-u:\b)x[{S}]|×)[{S}]*",
    )
});

/// First credited artist: `"A feat. B"` to `"A"`.
pub fn primary_artist_name(s: &str) -> String {
    let raw = js_trim(s);
    if raw.is_empty() {
        return String::new();
    }
    let first = js_trim(PRIMARY_SPLIT.split(raw).next().unwrap_or(""));
    if first.is_empty() { raw } else { first }.to_string()
}

/// Every credited artist, for search matching only. When there are several the
/// whole string comes first.
pub fn split_artist_credits(s: &str) -> Vec<String> {
    let raw = js_trim(s);
    if raw.is_empty() {
        return Vec::new();
    }
    let mut parts: Vec<String> = CREDIT_SPLIT
        .split(raw)
        .map(js_trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
    if parts.len() > 1 && !parts.iter().any(|p| p == raw) {
        parts.insert(0, raw.to_string());
    }
    if parts.is_empty() {
        parts.push(raw.to_string());
    }
    parts
}

/// Built-in alias groups; the first entry of each is the canonical form.
const ARTIST_ALIAS_GROUPS: &[&[&str]] = &[
    &["Minako Yoshida", "吉田美奈子", "吉田 美奈子"],
    &["Tatsuro Yamashita", "山下達郎", "山下 達郎"],
    &["Mariya Takeuchi", "竹内まりや", "竹内 まりや"],
    &["Taeko Ohnuki", "Taeko Onuki", "大貫妙子", "大貫 妙子"],
    &["Miki Matsubara", "松原みき", "松原 みき"],
];

/// Maps any alias spelling to its group's canonical id
/// (`buildArtistResolver`).
#[derive(Clone, Debug)]
pub struct ArtistResolver {
    exact: HashMap<String, String>,
    /// Keyed without spaces, so spacing differences in CJK names match.
    spaceless: HashMap<String, String>,
}

impl ArtistResolver {
    /// The built-in groups extended by the user's `artistAliases`.
    pub fn new(extra: &[Vec<String>]) -> Self {
        let mut resolver = Self {
            exact: HashMap::new(),
            spaceless: HashMap::new(),
        };
        for group in ARTIST_ALIAS_GROUPS {
            resolver.add(group);
        }
        for group in extra {
            resolver.add(group);
        }
        resolver
    }

    fn add<S: AsRef<str>>(&mut self, group: &[S]) {
        let Some(first) = group.first() else {
            return;
        };
        let canon = norm_name(first.as_ref());
        for name in group {
            let n = norm_name(name.as_ref());
            if !n.is_empty() {
                self.spaceless.insert(n.replace(' ', ""), canon.clone());
                self.exact.insert(n, canon.clone());
            }
        }
    }

    pub fn resolve(&self, name: &str) -> String {
        let n = norm_name(name);
        let found = self
            .exact
            .get(&n)
            .filter(|c| !c.is_empty())
            .or_else(|| self.spaceless.get(&n.replace(' ', "")))
            .filter(|c| !c.is_empty());
        match found {
            Some(canon) => canon.clone(),
            None => n,
        }
    }
}

impl Default for ArtistResolver {
    fn default() -> Self {
        Self::new(&[])
    }
}

// ---- File names -----------------------------------------------------------

static LEADING_TRACK: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^[{S}]*([0-9]{1,3})[{S}]*[-._)][{S}]*"));

/// The text after the last `/`.
pub(crate) fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or("")
}

fn parent_name(path: &str) -> &str {
    path.rsplit('/').nth(1).unwrap_or("")
}

fn base_name_no_ext(path: &str) -> &str {
    let base = base_name(path);
    match base.rfind('.') {
        Some(dot) if dot > 0 => &base[..dot],
        _ => base,
    }
}

/// `"…/01 - Song Title.flac"` to `"Song Title"`: the title shown for a file
/// with no title tag.
pub fn clean_title_from_filename(file: impl AsRef<Path>) -> String {
    let file = file.as_ref().to_string_lossy();
    let base = base_name_no_ext(&file);
    let cleaned = LEADING_TRACK.replace(base, "");
    let cleaned = js_trim(&cleaned);
    if cleaned.is_empty() { base } else { cleaned }.to_string()
}

/// The track number of a `"NN <sep> Title"` file name.
pub fn leading_track_no(file: impl AsRef<Path>) -> Option<u32> {
    let file = file.as_ref().to_string_lossy();
    let digits = LEADING_TRACK.captures(base_name_no_ext(&file))?.get(1)?;
    digits.as_str().parse().ok().filter(|&n| n > 0)
}

// ---- Track identity fingerprint -------------------------------------------

/// The tag snapshot that re-links a persistent id to a moved file. The field
/// names are those of `track-ids.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fingerprint {
    pub t: String,
    pub a: String,
    pub al: String,
    pub d: f64,
}

pub fn track_fingerprint(track: &Track, resolver: &ArtistResolver) -> Fingerprint {
    Fingerprint {
        t: norm_name(&track.title),
        a: resolver.resolve(&primary_artist_name(credited_artist(track))),
        al: norm_name(&track.album),
        d: f64::from(track.duration),
    }
}

fn credited_artist(track: &Track) -> &str {
    if track.artist.is_empty() {
        &track.album_artist
    } else {
        &track.artist
    }
}

const DUP_DURATION_DELTA: f64 = 3.0;

fn fp_equals(x: &Fingerprint, y: &Fingerprint, ignore_album: bool) -> bool {
    !x.t.is_empty()
        && x.t == y.t
        && x.a == y.a
        && (ignore_album || x.al == y.al)
        && (x.d - y.d).abs() < DUP_DURATION_DELTA
}

/// An id whose stored path vanished.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Unlinked {
    pub id: TrackId,
    pub path: PathBuf,
    pub fp: Fingerprint,
    pub last_seen: f64,
}

/// An id and the new file it belongs to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Moved {
    pub id: TrackId,
    pub path: PathBuf,
}

/// Greedy re-linking in precision order: exact fingerprint and file name, exact
/// fingerprint, then ignoring the album with the same file name. Each side is
/// used at most once.
pub fn match_moved(
    unlinked: &[Unlinked],
    new_tracks: &[&Track],
    resolver: &ArtistResolver,
) -> Vec<Moved> {
    struct Candidate {
        path: String,
        fp: Fingerprint,
        taken: bool,
    }
    let mut candidates: Vec<Candidate> = new_tracks
        .iter()
        .map(|t| Candidate {
            path: t.path.to_string_lossy().into_owned(),
            fp: track_fingerprint(t, resolver),
            taken: false,
        })
        .collect();

    let mut entries: Vec<(&Unlinked, String)> = unlinked
        .iter()
        .filter(|e| !e.id.is_empty())
        .map(|e| (e, e.path.to_string_lossy().into_owned()))
        .collect();
    // Stable, so equal entries keep the order they were stored in.
    entries.sort_by(|(a, ap), (b, bp)| {
        a.last_seen
            .total_cmp(&b.last_seen)
            .then_with(|| cmp_utf16(base_name(ap), base_name(bp)))
    });

    let mut done = vec![false; entries.len()];
    let mut pairs = Vec::new();
    // (ignore the album, require the same file name)
    for (ignore_album, same_base) in [(false, true), (false, false), (true, true)] {
        for (i, (e, e_path)) in entries.iter().enumerate() {
            if done[i] {
                continue;
            }
            let base = base_name(e_path);
            let parent = parent_name(e_path);
            let score = |path: &str| {
                u8::from(base_name(path) == base) * 2 + u8::from(parent_name(path) == parent)
            };
            let mut best: Option<usize> = None;
            for (j, c) in candidates.iter().enumerate() {
                if c.taken
                    || !fp_equals(&e.fp, &c.fp, ignore_album)
                    || (same_base && base_name(&c.path) != base)
                {
                    continue;
                }
                let better = best.is_none_or(|b| {
                    let other = candidates[b].path.as_str();
                    match score(&c.path).cmp(&score(other)) {
                        Ordering::Greater => true,
                        Ordering::Equal => cmp_utf16(&c.path, other) == Ordering::Less,
                        Ordering::Less => false,
                    }
                });
                if better {
                    best = Some(j);
                }
            }
            if let Some(j) = best {
                candidates[j].taken = true;
                done[i] = true;
                pairs.push(Moved {
                    id: e.id.clone(),
                    path: new_tracks[j].path.clone(),
                });
            }
        }
    }
    pairs
}

// ---- Duplicate detection --------------------------------------------------

/// Same title and primary artist, under 3 s apart. The largest file of each
/// cluster is kept; every other one is returned, pointing at it.
pub fn find_duplicates(tracks: &[Track], resolver: &ArtistResolver) -> Vec<Duplicate> {
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut groups: Vec<Vec<&Track>> = Vec::new();
    for t in tracks {
        let title = norm_name(&t.title);
        if title.is_empty() {
            continue;
        }
        let key = format!(
            "{title}\0{}",
            resolver.resolve(&primary_artist_name(credited_artist(t)))
        );
        let i = *index.entry(key).or_insert_with(|| {
            groups.push(Vec::new());
            groups.len() - 1
        });
        groups[i].push(t);
    }

    let mut duplicates = Vec::new();
    for mut list in groups {
        if list.len() < 2 {
            continue;
        }
        list.sort_by_key(|t| std::cmp::Reverse(t.size));
        let mut clusters: Vec<(&Track, Vec<&Track>)> = Vec::new();
        for t in list {
            let near = clusters.iter_mut().find(|(primary, _)| {
                f64::from(primary.duration.abs_diff(t.duration)) < DUP_DURATION_DELTA
            });
            match near {
                Some((_, members)) => members.push(t),
                None => clusters.push((t, Vec::new())),
            }
        }
        for (primary, members) in clusters {
            duplicates.extend(members.into_iter().map(|m| Duplicate {
                path: m.path.clone(),
                size: m.size,
                linked_to: primary.path.clone(),
                title: m.title.clone(),
                artist: m.artist.clone(),
            }));
        }
    }
    duplicates
}

/// The redundant paths of a [`find_duplicates`] result (`dupPaths`).
pub fn duplicate_paths(duplicates: &[Duplicate]) -> HashSet<PathBuf> {
    duplicates.iter().map(|d| d.path.clone()).collect()
}

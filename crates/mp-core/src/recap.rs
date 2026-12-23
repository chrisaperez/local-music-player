//! Recap periods and totals.
//!
//! "Now" carries the time zone: pass `chrono::Local::now()`.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Datelike as _, Days, NaiveDate, TimeDelta, TimeZone};

use crate::grouping::Catalog;
use crate::metadata::clean_title_from_filename;
use crate::recommend::play_track;
use crate::store::{Playlist, Refs};
use crate::{Play, Random, Track, TrackId};

pub const TOP_ARTISTS: usize = 5;
pub const TOP_TRACKS: usize = 10;
pub const TOP_ALBUMS: usize = 5;
/// "Save as playlist" and "Play top tracks".
pub const PLAYLIST_TRACKS: usize = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Period {
    Week,
    Month,
    Year,
    Lifetime,
}

impl Period {
    /// In the order of the Recaps cards.
    pub const ALL: [Self; 4] = [Self::Week, Self::Month, Self::Year, Self::Lifetime];
}

#[derive(Clone, Debug, PartialEq)]
pub struct PeriodRange {
    pub period: Period,
    /// Plays with `from_ms <= t < to_ms` belong.
    pub from_ms: f64,
    pub to_ms: f64,
    /// "This Week", ...
    pub kind: &'static str,
    /// "Dec 7 – Dec 13", "December 2026", "2026" or "All Time".
    pub label: String,
}

impl PeriodRange {
    /// The name of the playlist "Save as playlist" makes.
    pub fn playlist_name(&self) -> String {
        match self.period {
            Period::Week => "This Week Recap".to_string(),
            _ => format!("{} Recap", self.label),
        }
    }
}

/// Local midnight in milliseconds. Where the clocks skip midnight, the first
/// time that exists.
fn start_of_day<Tz: TimeZone>(date: NaiveDate, zone: &Tz) -> f64 {
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0.0;
    };
    (0..4)
        .find_map(|h| {
            zone.from_local_datetime(&(midnight + TimeDelta::hours(h)))
                .earliest()
        })
        .map_or_else(
            || midnight.and_utc().timestamp_millis() as f64,
            |d| d.timestamp_millis() as f64,
        )
}

pub fn period_range<Tz: TimeZone>(period: Period, now: &DateTime<Tz>) -> PeriodRange {
    let zone = now.timezone();
    let today = now.date_naive();
    let monday = today
        .checked_sub_days(Days::new(today.weekday().num_days_from_monday().into()))
        .unwrap_or(today);
    let first = |month| NaiveDate::from_ymd_opt(today.year(), month, 1).unwrap_or(today);
    let (start, kind, label) = match period {
        Period::Week => {
            let sunday = monday.checked_add_days(Days::new(6)).unwrap_or(monday);
            let label = format!("{} – {}", monday.format("%b %-d"), sunday.format("%b %-d"));
            (Some(monday), "This Week", label)
        }
        Period::Month => (
            Some(first(today.month())),
            "This Month",
            today.format("%B %Y").to_string(),
        ),
        Period::Year => (Some(first(1)), "This Year", today.year().to_string()),
        Period::Lifetime => (None, "Lifetime", "All Time".to_string()),
    };
    PeriodRange {
        period,
        from_ms: start.map_or(0.0, |d| start_of_day(d, &zone)),
        to_ms: now.timestamp_millis() as f64 + 1.0,
        kind,
        label,
    }
}

/// Counts in first-seen order, then sorted most first.
#[derive(Default)]
struct Tally {
    entries: Vec<(String, u32)>,
    at: HashMap<String, usize>,
}

impl Tally {
    fn add(&mut self, key: &str) {
        match self.at.get(key) {
            Some(&i) => self.entries[i].1 += 1,
            None => {
                self.at.insert(key.to_string(), self.entries.len());
                self.entries.push((key.to_string(), 1));
            }
        }
    }

    fn sorted(mut self) -> Vec<(String, u32)> {
        self.entries.sort_by_key(|e| std::cmp::Reverse(e.1));
        self.entries
    }
}

/// A period's totals. The lists hold every entry, most played first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recap {
    /// Songs played.
    pub plays: usize,
    pub total_ms: f64,
    /// Key: the track id, or for a play that no longer resolves its recorded
    /// path (or id). Its length is "unique tracks".
    pub by_track: Vec<(String, u32)>,
    /// Key: artist key.
    pub by_artist: Vec<(String, u32)>,
    /// Key: album key.
    pub by_album: Vec<(String, u32)>,
    pub days_active: usize,
}

/// One row of a ranked list.
#[derive(Clone, Debug, PartialEq)]
pub struct RankEntry {
    /// Artist name, album key, or track reference: what a click opens.
    pub key: String,
    pub title: String,
    pub sub: String,
    pub art: Option<std::path::PathBuf>,
    pub count: u32,
    /// Set for a track that is in the library.
    pub track: Option<TrackId>,
}

/// `refs` must be over the catalog's library.
pub fn aggregate<Tz: TimeZone>(
    catalog: &Catalog,
    history: &[Play],
    refs: &Refs,
    range: &PeriodRange,
    zone: &Tz,
) -> Recap {
    let (mut tracks, mut artists, mut albums) =
        (Tally::default(), Tally::default(), Tally::default());
    let mut days = HashSet::new();
    let mut recap = Recap::default();
    for p in history
        .iter()
        .filter(|p| p.t >= range.from_ms && p.t < range.to_ms)
    {
        recap.plays += 1;
        recap.total_ms += p.ms;
        if let Some(d) = DateTime::from_timestamp_millis(p.t as i64) {
            days.insert(d.with_timezone(zone).date_naive());
        }
        match play_track(p, refs) {
            Some(t) => {
                tracks.add(&t.id);
                if let Some(i) = catalog.library().index_of(&t.id) {
                    if let Some(key) = catalog.artist_key(i) {
                        artists.add(key);
                    }
                    if let Some(key) = catalog.album_key(i) {
                        albums.add(key);
                    }
                }
            }
            None => {
                let path = p.p.as_ref().map(|p| p.to_string_lossy().into_owned());
                let key = path
                    .filter(|p| !p.is_empty())
                    .or_else(|| p.id.clone())
                    .unwrap_or_default();
                tracks.add(&key);
            }
        }
    }
    recap.by_track = tracks.sorted();
    recap.by_artist = artists.sorted();
    recap.by_album = albums.sorted();
    recap.days_active = days.len();
    recap
}

impl Recap {
    /// Minutes listened.
    pub fn minutes(&self) -> u64 {
        (self.total_ms / 60_000.0).round().max(0.0) as u64
    }

    pub fn top_artists(&self, catalog: &Catalog) -> Vec<RankEntry> {
        self.by_artist
            .iter()
            .take(TOP_ARTISTS)
            .map(|(key, count)| {
                let artist = catalog.artist_by_key(key);
                let name = artist.map_or_else(|| key.clone(), |a| a.name.clone());
                RankEntry {
                    key: name.clone(),
                    title: name,
                    sub: String::new(),
                    art: artist.and_then(|a| a.art.clone()),
                    count: *count,
                    track: None,
                }
            })
            .collect()
    }

    pub fn top_tracks(&self, refs: &Refs) -> Vec<RankEntry> {
        self.by_track
            .iter()
            .take(TOP_TRACKS)
            .map(|(key, count)| {
                let t: Option<&Track> = refs.get(key);
                RankEntry {
                    key: key.clone(),
                    title: t.map_or_else(|| clean_title_from_filename(key), |t| t.title.clone()),
                    sub: t.map_or_else(String::new, |t| t.artist.clone()),
                    art: t.and_then(|t| t.art_path.clone()),
                    count: *count,
                    track: t.map(|t| t.id.clone()),
                }
            })
            .collect()
    }

    pub fn top_albums(&self, catalog: &Catalog) -> Vec<RankEntry> {
        self.by_album
            .iter()
            .take(TOP_ALBUMS)
            .map(|(key, count)| {
                let album = catalog.album(key);
                RankEntry {
                    key: key.clone(),
                    title: album.map_or_else(|| key.clone(), |a| a.title.clone()),
                    sub: album.map_or_else(String::new, |a| a.artist.clone()),
                    art: album.and_then(|a| a.art.clone()),
                    count: *count,
                    track: None,
                }
            })
            .collect()
    }

    /// The top 30 that are still in the library, and how many of the 30 are
    /// not.
    pub fn playlist_tracks(&self, refs: &Refs) -> (Vec<TrackId>, usize) {
        let top = &self.by_track[..self.by_track.len().min(PLAYLIST_TRACKS)];
        let ids: Vec<TrackId> = top
            .iter()
            .filter_map(|(key, _)| refs.get(key).map(|t| t.id.clone()))
            .collect();
        let skipped = top.len() - ids.len();
        (ids, skipped)
    }

    /// "Save as playlist": the new playlist (push it and save) and the number
    /// skipped. `None` when there is nothing to save.
    pub fn to_playlist(
        &self,
        range: &PeriodRange,
        refs: &Refs,
        now_ms: f64,
        random: &mut dyn Random,
    ) -> Option<(Playlist, usize)> {
        let (ids, skipped) = self.playlist_tracks(refs);
        if ids.is_empty() {
            return None;
        }
        let list = Playlist::new(&range.playlist_name(), "", &ids, refs, now_ms, random);
        Some((list, skipped))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use chrono::{FixedOffset, Utc};

    use super::*;
    use crate::grouping::tests::{library, track};
    use crate::recommend::tests::play;

    fn at(y: i32, m: u32, d: u32, h: u32) -> DateTime<FixedOffset> {
        FixedOffset::east_opt(9 * 3600)
            .expect("offset")
            .with_ymd_and_hms(y, m, d, h, 0, 0)
            .single()
            .expect("time")
    }

    fn ms(d: DateTime<FixedOffset>) -> f64 {
        d.timestamp_millis() as f64
    }

    #[test]
    fn periods_start_at_local_midnight() {
        // Sunday 13 December 2026: the week began on Monday the 7th.
        let now = at(2026, 12, 13, 23);
        let week = period_range(Period::Week, &now);
        assert_eq!(week.from_ms, ms(at(2026, 12, 7, 0)));
        assert_eq!(week.to_ms, ms(now) + 1.0);
        assert_eq!(week.label, "Dec 7 – Dec 13");
        assert_eq!(week.playlist_name(), "This Week Recap");
        let month = period_range(Period::Month, &now);
        assert_eq!(month.from_ms, ms(at(2026, 12, 1, 0)));
        assert_eq!(month.playlist_name(), "December 2026 Recap");
        let year = period_range(Period::Year, &now);
        assert_eq!(year.from_ms, ms(at(2026, 1, 1, 0)));
        assert_eq!(year.playlist_name(), "2026 Recap");
        let life = period_range(Period::Lifetime, &now);
        assert_eq!(life.from_ms, 0.0);
        assert_eq!(life.playlist_name(), "All Time Recap");
    }

    #[test]
    fn a_week_can_start_in_the_year_before() {
        let week = period_range(Period::Week, &at(2027, 1, 2, 12));
        assert_eq!(week.from_ms, ms(at(2026, 12, 28, 0)));
        assert_eq!(week.label, "Dec 28 – Jan 3");
    }

    fn catalog() -> Catalog {
        Catalog::new(
            library(vec![
                track("a", "One", "Ann", "First"),
                track("b", "Two", "ann", "First"),
                track("c", "Three", "Bo", "Other"),
            ]),
            &[],
        )
    }

    #[test]
    fn totals_and_top_lists() {
        let c = catalog();
        let aliases = BTreeMap::new();
        let refs = Refs {
            library: c.library(),
            path_aliases: &aliases,
        };
        let now = at(2026, 12, 13, 23);
        let gone = Play {
            p: Some("/x/04 - Lost Song.mp3".into()),
            t: ms(at(2026, 12, 8, 0)),
            ms: 30_000.0,
            ..Play::default()
        };
        let history = vec![
            play("a", ms(at(2026, 12, 6, 23))), // last week
            play("c", ms(at(2026, 12, 7, 0))),
            gone.clone(),
            play("b", ms(at(2026, 12, 8, 1))),
            play("b", ms(at(2026, 12, 8, 2))),
            gone,
            play("a", ms(now) + 1.0), // after "now"
        ];
        let range = period_range(Period::Week, &now);
        let recap = aggregate(&c, &history, &refs, &range, &now.timezone());
        assert_eq!(recap.plays, 5);
        assert_eq!(recap.minutes(), 4);
        assert_eq!(recap.days_active, 2);
        // Ties keep the order first seen.
        let keys: Vec<_> = recap.by_track.iter().map(|e| e.0.as_str()).collect();
        assert_eq!(keys, ["/x/04 - Lost Song.mp3", "b", "c"]);
        assert_eq!(recap.by_artist, [("ann".into(), 2), ("bo".into(), 1)]);

        let tracks = recap.top_tracks(&refs);
        assert_eq!(tracks[0].title, "Lost Song");
        assert_eq!(tracks[0].track, None);
        assert_eq!(tracks[1].track.as_deref(), Some("b"));
        assert_eq!(recap.top_artists(&c)[0].title, "Ann");
        assert_eq!(recap.top_albums(&c)[0].title, "First");

        let (list, skipped) = recap
            .to_playlist(&range, &refs, 5.0, &mut || 0.0)
            .expect("something to save");
        assert_eq!(skipped, 1);
        assert_eq!(list.name, "This Week Recap");
        let ids: Vec<_> = list.tracks(&refs).iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["b", "c"]);
    }

    #[test]
    fn days_are_local_days() {
        let c = catalog();
        let aliases = BTreeMap::new();
        let refs = Refs {
            library: c.library(),
            path_aliases: &aliases,
        };
        // 23:00 and 01:00 local are the same UTC day here.
        let history = vec![
            play("a", ms(at(2026, 12, 7, 23))),
            play("a", ms(at(2026, 12, 8, 1))),
        ];
        let now = at(2026, 12, 9, 0);
        let range = period_range(Period::Lifetime, &now);
        assert_eq!(
            aggregate(&c, &history, &refs, &range, &now.timezone()).days_active,
            2
        );
        assert_eq!(aggregate(&c, &history, &refs, &range, &Utc).days_active, 1);
    }

    #[test]
    fn nothing_to_save() {
        let c = catalog();
        let aliases = BTreeMap::new();
        let refs = Refs {
            library: c.library(),
            path_aliases: &aliases,
        };
        let range = period_range(Period::Year, &at(2026, 1, 1, 0));
        let recap = aggregate(&c, &[], &refs, &range, &Utc);
        assert!(recap.to_playlist(&range, &refs, 0.0, &mut || 0.0).is_none());
    }
}

//! Persistent track ids.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::PathBuf;

use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::metadata::{ArtistResolver, Fingerprint, Unlinked, match_moved, track_fingerprint};
use crate::store::{Store, lenient, write_lock};
use crate::{Clock, Random, SystemClock, SystemRandom, Track, TrackId};

/// Unlinked ids linger a year, for unmounted drives.
const PRUNE_AFTER_MS: f64 = 365.0 * 24.0 * 3600.0 * 1000.0;

const FILE: &str = "track-ids.json";

const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";

pub(crate) fn base36(mut n: u64) -> String {
    let mut out = Vec::new();
    loop {
        out.push(DIGITS[(n % 36) as usize]);
        n /= 36;
        if n == 0 {
            break;
        }
    }
    out.iter().rev().map(|&b| char::from(b)).collect()
}

/// `base36(now)` followed by `n` random base36 characters.
pub(crate) fn time_and_random(now_ms: f64, n: usize, random: &mut dyn Random) -> String {
    let mut out = base36(now_ms as u64);
    for _ in 0..n {
        let i = (random.random() * 36.0) as usize;
        out.push(char::from(DIGITS[i.min(35)]));
    }
    out
}

/// `t_` + base36 milliseconds + 6 random base36 characters.
pub fn mint_id(now_ms: f64, random: &mut dyn Random) -> TrackId {
    format!("t_{}", time_and_random(now_ms, 6, random))
}

/// What is remembered about one id.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct IdEntry {
    #[serde(default, deserialize_with = "lenient")]
    pub path: PathBuf,
    #[serde(default, deserialize_with = "lenient")]
    pub fp: Fingerprint,
    #[serde(rename = "lastSeen", default, deserialize_with = "lenient")]
    pub last_seen: f64,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `id -> entry`, in the order stored, which `match_moved` depends on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IdMap {
    entries: Vec<(TrackId, IdEntry)>,
    index: HashMap<TrackId, usize>,
}

impl IdMap {
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, id: &str) -> Option<&IdEntry> {
        self.index.get(id).map(|&i| &self.entries[i].1)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&TrackId, &IdEntry)> {
        self.entries.iter().map(|(id, e)| (id, e))
    }

    /// Replaces an entry in place, or appends a new one.
    pub fn insert(&mut self, id: TrackId, entry: IdEntry) {
        match self.index.get(&id) {
            Some(&i) => self.entries[i].1 = entry,
            None => {
                self.index.insert(id.clone(), self.entries.len());
                self.entries.push((id, entry));
            }
        }
    }

    /// Records where `id` is now, keeping any unknown fields.
    fn touch(&mut self, id: &str, path: PathBuf, fp: Fingerprint, now: f64) {
        let extra = self.get(id).map(|e| e.extra.clone()).unwrap_or_default();
        let entry = IdEntry {
            path,
            fp,
            last_seen: now,
            extra,
        };
        self.insert(id.to_string(), entry);
    }

    fn retain(&mut self, keep: impl Fn(&IdEntry) -> bool) {
        self.entries.retain(|(_, e)| keep(e));
        self.index = self
            .entries
            .iter()
            .enumerate()
            .map(|(i, (id, _))| (id.clone(), i))
            .collect();
    }
}

impl Serialize for IdMap {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.len()))?;
        for (id, entry) in &self.entries {
            map.serialize_entry(id, entry)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for IdMap {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct InOrder;
        impl<'de> Visitor<'de> for InOrder {
            type Value = IdMap;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object of track ids")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<IdMap, A::Error> {
                let mut out = IdMap::default();
                while let Some((id, entry)) = access.next_entry()? {
                    out.insert(id, entry);
                }
                Ok(out)
            }
        }
        deserializer.deserialize_map(InOrder)
    }
}

/// Gives every track of a scan its persistent id. A known path keeps its id,
/// then moved files are re-linked by fingerprint, then ids are minted.
///
/// `partial` (drag-and-drop import) only path-matches or mints: it never treats
/// the rest of the library as gone.
pub fn assign(
    map: &mut IdMap,
    tracks: &mut [Track],
    resolver: &ArtistResolver,
    partial: bool,
    now_ms: f64,
    random: &mut dyn Random,
) {
    let path_to_id: HashMap<PathBuf, TrackId> = map
        .iter()
        .map(|(id, e)| (e.path.clone(), id.clone()))
        .collect();

    let mut unmatched = Vec::new();
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for (i, t) in tracks.iter_mut().enumerate() {
        seen.insert(t.path.clone());
        match path_to_id.get(&t.path) {
            Some(id) => {
                t.id = id.clone();
                let fp = track_fingerprint(t, resolver);
                map.touch(id, t.path.clone(), fp, now_ms);
            }
            None => unmatched.push(i),
        }
    }

    let mut relinked: HashMap<PathBuf, TrackId> = HashMap::new();
    if !partial && !unmatched.is_empty() {
        let unlinked: Vec<Unlinked> = map
            .iter()
            .filter(|(_, e)| !seen.contains(&e.path))
            .map(|(id, e)| Unlinked {
                id: id.clone(),
                path: e.path.clone(),
                fp: e.fp.clone(),
                last_seen: e.last_seen,
            })
            .collect();
        let new_tracks: Vec<&Track> = unmatched.iter().map(|&i| &tracks[i]).collect();
        relinked = match_moved(&unlinked, &new_tracks, resolver)
            .into_iter()
            .map(|m| (m.path, m.id))
            .collect();
    }

    for i in unmatched {
        let t = &mut tracks[i];
        t.id = match relinked.get(&t.path) {
            Some(id) => id.clone(),
            None => loop {
                let id = mint_id(now_ms, random);
                if map.get(&id).is_none() {
                    break id;
                }
            },
        };
        let fp = track_fingerprint(t, resolver);
        map.touch(&t.id, t.path.clone(), fp, now_ms);
    }

    if !partial {
        map.retain(|e| seen.contains(&e.path) || now_ms - e.last_seen <= PRUNE_AFTER_MS);
    }
}

/// `track-ids.json`.
#[derive(Serialize, Deserialize)]
struct IdsFile {
    version: Version1,
    tracks: IdMap,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

/// Any other version is unreadable, so it is set aside and not overwritten.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
struct Version1;

impl TryFrom<u32> for Version1 {
    type Error = &'static str;
    fn try_from(v: u32) -> Result<Self, Self::Error> {
        if v == 1 {
            Ok(Self)
        } else {
            Err("unknown version")
        }
    }
}

impl From<Version1> for u32 {
    fn from(_: Version1) -> u32 {
        1
    }
}

impl Default for IdsFile {
    fn default() -> Self {
        Self {
            version: Version1,
            tracks: IdMap::default(),
            extra: Map::new(),
        }
    }
}

impl Store {
    pub fn load_ids(&self) -> std::io::Result<IdMap> {
        let _lock = write_lock();
        Ok(self.read::<IdsFile>(FILE)?.unwrap_or_default().tracks)
    }

    /// Loads `track-ids.json`, gives `tracks` their ids and saves it. On an
    /// error nothing is written and the ids in `tracks` must not be stored.
    pub fn assign_ids(
        &self,
        tracks: &mut [Track],
        resolver: &ArtistResolver,
        partial: bool,
    ) -> std::io::Result<IdMap> {
        let _lock = write_lock();
        let mut file = self.read::<IdsFile>(FILE)?.unwrap_or_default();
        assign(
            &mut file.tracks,
            tracks,
            resolver,
            partial,
            SystemClock.now_ms(),
            &mut SystemRandom,
        );
        self.write_compact(FILE, &file)?;
        Ok(file.tracks)
    }
}

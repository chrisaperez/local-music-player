//! The player section of docs/BEHAVIOUR.md, with a fake output, clock, recommender and
//! history.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use mp_core::channel::{Receiver, Sender, unbounded};
use mp_core::{
    AudioError, AudioEvent, AudioOutput, ExcludeSet, Library, Play, PlaySink, PlayerCmd,
    PlayerEvent, Recommender, Repeat, Slot, Snapshot, Track, TrackId,
};

use crate::worker::Core;
use crate::{PlayerDeps, spawn};

// ---- fakes ------------------------------------------------------------------

#[derive(Default)]
struct Fake {
    loads: Vec<PathBuf>,
    playing: bool,
    position: f64,
    duration: Option<f64>,
    volume: f32,
    normalization: bool,
    broken: HashSet<PathBuf>,
    no_device: bool,
    durations: HashMap<PathBuf, f64>,
}

type Shared = Arc<Mutex<Fake>>;

struct Output {
    fake: Shared,
    events: Receiver<AudioEvent>,
}

impl AudioOutput for Output {
    fn load(&mut self, path: &Path, autoplay: bool) -> Result<(), AudioError> {
        let mut f = self.fake.lock().unwrap();
        f.loads.push(path.to_path_buf());
        f.position = 0.0;
        f.playing = false;
        f.duration = None;
        if f.no_device {
            return Err(AudioError::Device("gone".into()));
        }
        if f.broken.contains(path) {
            return Err(AudioError::Decode("bad".into()));
        }
        f.duration = f.durations.get(path).copied();
        f.playing = autoplay;
        Ok(())
    }
    fn play(&mut self) {
        self.fake.lock().unwrap().playing = true;
    }
    fn pause(&mut self) {
        self.fake.lock().unwrap().playing = false;
    }
    fn seek(&mut self, seconds: f64) {
        self.fake.lock().unwrap().position = seconds;
    }
    fn set_volume(&mut self, gain: f32) {
        self.fake.lock().unwrap().volume = gain;
    }
    fn set_normalization(&mut self, on: bool) {
        self.fake.lock().unwrap().normalization = on;
    }
    fn position(&self) -> f64 {
        self.fake.lock().unwrap().position
    }
    fn duration(&self) -> Option<f64> {
        self.fake.lock().unwrap().duration
    }
    fn events(&self) -> Receiver<AudioEvent> {
        self.events.clone()
    }
}

/// Picks the first allowed track after the seed, wrapping around.
struct Radio {
    seeds: Arc<Mutex<Vec<TrackId>>>,
}

impl Recommender for Radio {
    fn recommend_next(
        &mut self,
        library: &Library,
        seed: &Track,
        exclude: &ExcludeSet,
    ) -> Option<TrackId> {
        self.seeds.lock().unwrap().push(seed.id.clone());
        let from = library.index_of(&seed.id).map_or(0, |i| i + 1);
        (0..library.len())
            .map(|i| &library.tracks[(from + i) % library.len()])
            .find(|t| t.id != seed.id && !exclude.contains(t))
            .map(|t| t.id.clone())
    }
}

#[derive(Clone, Default)]
struct History(Arc<Mutex<Vec<Play>>>);

impl PlaySink for History {
    fn record_play(&mut self, play: Play) {
        self.0.lock().unwrap().push(play);
    }
}

const START: u64 = 1_000_000;

struct World {
    fake: Shared,
    clock: Arc<AtomicU64>,
    history: History,
    seeds: Arc<Mutex<Vec<TrackId>>>,
    audio: Sender<AudioEvent>,
}

fn world(on_change: Box<dyn Fn() + Send>) -> (World, PlayerDeps) {
    let fake = Shared::default();
    let clock = Arc::new(AtomicU64::new(START));
    let history = History::default();
    let seeds = Arc::new(Mutex::new(Vec::new()));
    let (audio, events) = unbounded();
    let now = clock.clone();
    let deps = PlayerDeps {
        output: Box::new(Output {
            fake: fake.clone(),
            events,
        }),
        recommender: Box::new(Radio {
            seeds: seeds.clone(),
        }),
        sink: Box::new(history.clone()),
        clock: Box::new(move || now.load(Ordering::SeqCst) as f64),
        // Makes the shuffle of [0, 1, 2, 3] around 0 come out as [0, 2, 3, 1].
        random: Box::new(|| 0.0),
        on_change,
    };
    (
        World {
            fake,
            clock,
            history,
            seeds,
            audio,
        },
        deps,
    )
}

fn id(n: usize) -> TrackId {
    format!("t_{n}")
}

fn ids(n: impl IntoIterator<Item = usize>) -> Vec<TrackId> {
    n.into_iter().map(id).collect()
}

fn path(n: usize) -> PathBuf {
    format!("/m/{n}").into()
}

fn track(n: usize) -> Track {
    Track {
        id: id(n),
        path: path(n),
        duration: 200,
        ..Track::default()
    }
}

fn library(tracks: Vec<Track>) -> Arc<Library> {
    Arc::new(Library::new(tracks, vec![]))
}

struct Rig {
    core: Core,
    w: World,
    events: Receiver<PlayerEvent>,
    snapshot: Mutex<Snapshot>,
}

impl Rig {
    /// Tracks `t_0..t_n`, autoplay off.
    fn new(n: usize) -> Self {
        let mut rig = Self::with((0..n).map(track).collect());
        rig.send(PlayerCmd::SetAutoplay(false));
        rig
    }

    /// Autoplay on, as at first start.
    fn with(tracks: Vec<Track>) -> Self {
        let (w, deps) = world(Box::new(|| {}));
        let (sender, events) = unbounded();
        let (deps, _) = deps.split();
        let mut rig = Self {
            core: Core::new(deps, sender),
            w,
            events,
            snapshot: Mutex::default(),
        };
        rig.send(PlayerCmd::LibraryChanged(library(tracks)));
        rig
    }

    fn send(&mut self, cmd: PlayerCmd) {
        self.core.handle(cmd);
        self.core.publish(&self.snapshot);
    }

    fn audio(&mut self, event: AudioEvent) {
        self.core.audio_event(event);
        self.core.publish(&self.snapshot);
    }

    fn play(&mut self, list: impl IntoIterator<Item = usize>, start: usize) {
        self.send(PlayerCmd::PlayList {
            ids: ids(list),
            start,
        });
    }

    fn end(&mut self) {
        self.audio(AudioEvent::Ended);
    }

    fn s(&self) -> Snapshot {
        self.snapshot.lock().unwrap().clone()
    }

    fn current(&self) -> TrackId {
        self.s().current.unwrap()
    }

    /// Time passes with audio running.
    fn listen(&mut self, seconds: f64) {
        self.wait(seconds);
        self.w.fake.lock().unwrap().position += seconds;
    }

    fn wait(&mut self, seconds: f64) {
        self.w
            .clock
            .fetch_add((seconds * 1000.0) as u64, Ordering::SeqCst);
    }

    fn position(&self) -> f64 {
        self.w.fake.lock().unwrap().position
    }

    fn plays(&self) -> Vec<Play> {
        self.w.history.0.lock().unwrap().clone()
    }

    fn played(&self) -> Vec<TrackId> {
        self.plays().into_iter().filter_map(|p| p.id).collect()
    }

    fn break_file(&mut self, n: usize) {
        self.w.fake.lock().unwrap().broken.insert(path(n));
    }

    fn failures(&self) -> Vec<TrackId> {
        self.events
            .try_iter()
            .map(|PlayerEvent::TrackFailed { id, .. }| id)
            .collect()
    }
}

// ---- state, user queue, repeat ----------------------------------------------

#[test]
fn user_queue_goes_first_and_the_context_resumes_after_it() {
    let mut r = Rig::new(6);
    r.play([0, 1, 2], 0);
    r.send(PlayerCmd::AddToQueue(ids([4])));
    r.send(PlayerCmd::PlayNext(ids([3, 5])));
    assert_eq!(r.s().user_queue, ids([3, 5, 4]));
    assert_eq!(r.s().up_next, ids([1, 2]));
    for want in [3, 5, 4, 1, 2] {
        r.send(PlayerCmd::Next);
        assert_eq!(r.current(), id(want));
    }
}

#[test]
fn queue_edits() {
    let mut r = Rig::new(8);
    r.play([0, 1, 2, 3], 0);
    r.send(PlayerCmd::AddToQueue(ids([4, 5, 6])));
    let user = |a, b| PlayerCmd::MoveQueue {
        from: Slot::User(a),
        to: Slot::User(b),
    };
    r.send(user(0, 2));
    assert_eq!(r.s().user_queue, ids([5, 6, 4]));
    r.send(PlayerCmd::RemoveFromQueue(1));
    r.send(PlayerCmd::RemoveFromQueue(9));
    assert_eq!(r.s().user_queue, ids([5, 4]));
    r.send(PlayerCmd::MoveQueue {
        from: Slot::UpNext(0),
        to: Slot::UpNext(2),
    });
    assert_eq!(r.s().up_next, ids([2, 3, 1]));
    r.send(PlayerCmd::MoveQueue {
        from: Slot::UpNext(1),
        to: Slot::User(1),
    });
    assert_eq!(r.s().user_queue, ids([5, 3, 4]));
    assert_eq!(r.s().up_next, ids([2, 1]));
    r.send(PlayerCmd::MoveQueue {
        from: Slot::User(0),
        to: Slot::UpNext(1),
    });
    assert_eq!(r.s().user_queue, ids([3, 4]));
    assert_eq!(r.s().up_next, ids([2, 5, 1]));
    r.send(PlayerCmd::ClearQueue);
    assert!(r.s().user_queue.is_empty());
}

#[test]
fn back_stack_holds_200() {
    let mut r = Rig::new(3);
    r.send(PlayerCmd::SetRepeat(Repeat::All));
    r.play([0, 1, 2], 0);
    for _ in 0..250 {
        r.send(PlayerCmd::Next);
    }
    let mut back = 0;
    loop {
        let loads = r.w.fake.lock().unwrap().loads.len();
        r.send(PlayerCmd::Prev);
        if r.w.fake.lock().unwrap().loads.len() == loads {
            break;
        }
        back += 1;
    }
    assert_eq!(back, 200);
}

#[test]
fn repeat_cycles() {
    let mut r = Rig::new(1);
    for want in [Repeat::All, Repeat::One, Repeat::Off] {
        r.send(PlayerCmd::CycleRepeat);
        assert_eq!(r.s().repeat, want);
    }
}

// ---- shuffle and PlayList ---------------------------------------------------

#[test]
fn shuffle_keeps_the_current_track_and_off_restores_list_order() {
    let mut r = Rig::new(4);
    r.play([0, 1, 2, 3], 0);
    r.send(PlayerCmd::SetShuffle(true));
    assert_eq!((r.current(), r.s().up_next), (id(0), ids([2, 3, 1])));
    r.send(PlayerCmd::Next);
    assert_eq!(r.current(), id(2));
    r.send(PlayerCmd::SetShuffle(false));
    assert_eq!((r.current(), r.s().up_next), (id(2), ids([3])));
    // Neither switch reloads the track.
    assert_eq!(r.w.fake.lock().unwrap().loads.len(), 2);
}

#[test]
fn shuffled_play_list_starts_with_the_chosen_track() {
    let mut r = Rig::new(4);
    r.send(PlayerCmd::SetShuffle(true));
    r.play([0, 1, 2, 3], 2);
    assert_eq!(r.current(), id(2));
    let mut rest = r.s().up_next;
    rest.sort();
    assert_eq!(rest, ids([0, 1, 3]));
}

#[test]
fn play_list_replaces_the_context_and_projection_but_not_the_user_queue() {
    let mut r = Rig::with((0..40).map(track).collect());
    r.play([0, 1], 0);
    r.send(PlayerCmd::AddToQueue(ids([30])));
    let before = r.s().auto_next;
    r.play([20, 21], 0);
    assert_eq!(r.s().up_next, ids([21]));
    assert_eq!(r.s().user_queue, ids([30]));
    assert_ne!(r.s().auto_next, before);
    assert_eq!(r.s().auto_next[0], id(31));
}

#[test]
fn play_list_skips_unknown_ids_and_ignores_an_empty_list() {
    let mut r = Rig::new(3);
    r.send(PlayerCmd::PlayList {
        ids: vec!["t_x".into(), id(1), id(2)],
        start: 2,
    });
    assert_eq!(r.current(), id(2));
    r.play([], 0);
    r.play([7], 0);
    assert_eq!(r.current(), id(2));
}

// ---- Next and Previous ------------------------------------------------------

#[test]
fn repeat_one_replays_only_on_the_natural_end() {
    let mut r = Rig::new(3);
    r.send(PlayerCmd::SetRepeat(Repeat::One));
    r.play([0, 1], 0);
    r.send(PlayerCmd::AddToQueue(ids([2])));
    r.end();
    assert_eq!(r.current(), id(0));
    assert_eq!(r.s().user_queue, ids([2]));
    r.send(PlayerCmd::Next);
    assert_eq!(r.current(), id(2));
}

#[test]
fn repeat_all_wraps_to_the_start_of_the_context() {
    let mut r = Rig::new(2);
    r.send(PlayerCmd::SetRepeat(Repeat::All));
    r.play([0, 1], 1);
    r.end();
    assert_eq!(r.current(), id(0));
    assert!(r.s().playing);
}

#[test]
fn autoplay_head_becomes_a_one_track_context() {
    let mut r = Rig::with((0..40).map(track).collect());
    r.play([0], 0);
    let auto = r.s().auto_next;
    r.end();
    assert_eq!(r.current(), auto[0]);
    assert!(r.s().up_next.is_empty());
    assert_eq!(r.s().auto_next[..9], auto[1..]);
    assert_eq!(r.s().auto_next.len(), 10);
}

#[test]
fn the_end_of_everything_stops_at_zero() {
    let mut r = Rig::new(2);
    r.play([0, 1], 1);
    r.send(PlayerCmd::Next);
    assert!(r.s().playing, "Next with nowhere to go changes nothing");
    r.listen(200.0);
    r.end();
    let s = r.s();
    assert_eq!(
        (s.current, s.playing, s.position),
        (Some(id(1)), false, 0.0)
    );
    assert_eq!(r.played(), ids([1]));
    // Playing it again is not logged.
    r.send(PlayerCmd::Toggle);
    assert!(r.s().playing);
    r.listen(100.0);
    r.send(PlayerCmd::Shutdown);
    assert_eq!(r.played(), ids([1]));
}

#[test]
fn next_starts_the_user_queue_when_nothing_has_played() {
    let mut r = Rig::new(2);
    r.send(PlayerCmd::Next);
    r.send(PlayerCmd::AddToQueue(ids([1])));
    assert_eq!(r.s().current, None);
    r.send(PlayerCmd::Next);
    assert_eq!(r.current(), id(1));
}

#[test]
fn previous_restarts_past_three_seconds_else_pops_the_back_stack() {
    let mut r = Rig::new(3);
    r.play([0, 1, 2], 0);
    r.send(PlayerCmd::Next);
    r.listen(3.5);
    r.send(PlayerCmd::Prev);
    assert_eq!((r.current(), r.position()), (id(1), 0.0));
    r.listen(3.0);
    r.send(PlayerCmd::Prev);
    assert_eq!(r.current(), id(0));
    assert_eq!(r.s().up_next, ids([1, 2]), "the context moved back too");
    r.listen(1.0);
    r.send(PlayerCmd::Prev);
    assert_eq!((r.current(), r.position()), (id(0), 0.0));
}

#[test]
fn previous_after_a_queued_track_returns_to_the_context() {
    let mut r = Rig::new(3);
    r.play([0, 1], 0);
    r.send(PlayerCmd::AddToQueue(ids([2])));
    r.send(PlayerCmd::Next);
    r.send(PlayerCmd::Prev);
    assert_eq!((r.current(), r.s().up_next), (id(0), ids([1])));
}

// ---- autoplay projection ----------------------------------------------------

#[test]
fn projection_holds_ten_stable_picks_each_seeding_the_next() {
    let mut r = Rig::with((0..40).map(track).collect());
    r.play([0], 0);
    assert_eq!(r.s().auto_next, ids(1..11));
    assert_eq!(*r.w.seeds.lock().unwrap(), ids(0..10));
    // Queue changes keep the picks and replace only what became queued.
    r.send(PlayerCmd::AddToQueue(ids([3])));
    let mut want = vec![1, 2];
    want.extend(4..12);
    assert_eq!(r.s().auto_next, ids(want));
    r.send(PlayerCmd::RemoveFromQueue(0));
    assert_eq!(r.s().auto_next.len(), 10);
    r.send(PlayerCmd::SetAutoplay(false));
    assert!(r.s().auto_next.is_empty());
    r.send(PlayerCmd::SetAutoplay(true));
    assert_eq!(r.s().auto_next, ids(1..11));
}

#[test]
fn projection_avoids_what_is_playing_queued_up_next_or_recent() {
    // Few enough tracks that the radio runs out of allowed ones.
    let mut r = Rig::with((0..8).map(track).collect());
    r.send(PlayerCmd::AddToQueue(ids([3])));
    r.play([0, 1, 2], 0);
    let auto = r.s().auto_next;
    assert_eq!(auto, ids([4, 5, 6, 7]));
    r.send(PlayerCmd::Next); // 3, so 0 is in the back stack
    r.send(PlayerCmd::Next); // 1
    assert!(!r.s().auto_next.contains(&id(0)));
    assert!(!r.s().auto_next.contains(&id(1)));
    assert!(!r.s().auto_next.contains(&id(2)));
    assert!(!r.s().auto_next.contains(&id(3)));
}

#[test]
fn projection_allows_tracks_older_than_the_last_60() {
    let mut r = Rig::with((0..70).map(track).collect());
    r.play(0..70, 0);
    for _ in 0..69 {
        r.send(PlayerCmd::Next);
    }
    // 0..=8 have left the last 60 of the back stack; 9..=68 have not.
    let auto = r.s().auto_next;
    assert_eq!(auto, ids(0..9));
}

#[test]
fn projection_treats_a_duplicate_and_its_primary_as_one() {
    let mut tracks: Vec<Track> = (0..6).map(track).collect();
    tracks[1].source_path = Some(path(0)); // duplicate of 0
    tracks[3].source_path = Some(path(2)); // duplicate of 2
    let mut r = Rig::with(tracks);
    r.play([0], 0);
    let auto = r.s().auto_next;
    assert!(!auto.contains(&id(1)), "{auto:?}");
    assert!(
        !(auto.contains(&id(2)) && auto.contains(&id(3))),
        "{auto:?}"
    );
}

// ---- jumping ----------------------------------------------------------------

#[test]
fn jumping_discards_the_entries_above() {
    let mut r = Rig::with((0..40).map(track).collect());
    r.play([0, 1, 2, 3], 0);
    r.send(PlayerCmd::AddToQueue(ids([10, 11, 12])));
    r.send(PlayerCmd::JumpTo(Slot::User(1)));
    assert_eq!((r.current(), r.s().user_queue), (id(11), ids([12])));
    r.send(PlayerCmd::JumpTo(Slot::UpNext(1)));
    assert_eq!((r.current(), r.s().up_next), (id(2), ids([3])));
    r.send(PlayerCmd::ClearQueue);
    let auto = r.s().auto_next;
    r.send(PlayerCmd::JumpTo(Slot::Auto(4)));
    assert_eq!(r.current(), auto[4]);
    assert_eq!(r.s().auto_next[..5], auto[5..]);
    assert!(r.s().up_next.is_empty());
    r.send(PlayerCmd::JumpTo(Slot::Auto(99)));
    r.send(PlayerCmd::JumpTo(Slot::User(0)));
    r.send(PlayerCmd::JumpTo(Slot::UpNext(0)));
    assert_eq!(r.current(), auto[4]);
    r.send(PlayerCmd::Prev);
    assert_eq!(r.current(), id(2), "jumps go on the back stack");
}

// ---- play records -----------------------------------------------------------

/// Listens to a track of `duration` seconds, then leaves it.
fn recorded_after(duration: u32, seconds: f64) -> bool {
    let mut first = track(0);
    first.duration = duration;
    let mut r = Rig::with(vec![first, track(1)]);
    r.play([0, 1], 0);
    r.listen(seconds);
    r.send(PlayerCmd::Next);
    r.played() == ids([0])
}

#[test]
fn a_play_needs_half_the_track_or_30_seconds_and_at_least_one() {
    assert!(recorded_after(200, 30.0) && !recorded_after(200, 29.9));
    assert!(recorded_after(40, 20.0) && !recorded_after(40, 19.9));
    assert!(recorded_after(1, 1.0) && !recorded_after(1, 0.9));
    assert!(recorded_after(0, 30.0) && !recorded_after(0, 29.9));
}

#[test]
fn the_engines_duration_beats_the_tags() {
    let mut r = Rig::new(2);
    r.w.fake.lock().unwrap().durations.insert(path(0), 20.0);
    r.play([0, 1], 0);
    assert_eq!(r.s().duration, 20.0);
    r.listen(10.0);
    r.send(PlayerCmd::Next);
    assert_eq!(r.played(), ids([0]));
}

#[test]
fn pauses_do_not_count_and_the_entry_has_the_start_time() {
    let mut r = Rig::new(2);
    r.play([0, 1], 0);
    r.listen(20.0);
    r.send(PlayerCmd::Pause);
    r.wait(500.0);
    r.send(PlayerCmd::Pause);
    r.send(PlayerCmd::Play);
    r.send(PlayerCmd::Play);
    r.listen(12.0);
    r.send(PlayerCmd::Toggle);
    r.wait(500.0);
    r.send(PlayerCmd::Next);
    let play = &r.plays()[0];
    assert_eq!(play.id, Some(id(0)));
    assert_eq!(play.p, Some(path(0)));
    assert_eq!(play.t, START as f64);
    assert_eq!(play.ms, 32_000.0);
}

#[test]
fn quitting_records_the_current_play_once() {
    let mut r = Rig::new(1);
    r.play([0], 0);
    r.listen(40.0);
    assert!(!r.core.handle(PlayerCmd::Shutdown));
    r.core.shutdown();
    assert_eq!(r.played(), ids([0]));
}

// ---- duplicates and ghosts --------------------------------------------------

#[test]
fn a_duplicate_streams_the_source_but_keeps_its_identity() {
    let mut dup = track(1);
    dup.source_path = Some(path(0));
    dup.ghost = true;
    let mut r = Rig::with(vec![track(0), dup]);
    r.play([1], 0);
    assert_eq!(r.w.fake.lock().unwrap().loads, vec![path(0)]);
    assert_eq!(r.current(), id(1));
    r.listen(40.0);
    r.send(PlayerCmd::Shutdown);
    assert_eq!(r.plays()[0].id, Some(id(1)));
    assert_eq!(r.plays()[0].p, Some(path(1)));
}

// ---- rescan -----------------------------------------------------------------

fn moved(n: usize) -> Track {
    let mut t = track(n);
    t.path = format!("/new/{n}").into();
    t
}

#[test]
fn after_a_rescan_tracks_follow_their_id_and_vanished_ones_drop() {
    let mut r = Rig::new(6);
    r.play([0, 1, 2, 3], 0);
    r.send(PlayerCmd::Next);
    r.send(PlayerCmd::AddToQueue(ids([4, 5])));
    r.send(PlayerCmd::LibraryChanged(library(vec![
        moved(1),
        moved(2),
        moved(5),
    ])));
    assert_eq!(r.current(), id(1));
    assert_eq!(r.s().user_queue, ids([5]));
    assert_eq!(r.s().up_next, ids([2]));
    r.send(PlayerCmd::Next);
    r.send(PlayerCmd::Next);
    r.send(PlayerCmd::Prev);
    r.send(PlayerCmd::Prev);
    assert_eq!(r.current(), id(1), "0 left the back stack with the library");
    let loads = r.w.fake.lock().unwrap().loads.clone();
    assert_eq!(loads[2..4], ["/new/5".into(), PathBuf::from("/new/2")]);
}

#[test]
fn a_vanished_current_track_plays_on_and_next_takes_the_following_one() {
    let mut r = Rig::new(5);
    r.play([0, 1, 2, 3], 1);
    r.send(PlayerCmd::LibraryChanged(library(
        [0, 2, 3].map(track).to_vec(),
    )));
    assert!(r.s().playing);
    assert_eq!(r.current(), id(1));
    assert_eq!(r.s().up_next, ids([2, 3]));
    r.send(PlayerCmd::Next);
    assert_eq!(r.current(), id(2));
}

#[test]
fn a_rescan_while_a_queued_track_plays_keeps_the_context_place() {
    let mut r = Rig::new(5);
    r.play([0, 1, 2], 1);
    r.send(PlayerCmd::AddToQueue(ids([4])));
    r.send(PlayerCmd::Next);
    r.send(PlayerCmd::LibraryChanged(library(
        [1, 2, 4].map(track).to_vec(),
    )));
    assert_eq!(r.s().up_next, ids([2]));
}

// ---- volume, normalizer, seeking --------------------------------------------

#[test]
fn volume_and_normalization_reach_the_output() {
    let mut r = Rig::new(1);
    r.send(PlayerCmd::SetVolume(0.25));
    r.send(PlayerCmd::SetNormalization(true));
    r.send(PlayerCmd::SetVolume(f32::NAN));
    assert_eq!((r.s().volume, r.s().normalization), (0.25, true));
    {
        let fake = r.w.fake.lock().unwrap();
        assert_eq!((fake.volume, fake.normalization), (0.25, true));
    }
    r.send(PlayerCmd::SetVolume(3.0));
    assert_eq!(r.s().volume, 1.0);
}

#[test]
fn seeking_is_clamped_to_the_track() {
    let mut r = Rig::new(1);
    r.send(PlayerCmd::Seek(10.0));
    r.w.fake.lock().unwrap().durations.insert(path(0), 100.0);
    r.play([0], 0);
    r.send(PlayerCmd::Seek(40.0));
    r.send(PlayerCmd::SeekBy(5.0));
    assert_eq!(r.s().position, 45.0);
    r.send(PlayerCmd::SeekBy(-500.0));
    assert_eq!(r.position(), 0.0);
    r.send(PlayerCmd::Seek(500.0));
    assert_eq!(r.position(), 100.0);
    r.send(PlayerCmd::Seek(f64::NAN));
    assert_eq!(r.position(), 100.0);
}

// ---- failures and devices ---------------------------------------------------

#[test]
fn a_file_that_will_not_load_toasts_and_advances() {
    let mut r = Rig::new(3);
    r.break_file(1);
    r.play([0, 1, 2], 0);
    r.send(PlayerCmd::Next);
    assert_eq!((r.current(), r.s().playing), (id(2), true));
    assert_eq!(r.failures(), ids([1]));
    r.send(PlayerCmd::Prev);
    assert_eq!(r.current(), id(0), "Previous does not bounce off it");
}

#[test]
fn a_failure_during_playback_toasts_and_advances() {
    let mut r = Rig::new(2);
    r.send(PlayerCmd::SetRepeat(Repeat::One));
    r.play([0, 1], 0);
    r.audio(AudioEvent::Failed("broken".into()));
    assert_eq!(r.current(), id(1));
    assert_eq!(r.failures(), ids([0]));
    assert!(r.played().is_empty());
}

#[test]
fn a_context_of_broken_files_stops_instead_of_looping() {
    let mut r = Rig::new(3);
    r.send(PlayerCmd::SetRepeat(Repeat::All));
    (0..3).for_each(|n| r.break_file(n));
    r.play([0, 1, 2], 0);
    assert_eq!(r.failures(), ids([0, 1, 2]));
    assert!(!r.s().playing);
    assert_eq!(r.w.fake.lock().unwrap().loads.len(), 4);
    // Play tries again.
    r.w.fake.lock().unwrap().broken.clear();
    r.send(PlayerCmd::Toggle);
    assert!(r.s().playing);
}

#[test]
fn skipping_gives_up_after_ten_failures() {
    let mut r = Rig::new(30);
    (0..30).for_each(|n| r.break_file(n));
    r.play(0..30, 0);
    assert_eq!(r.failures().len(), 10);
    assert!(!r.s().playing);
}

#[test]
fn without_a_device_it_toasts_once_and_stays() {
    let mut r = Rig::new(3);
    r.w.fake.lock().unwrap().no_device = true;
    r.play([0, 1, 2], 0);
    assert_eq!((r.current(), r.s().playing), (id(0), false));
    assert_eq!(r.failures(), ids([0]));
    r.w.fake.lock().unwrap().no_device = false;
    r.send(PlayerCmd::Play);
    assert!(r.s().playing);
}

#[test]
fn an_output_device_change_carries_on() {
    let mut r = Rig::new(2);
    r.play([0, 1], 0);
    r.listen(10.0);
    r.audio(AudioEvent::DeviceChanged);
    assert_eq!((r.current(), r.s().playing), (id(0), true));
    assert_eq!(r.w.fake.lock().unwrap().loads.len(), 1);
}

// ---- the thread -------------------------------------------------------------

struct Threaded {
    player: crate::PlayerHandle,
    w: World,
    changes: Receiver<()>,
}

fn threaded() -> Threaded {
    let (changed, changes) = unbounded();
    let (w, deps) = world(Box::new(move || {
        let _ = changed.send(());
    }));
    let player = spawn(deps);
    player.send(PlayerCmd::SetAutoplay(false));
    player.send(PlayerCmd::LibraryChanged(library(
        (0..3).map(track).collect(),
    )));
    Threaded { player, w, changes }
}

impl Threaded {
    fn until(&self, done: impl Fn(&Snapshot) -> bool) -> Snapshot {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let snapshot = self.player.snapshot();
            if done(&snapshot) {
                return snapshot;
            }
            assert!(Instant::now() < deadline, "stuck at {snapshot:?}");
            let _ = self.changes.recv_timeout(Duration::from_millis(100));
        }
    }
}

#[test]
fn the_thread_advances_on_ended_and_records_on_shutdown() {
    let t = threaded();
    let keys = t.player.commands();
    keys.send(PlayerCmd::PlayList {
        ids: ids([0, 1]),
        start: 0,
    })
    .unwrap();
    t.until(|s| s.playing);
    t.w.audio.send(AudioEvent::Ended).unwrap();
    t.until(|s| s.current == Some(id(1)));
    t.w.clock.fetch_add(60_000, Ordering::SeqCst);
    t.player.shutdown();
    assert_eq!(t.w.history.0.lock().unwrap()[0].id, Some(id(1)));
    assert!(!t.player.snapshot().playing);
    t.player.send(PlayerCmd::Play); // harmless after shutdown
}

#[test]
fn position_is_published_while_playing_and_nothing_while_paused() {
    let t = threaded();
    t.player.send(PlayerCmd::PlayList {
        ids: ids([0]),
        start: 0,
    });
    t.until(|s| s.playing);
    // No command: only the tick can notice this.
    t.w.fake.lock().unwrap().position = 7.0;
    t.until(|s| s.position == 7.0);
    t.player.send(PlayerCmd::Pause);
    t.until(|s| !s.playing);
    std::thread::sleep(Duration::from_millis(100));
    while t.changes.try_recv().is_ok() {}
    t.w.fake.lock().unwrap().position = 9.0;
    assert!(t.changes.recv_timeout(Duration::from_millis(700)).is_err());
}

#[test]
fn dropping_the_handle_records_the_play() {
    let t = threaded();
    t.player.send(PlayerCmd::PlayList {
        ids: ids([0]),
        start: 0,
    });
    t.until(|s| s.playing);
    t.w.clock.fetch_add(60_000, Ordering::SeqCst);
    let history = t.w.history.clone();
    drop(t.player);
    assert_eq!(history.0.lock().unwrap().len(), 1);
}

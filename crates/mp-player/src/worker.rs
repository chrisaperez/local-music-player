//! The player thread. [`Core`] holds all the state and is driven one command
//! or audio event at a time; [`run`] is the loop around it.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use mp_core::channel::{Receiver, Sender, never, select};
use mp_core::{
    AudioError, AudioEvent, AudioOutput, Clock, Library, PlaySink, PlayerCmd, PlayerEvent, Random,
    Recommender, Repeat, Slot, Snapshot, TrackId,
};

use crate::PlayerDeps;
use crate::autoplay;
use crate::playlog::Listening;
use crate::queue::{Entry, Queue};

/// How often the position is published while playing.
const TICK: Duration = Duration::from_millis(250);
/// Previous restarts the track beyond this many seconds.
const RESTART_AFTER: f64 = 3.0;
/// Stop skipping after this many failures in a row.
const MAX_FAILURES: usize = 10;

pub(crate) struct Core {
    output: Box<dyn AudioOutput>,
    recommender: Box<dyn Recommender>,
    sink: Box<dyn PlaySink>,
    clock: Box<dyn Clock>,
    random: Box<dyn Random>,
    events: Sender<PlayerEvent>,

    library: Arc<Library>,
    queue: Queue,
    autoplay_next: Vec<Entry>,
    current: Option<Entry>,
    listening: Option<Listening>,
    shuffle: bool,
    repeat: Repeat,
    autoplay: bool,
    normalization: bool,
    volume: f32,
    playing: bool,
    /// The output holds `current`.
    loaded: bool,
    /// Streamed files that failed since something last played.
    failed: HashSet<PathBuf>,
    /// The snapshot's lists are out of date.
    lists_changed: bool,
}

impl Core {
    pub fn new(deps: PlayerDepsWithoutCallback, events: Sender<PlayerEvent>) -> Self {
        let mut output = deps.output;
        output.set_volume(1.0);
        Self {
            output,
            recommender: deps.recommender,
            sink: deps.sink,
            clock: deps.clock,
            random: deps.random,
            events,
            library: Arc::default(),
            queue: Queue::default(),
            autoplay_next: Vec::new(),
            current: None,
            listening: None,
            shuffle: false,
            repeat: Repeat::Off,
            autoplay: true,
            normalization: false,
            volume: 1.0,
            playing: false,
            loaded: false,
            failed: HashSet::new(),
            lists_changed: false,
        }
    }

    /// Returns false once the thread should end.
    pub fn handle(&mut self, command: PlayerCmd) -> bool {
        match command {
            PlayerCmd::PlayList { ids, start } => self.play_list(&ids, start),
            PlayerCmd::Toggle => {
                if self.playing {
                    self.pause();
                } else {
                    self.play();
                }
            }
            PlayerCmd::Play => self.play(),
            PlayerCmd::Pause => self.pause(),
            PlayerCmd::Next => {
                self.failed.clear();
                let current = self.current.clone();
                self.advance(current, true);
            }
            PlayerCmd::Prev => self.previous(),
            PlayerCmd::Seek(seconds) => self.seek(seconds),
            PlayerCmd::SeekBy(seconds) => {
                if self.loaded {
                    self.seek(self.output.position() + seconds);
                }
            }
            PlayerCmd::SetVolume(gain) => {
                if gain.is_finite() {
                    self.volume = gain.clamp(0.0, 1.0);
                    self.output.set_volume(self.volume);
                }
            }
            PlayerCmd::SetShuffle(on) => {
                if on != self.shuffle {
                    self.shuffle = on;
                    self.queue.reorder_for_shuffle(on, self.random.as_mut());
                    self.queue_changed();
                }
            }
            PlayerCmd::CycleRepeat => self.repeat = self.repeat.cycled(),
            PlayerCmd::SetRepeat(mode) => self.repeat = mode,
            PlayerCmd::SetAutoplay(on) => {
                self.autoplay = on;
                self.queue_changed();
            }
            PlayerCmd::SetNormalization(on) => {
                self.normalization = on;
                self.output.set_normalization(on);
            }
            PlayerCmd::AddToQueue(ids) => {
                let tracks = self.resolve(&ids);
                self.queue.user.extend(tracks);
                self.queue_changed();
            }
            PlayerCmd::PlayNext(ids) => {
                let tracks = self.resolve(&ids);
                self.queue.user.splice(0..0, tracks);
                self.queue_changed();
            }
            PlayerCmd::RemoveFromQueue(i) => {
                self.queue.remove_user(i);
                self.queue_changed();
            }
            PlayerCmd::ClearQueue => {
                self.queue.user.clear();
                self.queue_changed();
            }
            PlayerCmd::MoveQueue { from, to } => {
                self.queue.move_entry(from, to);
                self.queue_changed();
            }
            PlayerCmd::JumpTo(slot) => self.jump_to(slot),
            PlayerCmd::LibraryChanged(library) => self.library_changed(library),
            PlayerCmd::Shutdown => {
                self.shutdown();
                return false;
            }
        }
        true
    }

    pub fn audio_event(&mut self, event: AudioEvent) {
        match event {
            AudioEvent::Ended => self.ended(),
            AudioEvent::Failed(why) => {
                let Some(current) = self.current.clone() else {
                    return;
                };
                let autoplay = self.playing;
                self.skip_failed(current, why, autoplay);
            }
            // The engine carries on by itself.
            AudioEvent::DeviceChanged => {}
        }
    }

    /// Called about four times a second while playing.
    pub fn tick(&mut self) {
        if !self.failed.is_empty() && self.playing && self.output.position() > 1.0 {
            self.failed.clear();
        }
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// Records the current play and stops. Safe to call twice.
    pub fn shutdown(&mut self) {
        self.finish_listening();
        self.output.pause();
        self.playing = false;
    }

    /// Brings `snapshot` up to date; true if anything changed.
    pub fn publish(&mut self, snapshot: &Mutex<Snapshot>) -> bool {
        let position = if self.loaded {
            self.output.position()
        } else {
            0.0
        };
        let duration = self
            .loaded
            .then(|| self.output.duration())
            .flatten()
            .filter(|d| d.is_finite() && *d > 0.0)
            .or_else(|| self.current.as_ref().map(|t| f64::from(t.duration)))
            .unwrap_or(0.0);
        let current = self.current.as_ref().map(|t| t.id.as_str());
        // The lists can be thousands long, so only rebuild them when needed.
        let lists = std::mem::take(&mut self.lists_changed).then(|| {
            let ids = |t: &Entry| t.id.clone();
            (
                self.queue.user.iter().map(ids).collect::<Vec<_>>(),
                self.queue.up_next().map(ids).collect::<Vec<_>>(),
                self.autoplay_next.iter().map(ids).collect::<Vec<_>>(),
            )
        });

        let mut s = snapshot.lock().unwrap_or_else(PoisonError::into_inner);
        let mut changed = s.current.as_deref() != current
            || s.playing != self.playing
            || s.position != position
            || s.duration != duration
            || s.shuffle != self.shuffle
            || s.repeat != self.repeat
            || s.autoplay != self.autoplay
            || s.normalization != self.normalization
            || s.volume != self.volume;
        if s.current.as_deref() != current {
            s.current = current.map(str::to_owned);
        }
        s.playing = self.playing;
        s.position = position;
        s.duration = duration;
        s.shuffle = self.shuffle;
        s.repeat = self.repeat;
        s.autoplay = self.autoplay;
        s.normalization = self.normalization;
        s.volume = self.volume;
        if let Some((user, up_next, auto_next)) = lists {
            changed |= s.user_queue != user || s.up_next != up_next || s.auto_next != auto_next;
            s.user_queue = user;
            s.up_next = up_next;
            s.auto_next = auto_next;
        }
        changed
    }

    /// Ids that are not in the library are left out.
    fn resolve(&self, ids: &[TrackId]) -> Vec<Entry> {
        ids.iter()
            .filter_map(|id| self.library.get(id))
            .map(|t| Arc::new(t.clone()))
            .collect()
    }

    /// Every queue change refreshes the autoplay projection.
    fn queue_changed(&mut self) {
        if self.autoplay {
            autoplay::refill(
                &mut self.autoplay_next,
                &self.queue,
                self.current.as_ref(),
                &self.library,
                self.recommender.as_mut(),
            );
        } else {
            self.autoplay_next.clear();
        }
        self.lists_changed = true;
    }

    fn play_list(&mut self, ids: &[TrackId], start: usize) {
        let context = self.resolve(ids);
        if context.is_empty() {
            return;
        }
        // Unknown ids before the start move it up.
        let start = ids
            .iter()
            .take(start)
            .filter(|id| self.library.get(id).is_some())
            .count()
            .min(context.len() - 1);
        self.queue.context = context;
        self.queue
            .build_order(start, self.shuffle, self.random.as_mut());
        self.autoplay_next.clear();
        self.failed.clear();
        if let Some(track) = self.queue.context_current().cloned() {
            self.load(track, true);
        }
    }

    fn load(&mut self, track: Entry, autoplay: bool) {
        self.finish_listening();
        self.current = Some(track.clone());
        let result = self.output.load(track.stream_path(), autoplay);
        self.loaded = result.is_ok();
        self.playing = self.loaded && autoplay;
        match result {
            Ok(()) => {
                let now = self.clock.now_ms();
                let mut listening = Listening::new(&track, self.output.duration(), now);
                if autoplay {
                    listening.resume(now);
                }
                self.listening = Some(listening);
                self.queue_changed();
            }
            // Without a device no other file would do better.
            Err(error @ AudioError::Device(_)) => {
                self.report_failure(&track.id, error.to_string());
                self.queue_changed();
            }
            Err(error) => self.skip_failed(track, error.to_string(), autoplay),
        }
    }

    fn report_failure(&self, id: &str, message: String) {
        // Nobody listening is fine.
        let _ = self.events.send(PlayerEvent::TrackFailed {
            id: id.to_owned(),
            message,
        });
    }

    /// Toast, then move on. A failed track never joins the back stack, or
    /// Previous would bounce off it forever.
    fn skip_failed(&mut self, track: Entry, message: String, autoplay: bool) {
        let first_time = self.failed.insert(track.stream_path().to_path_buf());
        if first_time {
            self.report_failure(&track.id, message);
        }
        if first_time && self.failed.len() < MAX_FAILURES && self.advance(None, autoplay) {
            return;
        }
        self.finish_listening();
        self.output.pause();
        self.playing = false;
        self.loaded = false;
        self.queue_changed();
    }

    /// `next()` in the JavaScript, without repeat-one and the stop at the end.
    /// `left` goes on the back stack. False if there is nothing to play.
    fn advance(&mut self, left: Option<Entry>, autoplay: bool) -> bool {
        if !self.queue.user.is_empty() {
            let track = self.queue.user.remove(0);
            self.queue.push_back_stack(left);
            self.load(track, autoplay);
            return true;
        }
        let in_context = self.queue.advance().or_else(|| {
            (self.repeat == Repeat::All)
                .then(|| self.queue.restart())
                .flatten()
        });
        if let Some(track) = in_context {
            self.queue.push_back_stack(left);
            self.load(track, autoplay);
            return true;
        }
        if self.autoplay && self.current.is_some() {
            if self.autoplay_next.is_empty() {
                self.queue_changed();
            }
            if !self.autoplay_next.is_empty() {
                let pick = self.autoplay_next.remove(0);
                self.queue.push_back_stack(left);
                self.queue.replace_context(pick.clone());
                self.load(pick, autoplay);
                return true;
            }
        }
        false
    }

    fn ended(&mut self) {
        let Some(current) = self.current.clone() else {
            return;
        };
        self.failed.clear();
        if self.repeat == Repeat::One {
            self.load(current.clone(), true);
        } else if !self.advance(Some(current), true) {
            // Stop at 0:00. Playing it again is not logged.
            self.finish_listening();
            self.output.pause();
            self.output.seek(0.0);
            self.playing = false;
        }
    }

    fn previous(&mut self) {
        self.failed.clear();
        if self.loaded && self.output.position() > RESTART_AFTER {
            self.output.seek(0.0);
        } else if let Some(track) = self.queue.pop_back_stack() {
            self.load(track, true);
        } else if self.loaded {
            self.output.seek(0.0);
        }
    }

    fn jump_to(&mut self, slot: Slot) {
        let track = match slot {
            Slot::User(i) => self.queue.take_user(i),
            Slot::UpNext(j) => self.queue.jump_up_next(j),
            Slot::Auto(i) => {
                let pick = self.autoplay_next.get(i).cloned();
                if let Some(pick) = &pick {
                    self.autoplay_next.drain(..=i);
                    self.queue.replace_context(pick.clone());
                }
                pick
            }
        };
        if let Some(track) = track {
            self.failed.clear();
            let left = self.current.clone();
            self.queue.push_back_stack(left);
            self.load(track, true);
        }
    }

    fn play(&mut self) {
        let Some(current) = self.current.clone() else {
            return;
        };
        if self.playing {
            return;
        }
        self.failed.clear();
        if !self.loaded {
            // The last attempt failed; try again.
            self.load(current, true);
            return;
        }
        self.output.play();
        self.playing = true;
        let now = self.clock.now_ms();
        if let Some(listening) = &mut self.listening {
            listening.resume(now);
        }
    }

    fn pause(&mut self) {
        if !self.playing {
            return;
        }
        self.output.pause();
        self.playing = false;
        let now = self.clock.now_ms();
        if let Some(listening) = &mut self.listening {
            listening.pause(now);
        }
    }

    fn seek(&mut self, seconds: f64) {
        if !self.loaded || !seconds.is_finite() {
            return;
        }
        let mut target = seconds.max(0.0);
        if let Some(duration) = self.output.duration().filter(|d| d.is_finite()) {
            target = target.min(duration);
        }
        self.output.seek(target);
    }

    fn library_changed(&mut self, library: Arc<Library>) {
        self.library = library;
        let library = self.library.clone();
        let current = self.current.as_ref().map(|t| t.id.clone());
        self.queue.refresh(
            &library,
            current.as_deref(),
            self.shuffle,
            self.random.as_mut(),
        );
        self.autoplay_next = self
            .autoplay_next
            .iter()
            .filter_map(|t| library.get(&t.id))
            .map(|t| Arc::new(t.clone()))
            .collect();
        // A vanished current track plays on under its old record.
        if let Some(fresh) = current.and_then(|id| library.get(&id)) {
            self.current = Some(Arc::new(fresh.clone()));
        }
        self.queue_changed();
    }

    fn finish_listening(&mut self) {
        let now = self.clock.now_ms();
        if let Some(play) = self.listening.take().and_then(|l| l.finish(now)) {
            self.sink.record_play(play);
        }
    }
}

/// [`PlayerDeps`] minus `on_change`, which the loop keeps for itself.
pub(crate) struct PlayerDepsWithoutCallback {
    pub output: Box<dyn AudioOutput>,
    pub recommender: Box<dyn Recommender>,
    pub sink: Box<dyn PlaySink>,
    pub clock: Box<dyn Clock>,
    pub random: Box<dyn Random>,
}

impl PlayerDeps {
    pub(crate) fn split(self) -> (PlayerDepsWithoutCallback, Box<dyn Fn() + Send>) {
        (
            PlayerDepsWithoutCallback {
                output: self.output,
                recommender: self.recommender,
                sink: self.sink,
                clock: self.clock,
                random: self.random,
            },
            self.on_change,
        )
    }
}

/// The thread body. Sleeps until there is something to do, except for the
/// position ticks while playing.
pub(crate) fn run(
    mut core: Core,
    commands: Receiver<PlayerCmd>,
    mut audio: Receiver<AudioEvent>,
    snapshot: &Mutex<Snapshot>,
    on_change: &dyn Fn(),
) {
    loop {
        let tick = if core.is_playing() {
            TICK
        } else {
            Duration::MAX
        };
        let mut alive = true;
        // `Duration::MAX` never elapses.
        select! {
            recv(commands) -> command => match command {
                Ok(command) => alive = core.handle(command),
                Err(_) => {
                    core.shutdown();
                    alive = false;
                }
            },
            recv(audio) -> event => match event {
                Ok(event) => core.audio_event(event),
                // The engine is gone; do not spin on its closed channel.
                Err(_) => audio = never(),
            },
            default(tick) => core.tick(),
        }
        if core.publish(snapshot) {
            on_change();
        }
        if !alive {
            return;
        }
    }
}

//! Context, play order, user queue and back stack. No audio here.

use std::collections::VecDeque;
use std::sync::Arc;

use mp_core::{Library, Random, Slot, Track};

/// The queues share records, so a long context is cheap to move around.
pub(crate) type Entry = Arc<Track>;

const BACK_LIMIT: usize = 200;

#[derive(Default)]
pub(crate) struct Queue {
    /// Context tracks: album, playlist or song list.
    pub context: Vec<Entry>,
    /// Indices into `context`, in play order.
    pub order: Vec<usize>,
    /// Pointer within `order`; `None` is the JavaScript's -1.
    pub pos: Option<usize>,
    /// Queued by hand; always goes before the context.
    pub user: Vec<Entry>,
    /// Previously played, newest last.
    pub back: VecDeque<Entry>,
}

impl Queue {
    /// Index in `order` of the first entry still to come.
    fn next_index(&self) -> usize {
        self.pos.map_or(0, |p| p + 1)
    }

    fn at(&self, order_index: usize) -> Option<&Entry> {
        self.order
            .get(order_index)
            .and_then(|&i| self.context.get(i))
    }

    pub fn context_current(&self) -> Option<&Entry> {
        self.pos.and_then(|p| self.at(p))
    }

    pub fn up_next(&self) -> impl DoubleEndedIterator<Item = &Entry> {
        self.order
            .get(self.next_index()..)
            .unwrap_or_default()
            .iter()
            .filter_map(|&i| self.context.get(i))
    }

    fn index_in_context(&self, id: &str) -> Option<usize> {
        self.context.iter().position(|t| t.id == id)
    }

    /// Rebuilds `order` with `context[start]` as the current entry. Shuffling
    /// puts it first and shuffles all the others.
    pub fn build_order(&mut self, start: usize, shuffle: bool, random: &mut dyn Random) {
        if !shuffle {
            self.order = (0..self.context.len()).collect();
            self.pos = Some(start);
            return;
        }
        let mut rest: Vec<usize> = (0..self.context.len()).filter(|&i| i != start).collect();
        for i in (1..rest.len()).rev() {
            let j = ((random.random() * (i + 1) as f64) as usize).min(i);
            rest.swap(i, j);
        }
        rest.insert(0, start);
        self.order = rest;
        self.pos = Some(0);
    }

    /// Turning shuffle on or off keeps the context entry where playback is.
    pub fn reorder_for_shuffle(&mut self, shuffle: bool, random: &mut dyn Random) {
        let anchor = self
            .context_current()
            .and_then(|t| self.index_in_context(&t.id));
        if let Some(start) = anchor {
            self.build_order(start, shuffle, random);
        }
    }

    pub fn push_back_stack(&mut self, track: Option<Entry>) {
        if let Some(track) = track {
            self.back.push_back(track);
            if self.back.len() > BACK_LIMIT {
                self.back.pop_front();
            }
        }
    }

    /// The previously played track. If it is part of the context, playback
    /// continues from there.
    pub fn pop_back_stack(&mut self) -> Option<Entry> {
        let track = self.back.pop_back()?;
        if let Some(i) = self.index_in_context(&track.id) {
            self.pos = self.order.iter().position(|&o| o == i);
        }
        Some(track)
    }

    /// Steps to the next context entry, if there is one.
    pub fn advance(&mut self) -> Option<Entry> {
        let next = self.next_index();
        let track = self.at(next)?.clone();
        self.pos = Some(next);
        Some(track)
    }

    /// Repeat-all: back to the first entry.
    pub fn restart(&mut self) -> Option<Entry> {
        let track = self.at(0)?.clone();
        self.pos = Some(0);
        Some(track)
    }

    /// Autoplay: the pick becomes a context of one.
    pub fn replace_context(&mut self, track: Entry) {
        self.context = vec![track];
        self.order = vec![0];
        self.pos = Some(0);
    }

    /// Removes and returns user entry `i`, discarding those above it.
    pub fn take_user(&mut self, i: usize) -> Option<Entry> {
        let track = self.user.get(i)?.clone();
        self.user.drain(..=i);
        Some(track)
    }

    /// Jumps to entry `j` of up next.
    pub fn jump_up_next(&mut self, j: usize) -> Option<Entry> {
        let target = self.next_index().checked_add(j)?;
        let track = self.at(target)?.clone();
        self.pos = Some(target);
        Some(track)
    }

    pub fn remove_user(&mut self, i: usize) {
        if i < self.user.len() {
            self.user.remove(i);
        }
    }

    /// Drag and drop between the two editable sections. The autoplay section
    /// is read only.
    pub fn move_entry(&mut self, from: Slot, to: Slot) {
        let first = self.next_index();
        match (from, to) {
            (Slot::User(from), Slot::User(to)) if from < self.user.len() => {
                let track = self.user.remove(from);
                self.user.insert(to.min(self.user.len()), track);
            }
            (Slot::UpNext(from), Slot::UpNext(to)) => {
                let (from, to) = (first.saturating_add(from), first.saturating_add(to));
                if from < self.order.len() && to < self.order.len() {
                    let index = self.order.remove(from);
                    self.order.insert(to, index);
                }
            }
            (Slot::UpNext(from), Slot::User(to)) => {
                let from = first.saturating_add(from);
                if from < self.order.len() {
                    let index = self.order.remove(from);
                    if let Some(track) = self.context.get(index) {
                        self.user.insert(to.min(self.user.len()), track.clone());
                    }
                }
            }
            (Slot::User(from), Slot::UpNext(to)) if from < self.user.len() => {
                let track = self.user.remove(from);
                self.context.push(track);
                let to = first.saturating_add(to).min(self.order.len());
                self.order.insert(to, self.context.len() - 1);
            }
            _ => {}
        }
    }

    /// After a rescan every entry follows its id to the new record, and
    /// vanished tracks drop out. `current` is the id of what is playing.
    pub fn refresh(
        &mut self,
        library: &Library,
        current: Option<&str>,
        shuffle: bool,
        random: &mut dyn Random,
    ) {
        let fresh = |t: &Entry| library.get(&t.id).map(|t| Arc::new(t.clone()));

        // Where each old context index ends up.
        let mut moved = Vec::with_capacity(self.context.len());
        let mut context = Vec::with_capacity(self.context.len());
        for track in &self.context {
            moved.push(fresh(track).map(|t| {
                context.push(t);
                context.len() - 1
            }));
        }
        self.context = context;
        self.user = self.user.iter().filter_map(fresh).collect();
        self.back = self.back.iter().filter_map(fresh).collect();

        if let Some(start) = current.and_then(|id| self.index_in_context(id)) {
            self.build_order(start, shuffle, random);
            return;
        }
        // What plays is not in the context: keep the order, without the gaps.
        // (The JavaScript leaves stale indices here.)
        let kept = |i: &usize| moved.get(*i).copied().flatten();
        let passed = self
            .order
            .iter()
            .take(self.next_index())
            .filter_map(kept)
            .count();
        self.order = self.order.iter().filter_map(kept).collect();
        self.pos = passed.checked_sub(1);
    }
}

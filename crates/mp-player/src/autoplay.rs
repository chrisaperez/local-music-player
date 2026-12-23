//! The visible autoplay projection: the next ten picks
//! for when the context runs out.

use std::sync::Arc;

use mp_core::{ExcludeSet, Library, Recommender};

use crate::queue::{Entry, Queue};

pub(crate) const PROJECTION: usize = 10;
/// How much of the back stack autoplay will not repeat.
const RECENT: usize = 60;

/// Keeps the picks that are still allowed and tops the list up to ten, each
/// pick seeding the next.
pub(crate) fn refill(
    picks: &mut Vec<Entry>,
    queue: &Queue,
    current: Option<&Entry>,
    library: &Library,
    recommender: &mut dyn Recommender,
) {
    let mut exclude = ExcludeSet::default();
    for track in current
        .into_iter()
        .chain(&queue.user)
        .chain(queue.up_next())
    {
        exclude.insert(track);
    }
    picks.retain(|t| !exclude.contains(t));
    for track in queue.back.iter().rev().take(RECENT) {
        exclude.insert(track);
    }
    for track in picks.iter() {
        exclude.insert(track);
    }

    let seed = picks
        .last()
        .or_else(|| queue.user.last())
        .or_else(|| queue.up_next().next_back())
        .or(current);
    let Some(mut seed) = seed.cloned() else {
        picks.clear();
        return;
    };
    let mut tries = 0;
    while picks.len() < PROJECTION && tries < PROJECTION * 3 {
        tries += 1;
        let Some(pick) = recommender
            .recommend_next(library, &seed, &exclude)
            .and_then(|id| library.get(&id))
        else {
            break;
        };
        let pick = Arc::new(pick.clone());
        exclude.insert(&pick);
        picks.push(pick.clone());
        seed = pick;
    }
}

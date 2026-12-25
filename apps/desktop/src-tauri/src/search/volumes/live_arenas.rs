//! How many arenas of a volume are in memory, so that overlapping searches can't each hold one.
//!
//! A search keeps the arena it was handed until it has its answer, and a catch-up behind it goes
//! into a new one ([`catch_up_volume`](super::catch_up_volume)). On a big drive each is hundreds
//! of MB, so a volume has [`MOST`] at a time and the next one waits for a search to finish.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use crate::ignore_poison::IgnorePoison;

/// The one searches are handed, and the one before it that some search still reads.
const MOST: usize = 2;

/// The longest anybody waits for searches to let go of an arena. They hold one while they scan
/// it, a second or two on the biggest drives, so this is for one that's stuck.
pub(super) const PATIENCE: Duration = Duration::from_secs(10);

/// By volume, the arenas in memory.
static LIVE: LazyLock<Mutex<HashMap<String, usize>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Woken each time one goes.
static ONE_WENT: Condvar = Condvar::new();

/// Counts one arena for as long as anybody has it. Beside the arena in
/// [`LoadedVolume`](super::LoadedVolume), and after it: fields drop in order, so by the time
/// this says the arena is gone its memory is.
pub(super) struct LiveArena {
    volume_id: String,
}

impl LiveArena {
    pub(super) fn new(volume_id: &str) -> Arc<Self> {
        *LIVE.lock_ignore_poison().entry(volume_id.to_string()).or_default() += 1;
        Arc::new(Self {
            volume_id: volume_id.to_string(),
        })
    }
}

impl Drop for LiveArena {
    fn drop(&mut self) {
        let mut live = LIVE.lock_ignore_poison();
        if let Some(count) = live.get_mut(&self.volume_id) {
            *count -= 1;
            if *count == 0 {
                live.remove(&self.volume_id);
            }
        }
        drop(live);
        ONE_WENT.notify_all();
    }
}

/// How many arenas of the volume are in memory.
pub(super) fn count(volume_id: &str) -> usize {
    LIVE.lock_ignore_poison().get(volume_id).copied().unwrap_or(0)
}

/// Whether the volume may have one more. Asked under its load gate, which every new arena is
/// made under, so the place is still there when it's taken.
pub(super) fn has_room(volume_id: &str) -> bool {
    count(volume_id) < MOST
}

/// Wait until [`has_room`], `patience` at most. Whether it has. ❗ The caller holds no arena of
/// the volume itself.
pub(super) fn wait_for_room(volume_id: &str, patience: Duration) -> bool {
    let full = |live: &mut HashMap<String, usize>| live.get(volume_id).is_some_and(|count| *count >= MOST);
    let (_live, waited) = ONE_WENT
        .wait_timeout_while(LIVE.lock_ignore_poison(), patience, full)
        .unwrap_or_else(PoisonError::into_inner);
    !waited.timed_out()
}

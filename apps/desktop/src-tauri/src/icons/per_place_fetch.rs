//! Real-place icon fetches (`special:*`, `pkg:*`, `path:*`), each on its own detached thread
//! with a bounded wait, so one slow place costs only its own icon.
//!
//! `get_icons` runs under the IPC command's 2 s deadline, and a timed-out call answers nothing
//! at all. A place's lookup can hang for as long as a dead share takes to fail, so it never
//! holds up the batch: `get_icons` resolves the type ids first, then waits here only up to
//! what's left of its budget. A fetch that outlives the wait keeps running and caches its icon
//! when it lands, so the next request hits it. At most [`MAX_IN_FLIGHT`] run at once and a
//! place already in flight isn't asked again, so stuck threads can't pile up with every visit.
//!
//! "In flight" counts per cache generation: a lookup started before a flush can't be cached
//! (`cache_icon` refuses it), so it doesn't stop the refetch after the flush from asking again.
//! It did, and the special folders stayed blank after an App color switch until a relaunch
//! (#1479).

use std::collections::HashMap;
use std::sync::mpsc;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use cmdr_fs::icons::own_icons;
use cmdr_fs::ignore_poison::IgnorePoison;

use super::disk_cache;
use super::memory_cache::{CacheEpoch, cache_icon};

/// Real-place lookups running at once, across every caller.
pub(super) const MAX_IN_FLIGHT: usize = 16;

/// The lookups running right now.
static IN_FLIGHT: LazyLock<Mutex<InFlight>> = LazyLock::new(|| {
    Mutex::new(InFlight {
        by_id: HashMap::new(),
        running: 0,
    })
});

/// The lookups running right now, under one lock so a claim and a release can't interleave.
struct InFlight {
    /// Each icon id being looked up, with the cache generation its lookup started under. A
    /// newer generation's claim replaces an older one's entry: that lookup can't be cached.
    by_id: HashMap<String, u64>,
    /// Every lookup thread still running, stale ones included: what [`MAX_IN_FLIGHT`] caps.
    running: usize,
}

/// Fetches each `(icon_id, real_path)` through the platform, waiting at most `wait`, and
/// answers the ones that landed in time. Every landed icon is cached (memory, plus the disk
/// tier where `own_icons::keeps_on_disk` allows) whether or not it beat the wait.
pub(super) fn fetch_within(items: Vec<(String, String)>, epoch: CacheEpoch, wait: Duration) -> Vec<(String, String)> {
    fetch_within_using(items, epoch, wait, |path| {
        super::platform::fetch_path_icons(vec![path.to_string()])
            .pop()
            .and_then(|(_, url)| url)
    })
}

/// [`fetch_within`] with the per-place lookup injected, for tests.
fn fetch_within_using(
    items: Vec<(String, String)>,
    epoch: CacheEpoch,
    wait: Duration,
    fetch: fn(&str) -> Option<String>,
) -> Vec<(String, String)> {
    let deadline = Instant::now() + wait;
    let generation = epoch.generation();
    let (sender, receiver) = mpsc::channel();
    let mut started = 0usize;
    for (icon_id, real_path) in items {
        if !claim(&icon_id, generation) {
            continue;
        }
        let sender = sender.clone();
        let id = icon_id.clone();
        let spawned = std::thread::Builder::new()
            .name("icon_place_fetch".into())
            .spawn(move || {
                let url = fetch(&real_path);
                if let Some(url) = &url
                    && cache_icon(epoch, id.clone(), url.clone())
                    && own_icons::keeps_on_disk(&id)
                {
                    disk_cache::store(&id, &real_path, epoch.variant, url);
                }
                release(&id, generation);
                // The receiver is gone once the caller stopped waiting: the icon is cached anyway.
                let _ = sender.send((id, url));
            });
        match spawned {
            Ok(_) => started += 1,
            Err(e) => {
                release(&icon_id, generation);
                log::warn!(target: "icons", "Couldn't start a place icon lookup: {e}");
            }
        }
    }
    drop(sender);

    let mut landed = Vec::with_capacity(started);
    for _ in 0..started {
        match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok((icon_id, Some(url))) => landed.push((icon_id, url)),
            Ok((_, None)) => {}
            Err(_) => break,
        }
    }
    landed
}

/// Marks `icon_id` in flight under `generation`, or answers false when a lookup of it from the
/// same generation already is, or the cap is reached.
fn claim(icon_id: &str, generation: u64) -> bool {
    let mut in_flight = IN_FLIGHT.lock_ignore_poison();
    if in_flight.running >= MAX_IN_FLIGHT || in_flight.by_id.get(icon_id) == Some(&generation) {
        return false;
    }
    in_flight.by_id.insert(icon_id.to_string(), generation);
    in_flight.running += 1;
    true
}

/// Ends a lookup [`claim`] started: one fewer running, and its id no longer in flight unless a
/// newer generation's lookup claimed it since.
fn release(icon_id: &str, generation: u64) {
    let mut in_flight = IN_FLIGHT.lock_ignore_poison();
    in_flight.running = in_flight.running.saturating_sub(1);
    if in_flight.by_id.get(icon_id) == Some(&generation) {
        in_flight.by_id.remove(icon_id);
    }
}

#[cfg(test)]
#[path = "per_place_fetch_test.rs"]
mod tests;

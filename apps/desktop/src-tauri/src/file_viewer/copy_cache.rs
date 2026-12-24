//! Recent copies of files the OS can't open, shared by the viewer (F3) and Quick Look: a file
//! copied out of an archive or off a phone or server stays on disk for a short while after its
//! last holder lets go, so opening it again (in either) shows at once instead of pulling it
//! again.
//!
//! - **One entry point** ([`SharedCopies::copy_out`]): stat, the caller's size limit, a kept
//!   copy, and only then a pull, whose copy is kept. A hit still answers `TooLargeToPreview`
//!   past a lower limit (Quick Look's, against a copy F3 kept), and a stale request still
//!   answers `Cancelled` (the stat checks the flag).
//! - **Keyed by what it's a copy of**: volume id, app path, and the source's [`SourceStamp`]
//!   (size and modified time, plus the archive file's for an entry inside one), so a changed
//!   source never shows stale bytes. A source with no stamp isn't kept.
//! - **The cache owns each copy's subdir; holders get leases.** A caller gets a
//!   [`PreviewTemp`] whose removal is a [`Lease`]: while it lives the copy never expires,
//!   and dropping it (the viewer's last session closed, the panel moved on) starts the copy's
//!   [`TTL`]. A reuse resets it. A copy that isn't kept comes with the subdir itself and goes
//!   with its last holder, as before.
//! - **Capped** at the smaller of 1% of the temp dir's drive and 10% of its free space
//!   (`cmdr_local::space::budget_at`), measured on each new copy; past it, the least recently used idle copy goes first.
//! - **One timer, set for the next deadline** (subscribe, don't poll), and everything goes on
//!   quit ([`forget_all`], from `app_lifecycle.rs`'s `Exit`). A crash leaves the copies to the
//!   viewer's `.cmdr-viewer-*` startup reaper.
//!
//! The core ([`CopyCache`]) takes `now` and the budget as arguments, so its tests drive a clock
//! of their own; [`SharedCopies`] wires it to the real clock, the disk, and the timer.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use cmdr_fs::app_path::AppPath;

use super::ViewerError;
use super::host::pulls::{PreviewTemp, TempRemoval};
use super::materialize::{MaterializedFile, stat_for_pull, unkeyed_preview_temp};
use super::pending_open::PendingOpen;
use super::source_stamp::{SourceStamp, stamp_of};
use crate::ignore_poison::IgnorePoison;

/// How long an idle copy stays after its last use.
pub(crate) const TTL: Duration = Duration::from_secs(120);

/// What a copy is a copy of.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct CopyKey {
    volume_id: String,
    path: String,
    stamp: SourceStamp,
}

impl CopyKey {
    /// The key for `path` (wire form) on `volume_id` at `stamp`.
    pub(crate) fn new(volume_id: &str, path: &str, stamp: SourceStamp) -> Self {
        Self {
            volume_id: volume_id.to_string(),
            path: path.to_string(),
            stamp,
        }
    }
}

/// One kept copy.
struct Entry {
    /// The copy, owning its subdir: dropping it removes the file.
    copy: PreviewTemp,
    /// Which entry this is, so a lease on an entry since replaced under the same key (its
    /// temp went missing, then a fresh pull) lets go of nothing.
    id: u64,
    /// Bytes on disk.
    size: u64,
    /// Live leases: nonzero means in use, so it neither expires nor goes.
    holders: usize,
    /// When the last holder let go, `None` while held.
    idle_since: Option<Instant>,
    /// Higher is more recent, for least-recently-used eviction.
    last_used: u64,
}

/// A holder's claim on a kept copy: the file, and the entry it holds.
#[derive(Debug)]
pub(crate) struct Held {
    pub(crate) temp_file: PathBuf,
    id: u64,
}

/// The kept copies, with no clock or disk of its own.
#[derive(Default)]
pub(crate) struct CopyCache {
    entries: HashMap<CopyKey, Entry>,
    total: u64,
    /// The cap taken at the last insert, which a release also evicts against.
    budget: u64,
    tick: u64,
}

/// Copies a call let go of. Dropping one removes its temp, so callers drop these OUTSIDE the
/// cache's lock.
pub(crate) type Released = Vec<PreviewTemp>;

impl CopyCache {
    fn next_tick(&mut self) -> u64 {
        self.tick += 1;
        self.tick
    }

    /// The kept copy for `key`, now held once more, or `None`. A copy whose temp went from
    /// under it (removed by hand) is dropped and misses.
    pub(crate) fn take(&mut self, key: &CopyKey) -> Option<Held> {
        let tick = self.next_tick();
        let entry = self.entries.get_mut(key)?;
        if !entry.copy.temp_file.exists() {
            if let Some(gone) = self.entries.remove(key) {
                self.total = self.total.saturating_sub(gone.size);
            }
            return None;
        }
        entry.holders += 1;
        entry.idle_since = None;
        entry.last_used = tick;
        Some(Held {
            temp_file: entry.copy.temp_file.clone(),
            id: entry.id,
        })
    }

    /// Keeps `copy` (`size` bytes) under `key`, held once, and evicts idle copies past
    /// `budget`. `Err(copy)` hands back a copy bigger than the whole budget, which isn't kept.
    /// A key already kept (two pulls of one file finished together) keeps the first copy.
    pub(crate) fn insert(
        &mut self,
        key: CopyKey,
        copy: PreviewTemp,
        size: u64,
        budget: u64,
    ) -> Result<(Held, Released), PreviewTemp> {
        self.budget = budget;
        if size > budget {
            return Err(copy);
        }
        if let Some(kept) = self.take(&key) {
            return Ok((kept, vec![copy]));
        }
        let tick = self.next_tick();
        let held = Held {
            temp_file: copy.temp_file.clone(),
            id: tick,
        };
        self.entries.insert(
            key,
            Entry {
                copy,
                id: tick,
                size,
                holders: 1,
                idle_since: None,
                last_used: tick,
            },
        );
        self.total += size;
        Ok((held, self.evict_over_budget()))
    }

    /// One holder of entry `id` under `key` let go at `now`: the last one starts its [`TTL`].
    pub(crate) fn release(&mut self, key: &CopyKey, id: u64, now: Instant) -> Released {
        let tick = self.next_tick();
        if let Some(entry) = self.entries.get_mut(key).filter(|entry| entry.id == id) {
            entry.holders = entry.holders.saturating_sub(1);
            entry.last_used = tick;
            if entry.holders == 0 {
                entry.idle_since = Some(now);
            }
        }
        self.evict_over_budget()
    }

    /// Lets go of every idle copy whose [`TTL`] ran out by `now`.
    pub(crate) fn expire(&mut self, now: Instant) -> Released {
        let expired: Vec<CopyKey> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.idle_since.is_some_and(|since| since + TTL <= now))
            .map(|(key, _)| key.clone())
            .collect();
        expired.iter().filter_map(|key| self.remove(key)).collect()
    }

    /// When the next idle copy expires, `None` when none is idle.
    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.entries
            .values()
            .filter_map(|entry| entry.idle_since.map(|since| since + TTL))
            .min()
    }

    /// Lets go of every copy, held or not (on quit).
    pub(crate) fn clear(&mut self) -> Released {
        self.total = 0;
        self.entries.drain().map(|(_, entry)| entry.copy).collect()
    }

    /// Bytes the kept copies hold.
    #[cfg(test)]
    pub(crate) fn total_bytes(&self) -> u64 {
        self.total
    }

    /// Whether a copy is kept under `key`.
    #[cfg(test)]
    pub(crate) fn holds(&self, key: &CopyKey) -> bool {
        self.entries.contains_key(key)
    }

    fn remove(&mut self, key: &CopyKey) -> Option<PreviewTemp> {
        let entry = self.entries.remove(key)?;
        self.total = self.total.saturating_sub(entry.size);
        Some(entry.copy)
    }

    /// Lets go of idle copies, least recently used first, until the total fits the budget.
    /// Held copies stay whatever they weigh: someone is showing them.
    fn evict_over_budget(&mut self) -> Released {
        let mut released = Vec::new();
        while self.total > self.budget {
            let oldest = self
                .entries
                .iter()
                .filter(|(_, entry)| entry.holders == 0)
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(key, _)| key.clone());
            let Some(key) = oldest else { break };
            released.extend(self.remove(&key));
        }
        released
    }
}

/// The cache wired to the real clock, the disk, and the expiry timer.
pub(crate) struct SharedCopies {
    cache: Mutex<CopyCache>,
    /// The one pending expiry, replaced whenever the next deadline changes.
    timer: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
}

/// The kept copies, process-wide: the viewer's windows and the Quick Look panel share them.
pub(crate) static COPIES: LazyLock<SharedCopies> = LazyLock::new(SharedCopies::new);

impl std::fmt::Debug for SharedCopies {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SharedCopies")
    }
}

impl SharedCopies {
    fn new() -> Self {
        Self {
            cache: Mutex::new(CopyCache::default()),
            timer: Mutex::new(None),
        }
    }

    /// A cache of its own, for a test that mustn't share the process-wide one.
    #[cfg(test)]
    pub(crate) fn leaked() -> &'static Self {
        Box::leak(Box::new(Self::new()))
    }

    /// What to open for `requested` on `volume_id`: a copy (kept from a recent open, or pulled
    /// into `dir` now and kept) when the OS can't open the path, else `Ok(None)` and the caller
    /// opens it where it is. Refuses a file over `limit` with `TooLargeToPreview` before
    /// reusing or pulling anything. `open` watches the pull and stops it once abandoned, as
    /// `cancel` does. Blocking.
    ///
    /// Each call re-stats the source, so a changed file misses and pulls fresh.
    pub(crate) fn copy_out(
        &'static self,
        requested: &AppPath,
        volume_id: &str,
        dir: &Path,
        limit: u64,
        open: &PendingOpen,
        cancel: Option<&AtomicBool>,
    ) -> Result<Option<PreviewTemp>, ViewerError> {
        let Some(stated) = stat_for_pull(requested, volume_id, open, cancel)? else {
            return Ok(None);
        };
        let size = stated.entry.size.unwrap_or(0);
        if size > limit {
            return Err(ViewerError::TooLargeToPreview { size, cap: limit });
        }
        let key =
            stamp_of(&stated, requested, volume_id).map(|stamp| CopyKey::new(volume_id, &requested.wire(), stamp));
        if let Some(kept) = key.as_ref().and_then(|key| self.take(key, requested, volume_id)) {
            return Ok(Some(kept));
        }
        let file = stated.pull(dir, limit, open, cancel)?;
        Ok(Some(self.keep(key, file, requested, volume_id)))
    }

    /// The kept copy for `key`, leased to the caller as a copy of `requested`, or `None`.
    fn take(&'static self, key: &CopyKey, requested: &AppPath, volume_id: &str) -> Option<PreviewTemp> {
        let held = self.cache.lock_ignore_poison().take(key)?;
        // Held now, so it no longer has a deadline.
        self.reschedule();
        Some(self.lease(key.clone(), held, requested, volume_id))
    }

    /// Keeps a fresh copy under `key` (when it has one and fits) and leases it to the caller;
    /// a copy that isn't kept goes with the caller's last holder. Measures the budget for the
    /// copy's drive now.
    fn keep(
        &'static self,
        key: Option<CopyKey>,
        file: MaterializedFile,
        requested: &AppPath,
        volume_id: &str,
    ) -> PreviewTemp {
        let owner = unkeyed_preview_temp(file);
        let Some(key) = key else {
            return owned(owner, requested, volume_id);
        };
        let size = std::fs::metadata(&owner.temp_file).map(|meta| meta.len()).unwrap_or(0);
        let budget = owner.temp_file.parent().map(cmdr_local::space::budget_at).unwrap_or(0);
        let inserted = self.cache.lock_ignore_poison().insert(key.clone(), owner, size, budget);
        match inserted {
            Ok((held, released)) => {
                drop(released);
                self.lease(key, held, requested, volume_id)
            }
            Err(owner) => owned(owner, requested, volume_id),
        }
    }

    /// A temp of `held`'s file whose last drop starts the copy's [`TTL`]. Keyed by the source,
    /// so a viewer window's view switch shares it.
    fn lease(&'static self, key: CopyKey, held: Held, requested: &AppPath, volume_id: &str) -> PreviewTemp {
        let lease = Lease {
            copies: self,
            key,
            id: held.id,
        };
        PreviewTemp::new(held.temp_file, requested.to_owned(), volume_id, Box::new(lease))
    }

    fn release(&'static self, key: &CopyKey, id: u64) {
        let released = self.cache.lock_ignore_poison().release(key, id, Instant::now());
        drop(released);
        self.reschedule();
    }

    /// Lets go of every copy whose time ran out by `now`, then waits for the next one.
    fn expire_at(&'static self, now: Instant) {
        let released = self.cache.lock_ignore_poison().expire(now);
        drop(released);
        self.reschedule();
    }

    /// Points the one timer at the next deadline, or stops it when nothing is idle.
    fn reschedule(&'static self) {
        // The timer's lock first, then the deadline: two reschedules racing can't leave the
        // timer on a deadline the other one already moved.
        let mut timer = self.timer.lock_ignore_poison();
        let deadline = self.cache.lock_ignore_poison().next_deadline();
        if let Some(pending) = timer.take() {
            pending.abort();
        }
        if let Some(deadline) = deadline {
            *timer = Some(tauri::async_runtime::spawn(async move {
                tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await;
                self.expire_at(Instant::now());
            }));
        }
    }

    /// Lets go of every copy and stops the timer.
    fn forget_all(&'static self) {
        let released = self.cache.lock_ignore_poison().clear();
        drop(released);
        if let Some(pending) = self.timer.lock_ignore_poison().take() {
            pending.abort();
        }
    }

    /// When the next idle copy expires, `None` while every copy is held.
    #[cfg(test)]
    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.cache.lock_ignore_poison().next_deadline()
    }

    /// [`Self::expire_at`], for a test that moves its own clock.
    #[cfg(test)]
    pub(crate) fn expire_as_of(&'static self, now: Instant) {
        self.expire_at(now);
    }

    /// Lets go of every copy idle now, as if its two minutes ran out: a test's way to see
    /// that a closed session's copy goes with no sleep.
    #[cfg(test)]
    pub(crate) fn run_out_the_clock(&'static self) {
        self.expire_at(Instant::now() + TTL);
    }
}

/// Lets go of every kept copy, on quit. A copy still leased (a viewer window, the panel) loses
/// its file too: the app is going.
pub(crate) fn forget_all() {
    COPIES.forget_all();
}

/// One holder's claim on a kept copy: dropping it lets go once, and the last one starts the
/// copy's [`TTL`].
#[derive(Debug)]
struct Lease {
    copies: &'static SharedCopies,
    key: CopyKey,
    id: u64,
}

impl TempRemoval for Lease {}

impl Drop for Lease {
    fn drop(&mut self) {
        self.copies.release(&self.key, self.id);
    }
}

/// A copy nothing keeps, owning its subdir: it goes with the caller's last holder.
#[derive(Debug)]
struct Owned {
    /// Held for its `Drop`, which removes the subdir.
    _owner: PreviewTemp,
}

impl TempRemoval for Owned {}

/// `owner` handed to the caller as a copy of `requested`, so a view switch shares it.
fn owned(owner: PreviewTemp, requested: &AppPath, volume_id: &str) -> PreviewTemp {
    let temp_file = owner.temp_file.clone();
    PreviewTemp::new(
        temp_file,
        requested.to_owned(),
        volume_id,
        Box::new(Owned { _owner: owner }),
    )
}

#[cfg(test)]
#[path = "copy_cache_test.rs"]
mod tests;

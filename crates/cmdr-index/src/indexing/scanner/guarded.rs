//! What every guarded walk shares, whether it fills the index or reads ground for a caller: what it makes
//! of a child a folder listed, and how the walker is run.

use std::time::Duration;

use cmdr_fs::firmlinks;
use cmdr_fs::log_private::LogPrivate;

use super::walker::{self, DEFAULT_GIVE_UP_AFTER, DEFAULT_PER_ENTRY_ALLOWANCE, RawDirEntry, WALK_THREADS, WalkConfig};
use super::{EMIT_INTERVAL, WATCHDOG_INTERVAL, WalkHeartbeat, WalkPolicy, is_canonicalization_alias, native_text};
use crate::indexing::metadata;

impl WalkPolicy {
    /// What this walk makes of one child a folder listed, or `None` when it leaves the child out
    /// altogether: no row, not just no descent.
    ///
    /// The one judgment every guarded walk shares, whether it fills the index or reads ground for a
    /// caller: two answers here would be two different drives.
    pub(super) fn judge(&self, child: &RawDirEntry) -> Option<JudgedChild> {
        let path_str = native_text(&child.path);

        // The structural exclusion policy, when this walk runs it: which rules
        // apply comes from the volume KIND (`BootDisk` for the `/`-rooted boot
        // scan, `MountRooted` for a drive at `/Volumes/X`, which must index its
        // own subtree), whether they run at all comes from what the walk is.
        if self.excludes(&path_str) {
            return None;
        }
        // Skip canonicalization aliases (/tmp, /var, /etc, Data-volume
        // firmlinks): the real dir owns the canonical slot. Everything we
        // actually store normalizes to itself, so the carried `parent_id` is exact.
        let normalized = firmlinks::normalize_path(&path_str);
        if is_canonicalization_alias(&path_str, &normalized) {
            return None;
        }

        let is_dir = child.file_type == walker::RawFileType::Dir;
        let is_symlink = child.file_type == walker::RawFileType::Symlink;

        // Something is mounted here, so this directory is another volume's
        // ground. Cut exactly as an exclusion does — no row, not just no
        // descent: a row nothing ever lists would sit in the frontier forever
        // and hand itself to every later search, and the bytes under it belong
        // in the other volume's `dir_stats`, not this one's. Only for a walk
        // that pins a device, and only for directories, so it costs one `lstat`
        // per discovered directory on the search walk and nothing at all on a
        // full scan.
        if is_dir && self.leaves_the_volume(&child.path) {
            log::debug!(
                "Scanner: not descending into {}, it's on another volume",
                LogPrivate::dir_path(&child.path)
            );
            return None;
        }

        // Prefer the reader's inline stat (macOS `getattrlistbulk` supplies it,
        // avoiding a per-entry `lstat` — the dominant local-walk cost). When the
        // reader didn't provide it (`std_read_dir`, or a bulk-read fallback),
        // stat the entry here. Both funnel through `metadata`'s rules.
        let stat = match child.stat {
            Some(s) => metadata::metadata_from_raw(
                s.logical_size,
                s.physical_size,
                s.modified_at,
                s.inode,
                s.nlink,
                is_dir,
                is_symlink,
                child.tags.clone(),
            ),
            None => match cmdr_fs::dir_read::lstat_listed(&child.path) {
                Ok(stat) => metadata::extract_metadata(&child.path, &stat, is_dir, is_symlink),
                Err(_) => metadata::MetadataSnapshot {
                    logical_size: None,
                    physical_size: None,
                    modified_at: None,
                    inode: None,
                    nlink: None,
                    tags: child.tags.clone(),
                },
            },
        };
        Some(JudgedChild {
            is_dir,
            is_symlink,
            stat,
        })
    }
}

/// A child a walk keeps, with what a listing shows for it.
pub(super) struct JudgedChild {
    pub(super) is_dir: bool,
    pub(super) is_symlink: bool,
    pub(super) stat: metadata::MetadataSnapshot,
}

/// How every guarded walk is run. `emitting`: somebody takes its entries as they're found.
pub(super) fn guarded_config(
    num_threads: usize,
    stall_timeout: Duration,
    emitting: bool,
    heartbeat: WalkHeartbeat,
    per_dir_delay: Option<Duration>,
) -> WalkConfig {
    // Watchdog ticks faster than the timeout (production 15s → 1s; a short test
    // timeout scales down, floored at 5ms).
    let watchdog_interval = (stall_timeout / 15).clamp(Duration::from_millis(5), WATCHDOG_INTERVAL);
    // A walk somebody is watching gives the watchdog a second duty: handing over
    // a partial batch of found entries that has waited long enough. So its tick
    // can't be slower than that wait, or a walk parked on one directory would sit
    // on rows it has already found (`live_emit.rs`).
    let watchdog_interval = if emitting {
        watchdog_interval.min(EMIT_INTERVAL)
    } else {
        watchdog_interval
    };
    WalkConfig {
        num_threads,
        stall_timeout,
        per_entry_allowance: DEFAULT_PER_ENTRY_ALLOWANCE,
        watchdog_interval,
        give_up_after: DEFAULT_GIVE_UP_AFTER,
        heartbeat: Some(heartbeat),
        per_dir_delay,
        threads: &WALK_THREADS,
    }
}

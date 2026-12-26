//! Which SMB shares GVFS has mounted: the `smb-share:…` folders under `/run/user/<uid>/gvfs`.
//!
//! ❗ `gvfsd-fuse` serves that folder, so reading it blocks for as long as that daemon is frozen.
//! [`read`] is the raw read, for a thread that may wait forever (the GVFS watch's own).
//! Everyone else asks [`is_mounted`] or [`mounted`], which give up after [`READ_LIMIT`], or
//! [`last_listed`], which reads nothing.

use std::collections::BTreeSet;
use std::io;
use std::sync::{Arc, Mutex, Weak, mpsc};
use std::time::Duration;

use cmdr_fs::log_private::LogPrivate;

use cmdr_fs::ignore_poison::IgnorePoison;

/// The target these lines have always had: filters and past reports know it.
const LOG_TARGET: &str = "cmdr_lib::volumes::platform::imp::gvfs_shares";

/// How long a read gets before its caller hears "couldn't tell". The names come from
/// `gvfsd-fuse`'s own memory (under a millisecond), so only a frozen daemon reaches it.
const READ_LIMIT: Duration = Duration::from_secs(1);

/// GVFS's folder for this account.
pub(crate) fn gvfs_dir() -> String {
    // SAFETY: `getuid` reads the process's real UID; always safe, no args or pointers.
    let uid = unsafe { libc::getuid() };
    format!("/run/user/{uid}/gvfs")
}

/// The paths of the SMB share folders `dir` lists. No folder at all is no shares (GVFS hasn't
/// started). `None` when it can't be read: unknown, ❌ never "every share unmounted".
///
/// ❗ Unbounded (see the module doc).
pub(crate) fn read(dir: &str) -> Option<BTreeSet<String>> {
    let listed = match cmdr_fs::dir_read::read_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Some(BTreeSet::new()),
        listed => listed.and_then(|entries| entries.collect::<io::Result<Vec<_>>>()),
    };
    match listed {
        Ok(entries) => Some(
            entries
                .iter()
                .filter(|entry| super::parse_gvfs_smb_dirname(&entry.file_name().to_string_lossy()).is_some())
                .map(|entry| entry.path().to_string_lossy().into_owned())
                .collect(),
        ),
        Err(e) => {
            log::debug!(target: LOG_TARGET, "Can't read {}: {e}", LogPrivate::dir_path(dir));
            None
        }
    }
}

/// The share folders the GVFS watch found at its last read.
static LAST_LISTED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// The share folders GVFS listed when its watch last read them, none before its first read. Never
/// blocks, so it's the answer for a caller that can't wait at all: startup, and a pane opening a
/// folder. It trails the truth by however long the watch takes to hear of a change.
pub(crate) fn last_listed() -> BTreeSet<String> {
    LAST_LISTED.lock_ignore_poison().clone()
}

/// Keeps what the watch just read for [`last_listed`].
pub(crate) fn note_listed(shares: &BTreeSet<String>) {
    LAST_LISTED.lock_ignore_poison().clone_from(shares);
}

/// Takes a share Cmdr itself unmounted out of [`last_listed`], ahead of the watch: whoever waited
/// for that unmount asks next whether the server still has a share mounted.
pub(crate) fn note_unmounted(share_root: &str) {
    LAST_LISTED.lock_ignore_poison().remove(share_root);
}

/// Whether GVFS still has the share at `share_root` mounted, by its folder being listed. `None`
/// when that couldn't be read in time, which is ❌ never "unmounted".
///
/// ❌ Never the mount table: one FUSE mount serves every share, so a share is never in it.
/// Blocks for up to [`READ_LIMIT`].
pub(crate) fn is_mounted(share_root: &str) -> Option<bool> {
    let (dir, _) = share_root.rsplit_once('/')?;
    Some(read_in_time(dir)?.contains(share_root))
}

/// The share folders GVFS lists now, or `None` when they couldn't be read in time. Blocks for up
/// to [`READ_LIMIT`].
pub(crate) fn mounted() -> Option<BTreeSet<String>> {
    read_in_time(&gvfs_dir())
}

fn read_in_time(dir: &str) -> Option<BTreeSet<String>> {
    static READS: BoundedReads = BoundedReads::new();
    let owned = dir.to_string();
    READS.run(READ_LIMIT, move || read(&owned)).flatten()
}

/// Runs reads its callers can walk away from.
///
/// While a read somebody gave up on is still stuck, the next one answers "couldn't tell" at once:
/// it would only get stuck too, costing its caller the wait and the process one more thread.
struct BoundedReads {
    /// Alive for as long as the last abandoned read's thread is.
    stuck: Mutex<Weak<()>>,
}

impl BoundedReads {
    const fn new() -> Self {
        Self {
            stuck: Mutex::new(Weak::new()),
        }
    }

    fn run<T: Send + 'static>(&self, limit: Duration, read: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        if self.stuck.lock_ignore_poison().upgrade().is_some() {
            return None;
        }
        let running = Arc::new(());
        let watched = Arc::downgrade(&running);
        let (answer, answered) = mpsc::channel();
        // ❗ A plain thread, ❌ never the blocking pool: a stuck read would hold one of its threads.
        let spawned = std::thread::Builder::new()
            .name("gvfs-read".to_string())
            .spawn(move || {
                let _running = running;
                // A closed receiver IS the caller having walked away.
                let _ = answer.send(read());
            });
        if let Err(e) = spawned {
            log::warn!(target: LOG_TARGET, "No thread was free to read the GVFS shares: {e}");
            return None;
        }
        match answered.recv_timeout(limit) {
            Ok(value) => Some(value),
            Err(_) => {
                log::warn!(target: LOG_TARGET, "GVFS didn't list its shares within {limit:?}, so whether one is mounted stays unknown");
                *self.stuck.lock_ignore_poison() = watched;
                None
            }
        }
    }
}

#[cfg(test)]
#[path = "gvfs_shares_test.rs"]
mod tests;

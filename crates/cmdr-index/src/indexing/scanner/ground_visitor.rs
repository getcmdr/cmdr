//! The guarded walker, reading ground for a caller instead of the index (`../ground_read/`).

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex};

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::log_private::LogPrivate;

use super::walker::{DirTask, DirVisitor, RawDirEntry, WalkReadError, default_reader, walk};
use super::{CoveredEntry, LOCAL_LIST_TIMEOUT, ScanRoot, WalkHeartbeat, WalkPolicy, guarded_config};
use crate::indexing::IndexPathSpace;
use crate::indexing::events::IndexEvent;
use crate::indexing::hold::{HoldKind, VolumeWork};
use crate::indexing::paths::app_text::{carried_path, native_text};
use crate::indexing::store::UnreadableCause;

/// Where a ground read puts what it finds. The walkers' side of it, so that neither knows who reads.
pub(in crate::indexing) trait GroundOutlet: Send + Sync {
    /// The whole listing of folder `dir`: each entry, and whether it repeats a hardlink. Answers the
    /// number of the first; the rest follow in order.
    fn listing(&self, dir: i64, entries: Vec<(CoveredEntry, bool)>) -> i64;
    /// Folders there's nothing from, by number and path, and why.
    fn unread(&self, folders: Vec<(i64, String, UnreadableCause)>);
    /// Time passes: hand over what has waited long enough.
    fn tick(&self);
}

/// What one root's reading came to.
pub(in crate::indexing) enum RootRead {
    /// Read to its end. Folders in it may still have been refused.
    Done,
    /// Somebody stopped the read.
    Stopped,
    /// The volume was there, and this root wouldn't open.
    Refused,
    /// The volume went away, so nothing after this root is worth asking for.
    VolumeGone,
}

/// Read `root`, which is `id` in `sink`, and everything in it. Blocks until the walk ends.
///
/// The same policy, device pin, and stall guard as a cover walk's (`ScanRoot::Virgin`): what a search
/// finds here has to be what an index of the ground would hold.
pub(in crate::indexing) fn read_ground(
    root: &Path,
    id: i64,
    space: &IndexPathSpace,
    work: &VolumeWork,
    sink: Arc<dyn GroundOutlet>,
    heartbeat: &WalkHeartbeat,
) -> RootRead {
    let visitor = Arc::new(GroundVisitor {
        policy: WalkPolicy::for_walk(ScanRoot::Virgin, space, root),
        inodes_trustworthy: space.inodes_trustworthy(),
        sink: Arc::clone(&sink),
        seen_inodes: Mutex::new(HashSet::new()),
        unread: Mutex::new(Vec::new()),
    });
    let root_task = DirTask {
        path: root.to_path_buf(),
        id,
    };
    let stats = walk(
        root_task,
        guarded_config(
            0,
            LOCAL_LIST_TIMEOUT,
            true,
            heartbeat.clone(),
            super::cover_walk_throttle(),
        ),
        default_reader(),
        Arc::clone(&visitor),
        work.child(HoldKind::WalkerWorker),
    );
    heartbeat.abandoned(stats.timed_out + stats.subtrees_abandoned);

    // Asked AFTER the walk: a drive that left makes every read fail, and those failures say nothing
    // about the folders.
    if !work.drive_is_listed() {
        return RootRead::VolumeGone;
    }
    sink.unread(std::mem::take(&mut visitor.unread.lock_ignore_poison()));
    if work.cancel.is_cancelled() {
        RootRead::Stopped
    } else {
        RootRead::Done
    }
}

struct GroundVisitor {
    policy: WalkPolicy,
    inodes_trustworthy: bool,
    sink: Arc<dyn GroundOutlet>,
    /// Inodes seen with more than one name, so a folder's size can count each once.
    seen_inodes: Mutex<HashSet<u64>>,
    /// Held to the end, since a drive that left takes its word back.
    unread: Mutex<Vec<(i64, String, UnreadableCause)>>,
}

impl GroundVisitor {
    fn could_not_read(&self, dir: &DirTask, cause: UnreadableCause) {
        self.unread
            .lock_ignore_poison()
            .push((dir.id, native_text(&dir.path).into_owned(), cause));
    }
}

impl DirVisitor for GroundVisitor {
    fn visit_dir(&self, dir: &DirTask, children: Vec<RawDirEntry>) -> Vec<DirTask> {
        let mut entries = Vec::with_capacity(children.len());
        // Each folder's place among `entries`, which gives its number once the listing has one.
        let mut subdirs = Vec::new();
        for child in children {
            let Some(judged) = self.policy.judge(&child) else {
                continue;
            };
            let stat = judged.stat;
            let is_file = !judged.is_dir && !judged.is_symlink;
            let repeats = is_file
                && self.inodes_trustworthy
                && stat.nlink.is_some_and(|links| links > 1)
                && !self.seen_inodes.lock_ignore_poison().insert(stat.inode.unwrap_or(0));
            if judged.is_dir {
                subdirs.push((entries.len() as i64, child.path.clone()));
            }
            entries.push((
                CoveredEntry {
                    path: carried_path(&native_text(&child.path)),
                    is_directory: judged.is_dir,
                    is_symlink: judged.is_symlink,
                    logical_size: stat.logical_size,
                    physical_size: stat.physical_size,
                    modified_at: stat.modified_at,
                },
                repeats,
            ));
        }
        let first = self.sink.listing(dir.id, entries);
        subdirs
            .into_iter()
            .map(|(at, path)| DirTask { path, id: first + at })
            .collect()
    }

    fn visit_read_error(&self, dir: &DirTask, err: &WalkReadError) {
        let cause = match err {
            // Deleted since the index listed it, or during this read: there's nothing in it to miss. ❌ Not
            // reported as listed either, since it may be back by the next search.
            WalkReadError::Io(e) if e.kind() == std::io::ErrorKind::NotFound => {
                log::debug!("Ground read: {} is gone", LogPrivate::dir_path(&dir.path));
                return;
            }
            WalkReadError::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                let cause = super::refusal::refusal_cause(&dir.path, e);
                if cause == UnreadableCause::Denied {
                    // The sidebar's "limited by macOS" mark, as an indexing walk raises it.
                    crate::indexing::host::events::current()
                        .emit(IndexEvent::PathAccessDenied { path: dir.path.clone() });
                }
                cause
            }
            WalkReadError::Io(_) | WalkReadError::TimedOut => UnreadableCause::Abandoned,
        };
        // A timeout already has the watchdog's line.
        if let WalkReadError::Io(e) = err {
            log::debug!("Ground read: skipping {}: {e}", LogPrivate::dir_path(&dir.path));
        }
        self.could_not_read(dir, cause);
    }

    fn visit_pruned(&self, dir: &DirTask) {
        self.could_not_read(dir, UnreadableCause::Abandoned);
    }

    fn on_watchdog_tick(&self) {
        self.sink.tick();
    }
}

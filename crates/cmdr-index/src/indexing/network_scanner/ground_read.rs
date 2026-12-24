//! Reading ground over the `Volume` trait for a caller instead of the index (`../ground_read/`).
//!
//! The cover walk's loop (`cover_scan.rs`) with nothing behind it to write to: the same listings, the
//! same pacing, the same rules for a share that goes away. ❌ It asks the index nothing either, so a
//! name the index holds is found again, and which half answers for it is the caller's to settle.

use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use cmdr_fs::app_path::{AppPathBuf, PathArithmetic as _};
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::Volume;
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use tokio_util::sync::CancellationToken;

use super::scan_pace::ScanPacer;
use super::{
    CONSECUTIVE_FAILURE_ABORT, VolumeScanError, WalkPath, descent_of, is_typed_disconnect, list_one_directory,
    volume_walks_into, walk_root,
};
use crate::indexing::paths::app_text;
use crate::indexing::scanner::{CoveredEntry, EMIT_INTERVAL, GroundOutlet, RootRead, WalkHeartbeat};
use crate::indexing::store::UnreadableCause;

/// Read `root`, which is `id` in `sink`, and everything in it.
///
/// An error is about the root alone, or, when it's a terminal disconnect, about the volume.
pub(in crate::indexing) async fn read_ground(
    volume: Arc<dyn Volume>,
    root: AppPathBuf,
    id: i64,
    sink: &dyn GroundOutlet,
    cancel: &CancellationToken,
    pacer: &ScanPacer,
    heartbeat: &WalkHeartbeat,
) -> Result<RootRead, VolumeScanError> {
    let mut unread = Unread::default();
    if root
        .file_name()
        .is_some_and(|name| !volume_walks_into(volume.as_ref(), &root, &name.wire(), false))
    {
        sink.unread(vec![(id, text_of(&root), UnreadableCause::Declined)]);
        return Ok(RootRead::Done);
    }

    let mut queue: VecDeque<(AppPathBuf, i64, WalkPath)> = VecDeque::new();
    queue.push_back((root.clone(), id, walk_root(volume.as_ref(), &root).await));
    let mut inflight = FuturesUnordered::new();
    let mut consecutive_failures: usize = 0;

    loop {
        if cancel.is_cancelled() {
            sink.unread(unread.settled());
            return Ok(RootRead::Stopped);
        }
        while inflight.len() < pacer.listing_budget() {
            let Some((dir, id, here)) = queue.pop_front() else {
                break;
            };
            heartbeat.entering_at(&dir);
            let volume = Arc::clone(&volume);
            let cancel = cancel.clone();
            inflight.push(async move {
                let listing = list_one_directory(volume, dir.clone(), cancel).await;
                ((dir, id, here), listing)
            });
        }
        // A slow listing mustn't hold back what the others found, nor the word to stop.
        let next = match tokio::time::timeout(EMIT_INTERVAL, inflight.next()).await {
            Ok(next) => next,
            Err(_) => {
                sink.tick();
                continue;
            }
        };
        let Some(((dir, dir_id, here), listing)) = next else {
            break;
        };

        let rows = match listing {
            Ok(rows) => rows,
            // What the read thinks it learned about single folders goes with the volume.
            Err(VolumeScanError::Volume(e)) if is_typed_disconnect(&e) => return Err(VolumeScanError::Volume(e)),
            Err(e) if dir == root => return Err(e),
            Err(e) => {
                consecutive_failures += 1;
                heartbeat.abandoned(1);
                unread
                    .unproven
                    .push((dir_id, text_of(&dir), UnreadableCause::Abandoned));
                log::debug!(
                    "network_scanner: skipping unlistable dir {} while reading ground (consecutive_failures={consecutive_failures}): {err}",
                    LogPrivate::dir_path(&dir),
                    err = LogError(&e),
                );
                if consecutive_failures >= CONSECUTIVE_FAILURE_ABORT {
                    return Err(VolumeScanError::ConsecutiveFailures {
                        count: consecutive_failures,
                        last: Box::new(e),
                    });
                }
                continue;
            }
        };
        consecutive_failures = 0;
        unread.share_answered();

        // Two objects of one name in one folder, which only MTP has, are one path: the first stands.
        let mut names = HashSet::with_capacity(rows.len());
        let mut entries = Vec::with_capacity(rows.len());
        let mut subdirs = Vec::new();
        for row in rows {
            if !names.insert(app_text::stored_name(&row.name).into_owned()) {
                continue;
            }
            if row.is_directory {
                subdirs.push((
                    entries.len() as i64,
                    text_of_wire(&row),
                    descent_of(volume.as_ref(), &here, &dir, &row),
                ));
            }
            let logical_size = if row.is_symlink { None } else { row.size };
            entries.push((
                CoveredEntry {
                    path: app_text::carried_path(&row.path.wire()),
                    is_directory: row.is_directory,
                    is_symlink: row.is_symlink,
                    logical_size,
                    physical_size: if row.is_symlink {
                        None
                    } else {
                        row.physical_size.or(row.size)
                    },
                    modified_at: row.modified_at,
                    tags: Vec::new(),
                },
                false,
            ));
        }
        let first = sink.listing(dir_id, entries);
        for (at, path, descent) in subdirs {
            match descent {
                Some((dir, here)) => queue.push_back((dir, first + at, here)),
                None => unread.declined.push((first + at, path, UnreadableCause::Declined)),
            }
        }
    }
    sink.unread(unread.settled());
    Ok(RootRead::Done)
}

fn text_of(path: &AppPathBuf) -> String {
    app_text::stored_text(path).into_owned()
}

fn text_of_wire(row: &cmdr_fs::entry::FileEntry) -> String {
    row.path.wire().into_owned()
}

/// Folders the read has nothing from.
///
/// A failed listing doesn't say whose failure it is: one folder's on a share that's fine, or the
/// share's own, going away one folder at a time. So it counts only once the share has answered again.
#[derive(Default)]
struct Unread {
    declined: Vec<(i64, String, UnreadableCause)>,
    abandoned: Vec<(i64, String, UnreadableCause)>,
    unproven: Vec<(i64, String, UnreadableCause)>,
}

impl Unread {
    fn share_answered(&mut self) {
        self.abandoned.append(&mut self.unproven);
    }

    fn settled(mut self) -> Vec<(i64, String, UnreadableCause)> {
        self.declined.append(&mut self.abandoned);
        self.declined
    }
}

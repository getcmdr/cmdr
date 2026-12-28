//! Originals that go a few at a time, so the round trips to a server overlap: a move's
//! (`transfer/volume/source_sweep.rs`) and a compress's (`delete/packed_sweep.rs`). How many go
//! together, what one file's turn can come to, and what a group's turns add up to.
//! `delete/DETAILS.md` § "Originals a compress packed".
//!
//! ❗ Each file goes right after its own answer ([`side_by_side`]), ❌ never once its whole group has
//! answered: a slow answer would age all the others, and a save in that time would be lost.

use std::future::Future;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::{Volume, VolumeError};
use futures_util::future::join_all;

/// The most files that go together on a server that takes requests side by side: enough to hide
/// the round trips, few enough that a Cancel waits for a handful of deletes.
const GOING_TOGETHER: usize = 16;

/// How many files of a folder go together: what the volume takes in one request, or at a time, and
/// one on a local disk. One on a phone over MTP too, which takes one request at a time.
pub(crate) fn going_together(volume: &dyn Volume) -> usize {
    if volume.supports_local_fs_access() || volume.stat_lists_the_parent() {
        return 1;
    }
    match volume.delete_batch_size() {
        Some(batch) => batch.get(),
        None => volume.max_concurrent_ops().clamp(1, GOING_TOGETHER),
    }
}

/// How one file's turn ended. `K`: why a file stays.
pub(crate) enum Turn<K> {
    Went,
    /// Something else had taken it already.
    WasGone,
    Stays(K),
    /// A Cancel or a Pause came before its delete was sent.
    Halted,
    /// The question or the delete failed. `sent`: the delete was out by then, so a dropped
    /// connection leaves open whether it went.
    Failed {
        error: VolumeError,
        sent: bool,
    },
}

impl<K> Turn<K> {
    pub(crate) fn not_sent(error: VolumeError) -> Self {
        Self::Failed { error, sent: false }
    }

    pub(crate) fn of_delete(answer: Result<(), VolumeError>) -> Self {
        match answer {
            Ok(()) => Self::Went,
            Err(VolumeError::NotFound(_)) => Self::WasGone,
            Err(error) => Self::Failed { error, sent: true },
        }
    }
}

/// One turn for each of `files`, in order, all under way together. `take` asks about one file and
/// deletes it on that answer.
pub(crate) async fn side_by_side<'f, K, F>(files: &'f [AppPathBuf], take: impl Fn(&'f AppPath) -> F) -> Vec<Turn<K>>
where
    F: Future<Output = Turn<K>>,
{
    join_all(files.iter().map(|file| take(file))).await
}

/// Why no further file goes for now.
pub(crate) enum Stop {
    Halted,
    /// The connection went, or the volume says the operation was cancelled.
    Lost(VolumeError),
}

/// What a group's turns came to, once each was counted.
pub(crate) struct GroupEnd<'f> {
    pub(crate) stop: Option<(&'f AppPathBuf, Stop)>,
    /// The files the volume wouldn't delete, or say anything about, in order.
    pub(crate) refused: Vec<(&'f AppPathBuf, VolumeError)>,
}

/// Hands each file's turn to `count`, and sorts out what they leave to do. ❗ All of them are counted
/// before anything ends the run. A halt is the reason that counts, then a dropped connection, which is
/// waited for: a refusal beside one says nothing yet.
pub(crate) fn settle_group<'f, K>(
    files: &'f [AppPathBuf],
    turns: Vec<Turn<K>>,
    mut count: impl FnMut(&'f AppPath, &Turn<K>),
) -> GroupEnd<'f> {
    let mut end = GroupEnd {
        stop: None,
        refused: Vec::new(),
    };
    for (file, turn) in files.iter().zip(turns) {
        count(file, &turn);
        match turn {
            Turn::Went | Turn::WasGone | Turn::Stays(_) => {}
            Turn::Halted => end.stop = Some((file, Stop::Halted)),
            Turn::Failed { error, .. } if matches!(error, VolumeError::Cancelled(_)) => {
                if !matches!(end.stop, Some((_, Stop::Halted))) {
                    end.stop = Some((file, Stop::Lost(error)));
                }
            }
            Turn::Failed { error, .. } if ends_the_sweep(&error) => {
                end.stop.get_or_insert((file, Stop::Lost(error)));
            }
            Turn::Failed { error, .. } => end.refused.push((file, error)),
        }
    }
    end
}

/// Whether a file that `volume` turned down in a group of `together` gets one more turn, by itself: a
/// server may refuse one only for being busy with the one beside it (WebDAV's `423` from a server that
/// locks as it deletes). A batch is one request, so nothing was beside it.
pub(crate) fn earns_a_turn_alone(volume: &dyn Volume, together: usize) -> bool {
    together > 1 && volume.delete_batch_size().is_none()
}

/// Whether `error` is about the connection or a Cancel, and so about no single file.
pub(crate) fn ends_the_sweep(error: &VolumeError) -> bool {
    error.transport_fault().is_some() || matches!(error, VolumeError::Cancelled(_))
}

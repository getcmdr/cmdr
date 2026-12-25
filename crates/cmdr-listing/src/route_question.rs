//! Which volume serves a pane's path, asked as part of the read.
//!
//! A path into an archive or a restic repo is confirmed on its parent first, and on a
//! server that stopped answering that question goes as quiet as the read would. So it
//! runs under the read's rules (`stall.rs`): it reports the stall, a cancel detaches it,
//! and it counts against a gate of the path's own, so trying again and again can't pile
//! questions up, and no other folder waits for them. `DETAILS.md` § "The route is asked as part of the read".

use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::{BackendKind, ResolvedVolume, VolumeError, VolumeId};
use futures_util::FutureExt;
use tokio_util::sync::CancellationToken;

use crate::host::{ListingVolumes, MountTable};
use crate::listing_id::ListingId;
use crate::rt::Runtime;
use crate::stall::{Silence, StallPolicy, StallWatch, is_transient, question_key_for};
use crate::stalled_on::{StalledOn, stalled_on};

/// How long a question nobody waits for any more may still run. Every backend's own
/// timeouts end one sooner; this is for one that has none, so a question can't hold its
/// place at the gate for good.
const ABANDONED_QUESTION_LIMIT: Duration = Duration::from_secs(120);

/// How many times a listing asks again after its volume answered but the route didn't.
const ASK_AGAIN: usize = 3;

/// Who's asking, and where to report.
pub(crate) struct RouteQuestion<'a> {
    pub(crate) runtime: &'a Runtime,
    pub(crate) volumes: &'a Arc<dyn ListingVolumes>,
    pub(crate) mounts: &'a Arc<dyn MountTable>,
    /// The question went `stall_after` without an answer, with what it waits on.
    pub(crate) on_stalled: &'a (dyn Fn(StalledOn) + Sync),
    pub(crate) listing_id: &'a ListingId,
    pub(crate) volume_id: &'a VolumeId,
    pub(crate) path: &'a AppPath,
    pub(crate) cancel: &'a CancellationToken,
}

/// Asks which volume serves the path, for as long as that takes. `None` once cancelled.
///
/// `silence` runs on through an answer that decided nothing (a share the system mounts
/// gives up after two seconds, `ResolvedVolume::unconfirmed`): nothing was heard from the
/// server, so the read that follows owes the pane only the rest of the wait.
///
/// ❌ Never drops a question that's under way: a phone's transaction abandoned mid-flight
/// wedges the phone.
pub(crate) async fn ask_until_answered(
    question: &RouteQuestion<'_>,
    silence: &mut Silence,
    watch: &StallWatch,
) -> Option<ResolvedVolume> {
    let parent = question.volumes.get(question.volume_id);
    let gate_key = question_key_for(question.volume_id, question.path);
    let slot = watch.reads.register(&gate_key);
    let read_id = slot.id();
    let may_drop = !parent
        .as_ref()
        .is_some_and(|parent| matches!(parent.backend_kind(), BackendKind::Mtp | BackendKind::Adb));
    let mut asked = {
        let volumes = Arc::clone(question.volumes);
        let (volume_id, path) = (question.volume_id.clone(), question.path.to_owned());
        let cancel = question.cancel.clone();
        Box::pin(async move {
            // The slot rides here, so it frees when the question ends, however long after
            // the listing gave up on it.
            let slot = slot;
            if !slot.admitted(&cancel).await {
                return None;
            }
            tokio::select! {
                biased;
                resolved = volumes.resolve(&volume_id, &path) => Some(resolved),
                () = abandoned(&cancel), if may_drop => None,
            }
        })
    };
    // Nearly every path routes nowhere, which takes no I/O and no task.
    let answered = match (&mut asked).now_or_never() {
        Some(answer) => answer,
        None => {
            let mut task = question.runtime.spawn(asked);
            let mut stall_at = Some(silence.stalls_at(&watch.policy));
            loop {
                tokio::select! {
                    biased;
                    () = question.cancel.cancelled() => return None,
                    // A question that panicked is one the plain volume answers for.
                    answer = &mut task => break answer.unwrap_or_else(|_| {
                        Some(ResolvedVolume::passthrough_at(question.volumes.get(question.volume_id), question.path))
                    }),
                    () = crate::stall::sleep_until_opt(stall_at), if stall_at.is_some() => {
                        stall_at = None;
                        watch.reads.set_hung(&gate_key, read_id, true);
                        if silence.stalled_on.is_some() {
                            continue;
                        }
                        log::warn!(
                            "listing {} on volume {} stalled: no answer about what serves it for {:?}, still waiting",
                            question.listing_id,
                            question.volume_id,
                            watch.policy.stall_after,
                        );
                        let on = match &parent {
                            Some(parent) => {
                                stalled_on(question.runtime, Arc::clone(question.mounts), parent, question.path).await
                            }
                            None => StalledOn::Unknown,
                        };
                        silence.stalled_on = Some(on);
                        (question.on_stalled)(on);
                    }
                }
            }
        }
    };
    let resolved = answered?;
    if resolved.unconfirmed.is_none() {
        silence.heard();
    }
    Some(resolved)
}

/// Resolves once the listing that asked has been gone for [`ABANDONED_QUESTION_LIMIT`].
async fn abandoned(cancel: &CancellationToken) {
    cancel.cancelled().await;
    crate::rt::time::sleep(ABANDONED_QUESTION_LIMIT).await;
}

/// When a listing asks the route again, because the read it made meanwhile proves nothing.
///
/// An undecided route sends the read to the drive, which knows no folder inside an archive:
/// once the server is back it refuses for good, and that would end on an error for an
/// archive that's fine. The refusal does say the volume answers, so the route is worth
/// asking again.
pub(crate) struct AskAgain {
    waits: std::vec::IntoIter<Duration>,
}

impl AskAgain {
    pub(crate) fn new(policy: &StallPolicy) -> Self {
        let mut wait = Duration::ZERO;
        let mut waits = Vec::with_capacity(ASK_AGAIN);
        for _ in 0..ASK_AGAIN {
            waits.push(wait);
            wait = (wait * 2).max(policy.first_backoff).min(policy.max_backoff);
        }
        Self {
            waits: waits.into_iter(),
        }
    }

    /// Waits until it's time to ask again after the read of `path` came to `error`, and
    /// says whether to: `false` when `error` is the answer, or `cancel` fired.
    pub(crate) async fn after(&mut self, error: &VolumeError, path: &AppPath, cancel: &CancellationToken) -> bool {
        if is_transient(error, path) {
            return false;
        }
        let Some(wait) = self.waits.next() else {
            return false;
        };
        tokio::select! {
            biased;
            () = cancel.cancelled() => false,
            () = crate::rt::time::sleep(wait) => true,
        }
    }
}

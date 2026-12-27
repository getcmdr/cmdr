//! How a failed transfer starts again: the queue window's Retry on a "Couldn't
//! finish" row.
//!
//! A background job has no dialog holding its birth context the way the
//! foreground error dialog does (`dialog-state.svelte.ts::retryPropsFrom`), and
//! the queue window is a separate webview that never saw how the job began. So
//! the BACKEND keeps the recipe: the start's own arguments, captured at the one
//! routing entry every cross-volume copy and move goes through
//! (`super::start_volume_copy` / `super::start_volume_move`) or by an extract's
//! own start (`../extract/start.rs`), held with the
//! operation by the manager (as a `manager::StartAgain`, so the manager never
//! reaches back into the routing it would re-enter), and carried onto its
//! retained failure.
//!
//! **A retry is a NEW operation**, with the same sources, destination, and
//! conflict policy, and five things reset, the same five the foreground's
//! `retryPropsFrom` resets (❗ keep the two in step):
//!
//! - **No preview**: the backend refuses a second claim on one preview, and the
//!   retry runs its own scan.
//! - **No pre-known conflicts**: the failed run may have landed files, so the
//!   old pre-flight's list is stale; the backend finds conflicts itself.
//! - **The initiator is the user**: the click is theirs, whoever started the
//!   original (an agent, a drag). ❗ What an agent started stays marked as such
//!   (`first_started_by_agent`): a Retry isn't the person's word for a delete.
//! - **No source binding**: the binding is a promise to whoever started the
//!   original (`source_binding.rs`), and the person clicking Retry is looking at
//!   the row, not at that promise.
//! - **No warning about lost data** (`warned_of_lost_streams`): the dialog that
//!   showed it is long gone, so a move keeps what the destination can't store.
//!
//! Everything else a start does, the retry does too, because it IS a start: it
//! queues behind a busy lane like any operation, and one that waited checks its
//! sources when admitted and asks "move the rest / cancel" about any that left
//! meanwhile (`../queued_sources.rs`). One admitted at once is a fresh start the
//! person just asked for, so a source gone by then fails it with its own typed
//! error, exactly as a new copy of that file would.

use cmdr_operation_log::types::OperationId;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use super::super::Operations;
use super::super::event_sinks::OperationEventSink;
use super::super::manager::StartAgain;
use super::super::types::{ExtractLanding, VolumeCopyConfig, WriteOperationError, WriteOperationStartResult};
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::{Presence, VolumeId};
use cmdr_operation_log::types::Initiator;

/// Which start a retry runs again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetryStart {
    Copy,
    Move,
    /// The one source is the archive file, ❌ never copied as a file: it's extracted again.
    Extract(ExtractLanding),
}

/// Everything a cross-volume copy or move needs to start again. See the module
/// docs for what carries over and what resets.
#[derive(Clone)]
pub(crate) struct RetryRecipe {
    pub start: RetryStart,
    pub events: Arc<dyn OperationEventSink>,
    pub source_volume_id: VolumeId,
    pub source_paths: Vec<AppPathBuf>,
    pub dest_volume_id: VolumeId,
    pub dest_path: String,
    pub config: VolumeCopyConfig,
    /// Who started the original.
    pub initiator: Initiator,
}

impl std::fmt::Debug for RetryRecipe {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RetryRecipe")
            .field("start", &self.start)
            .field("source_volume_id", &self.source_volume_id)
            .field("sources", &self.source_paths.len())
            .field("dest_volume_id", &self.dest_volume_id)
            .finish_non_exhaustive()
    }
}

impl RetryRecipe {
    /// The config the retry starts with: the original's, minus what a NEW
    /// operation can't inherit (module docs).
    fn retry_config(&self) -> VolumeCopyConfig {
        VolumeCopyConfig {
            preview_id: None,
            pre_known_conflicts: Vec::new(),
            warned_of_lost_streams: false,
            first_started_by_agent: self.config.first_started_by_agent || self.initiator != Initiator::User,
            ..self.config.clone()
        }
    }

    /// Starts the transfer again as a new operation, through the same routing
    /// the original took.
    async fn start_routed(&self, engine: &Operations) -> Result<WriteOperationStartResult, WriteOperationError> {
        let events = Arc::clone(&self.events);
        let config = self.retry_config();
        match self.start {
            RetryStart::Copy => {
                engine
                    .start_volume_copy(
                        events,
                        self.source_volume_id.clone(),
                        self.source_paths.clone(),
                        self.dest_volume_id.clone(),
                        self.dest_path.clone(),
                        config,
                        Initiator::User,
                        None,
                    )
                    .await
            }
            RetryStart::Extract(landing) => {
                let [archive] = self.source_paths.as_slice() else {
                    unreachable!("an extract names one archive");
                };
                engine
                    .start_extract(
                        events,
                        self.source_volume_id.clone(),
                        archive.clone(),
                        self.dest_volume_id.clone(),
                        self.dest_path.clone(),
                        landing,
                        config,
                        Initiator::User,
                    )
                    .await
            }
            RetryStart::Move => {
                // A move that failed part way already moved some sources: re-sending them
                // would fail the retry on the first one, so only what's still there goes.
                let sources = self.sources_still_there(engine).await?;
                engine
                    .start_volume_move(
                        events,
                        self.source_volume_id.clone(),
                        sources,
                        self.dest_volume_id.clone(),
                        self.dest_path.clone(),
                        config,
                        Initiator::User,
                        None,
                    )
                    .await
            }
        }
    }

    /// The recipe's sources the source volume still has. Only ever shortens the list, so it
    /// can't lose anything; when none is left the retry refuses typed, naming the first.
    async fn sources_still_there(&self, engine: &Operations) -> Result<Vec<AppPathBuf>, WriteOperationError> {
        let Some(volume) = engine.host().volumes().get(&self.source_volume_id) else {
            // The route says what's wrong with the volume.
            return Ok(self.source_paths.clone());
        };
        let mut left = Vec::with_capacity(self.source_paths.len());
        for source in &self.source_paths {
            // Dropped only when the volume SAYS it's gone: a refusal or a dropped session is
            // `Unknown`, and the retry keeps that source for its own start to answer.
            if volume.presence(source).await != Presence::Absent {
                left.push(source.clone());
            }
        }
        match (left.is_empty(), self.source_paths.first()) {
            (true, Some(first)) => Err(WriteOperationError::SourceNotFound {
                path: crate::transfer::volume::failed_path_text(first),
            }),
            _ => Ok(left),
        }
    }
}

/// Hands `recipe` to `engine`'s manager as `operation_id`'s way to start again.
pub(crate) fn attach(engine: &Operations, operation_id: &OperationId, recipe: RetryRecipe) {
    engine.manager().attach_retry(operation_id, Arc::new(recipe));
}

impl StartAgain for RetryRecipe {
    fn start_again<'a>(
        &'a self,
        engine: &'a Operations,
    ) -> Pin<Box<dyn Future<Output = Result<WriteOperationStartResult, WriteOperationError>> + Send + 'a>> {
        Box::pin(self.start_routed(engine))
    }
}

#[cfg(test)]
mod tests {
    use cmdr_fs::app_path;
    use cmdr_fs::testing::test_volume_id;
    use cmdr_fs::volume::root_volume_id;

    use super::*;
    use crate::event_sinks::CollectorEventSink;

    /// The reset rule, pinned: a retry never claims the old preview (the
    /// backend refuses a second claim) or trusts the old conflict list (the
    /// failed run may have landed files), and keeps everything else.
    #[test]
    fn a_retry_starts_fresh_but_keeps_what_the_person_chose() {
        let original = VolumeCopyConfig {
            preview_id: Some("preview-1".into()),
            pre_known_conflicts: vec!["a.txt".into()],
            leaves: crate::types::TransferLeaves::single("renamed.txt"),
            conflict_resolution: crate::types::ConflictResolution::Skip,
            warned_of_lost_streams: true,
            ..VolumeCopyConfig::default()
        };
        let recipe = RetryRecipe {
            start: RetryStart::Copy,
            events: Arc::new(CollectorEventSink::new()),
            source_volume_id: root_volume_id(),
            source_paths: vec![app_path!("/a.txt").to_owned()],
            dest_volume_id: test_volume_id("smb-nas"),
            dest_path: "/share".into(),
            config: original,
            initiator: Initiator::User,
        };

        let retry = recipe.retry_config();

        assert_eq!(retry.preview_id, None);
        assert!(retry.pre_known_conflicts.is_empty());
        assert!(!retry.warned_of_lost_streams, "no warning is on screen at a Retry");
        assert_eq!(retry.leaves, crate::types::TransferLeaves::single("renamed.txt"));
        assert_eq!(retry.conflict_resolution, crate::types::ConflictResolution::Skip);
        assert!(!retry.first_started_by_agent, "the person's own");

        let of_an_agents = RetryRecipe {
            initiator: Initiator::Agent,
            ..recipe.clone()
        };
        assert!(of_an_agents.retry_config().first_started_by_agent);
        let of_that_retry = RetryRecipe {
            config: of_an_agents.retry_config(),
            ..recipe
        };
        assert!(
            of_that_retry.retry_config().first_started_by_agent,
            "a second Retry too"
        );
    }

    /// A retry names each item exactly as the first run did.
    #[test]
    fn a_retry_keeps_the_name_of_each_item() {
        let leaves = crate::types::TransferLeaves::per_source([
            (crate::testing::app_path_buf("/a.pdf"), "alpha.pdf".to_string()),
            (crate::testing::app_path_buf("/b.pdf"), "beta.pdf".to_string()),
        ]);
        let recipe = RetryRecipe {
            start: RetryStart::Move,
            events: Arc::new(CollectorEventSink::new()),
            source_volume_id: root_volume_id(),
            source_paths: vec![
                app_path!("/a.pdf").to_owned(),
                app_path!("/b.pdf").to_owned(),
                app_path!("/c.pdf").to_owned(),
            ],
            dest_volume_id: root_volume_id(),
            dest_path: "/filed".into(),
            config: VolumeCopyConfig {
                leaves: leaves.clone(),
                ..VolumeCopyConfig::default()
            },
            initiator: Initiator::User,
        };

        assert_eq!(recipe.retry_config().leaves, leaves);
    }
}

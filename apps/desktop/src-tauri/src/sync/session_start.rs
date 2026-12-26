//! The review and the start of a session: each side's facts and the plan's
//! guards read now, the start held to the review the frontend showed, and the
//! hand-off of the bound plan to the write engine. `DETAILS.md` § "The review".

use cmdr_fs::volume::VolumeId;
use std::sync::Arc;

use cmdr_operations::{OperationEventSink, Operations, SyncRun};
use cmdr_sync::guards::{GuardLimits, check};
use cmdr_sync::plan::summarize;

use super::super::error::SyncError;
use super::super::facts::side_facts;
use super::super::steps::{bind_sources, draft, set_aside_folder, set_aside_stamp};
use super::super::wire::{SyncDeleteRoutes, SyncReview, SyncStartedAnswer};
use super::{Session, SyncSessions};
use crate::ignore_poison::IgnorePoison;
use crate::settings::SyncSettings;

impl SyncSessions {
    /// What a run would do and what the guards say, with each side's facts read now
    /// and the settings as given. The answer is what the frontend shows: a start
    /// holds the run to it.
    pub(crate) async fn review(&self, id: &str, settings: SyncSettings) -> Result<SyncReview, SyncError> {
        let session = self.get(id)?;
        let review = read_review(&session, settings).await?;
        session.state.lock_ignore_poison().shown_review = Some(review.clone());
        Ok(review)
    }

    /// Hands the reviewed plan to the write engine as one Sync operation. Refuses
    /// while the guards do; copies whose source changed since the comparison are
    /// left out (counted in the answer). `accept_hidden_links`: the person chose to go on where
    /// nobody can tell a share's links from its folders (`SyncRun::accept_hidden_links`).
    #[allow(
        clippy::too_many_arguments,
        reason = "the session's start and what the command read for it, each from its own place"
    )]
    pub(crate) async fn start(
        &self,
        id: &str,
        settings: SyncSettings,
        engine: &Operations,
        events: Arc<dyn OperationEventSink>,
        progress_interval_ms: u64,
        accept_hidden_links: bool,
    ) -> Result<SyncStartedAnswer, SyncError> {
        let session = self.get(id)?;
        // The facts and settings again, now: a route, a writable side, or a trash
        // that changed since the review the person saw changes what the run does,
        // so it shows them the new one instead of starting.
        let review = read_review(&session, settings).await?;
        {
            let mut state = session.state.lock_ignore_poison();
            if state.shown_review.as_ref() != Some(&review) {
                state.shown_review = Some(review.clone());
                return Err(SyncError::ReviewChanged {
                    review: Box::new(review),
                });
            }
        }
        if !review.guards.refusals.is_empty() {
            return Err(SyncError::GuardRefused {
                refusals: review.guards.refusals,
            });
        }
        let (drafts, left, right, initiator) = {
            let state = session.state.lock_ignore_poison();
            let c = state.compared.as_ref().ok_or(SyncError::NotReady)?;
            (
                draft(&c.pairs, &c.left, &c.right, state.mode),
                state.left.clone(),
                state.right.clone(),
                state.credited(),
            )
        };
        if drafts.outside_mode > 0 {
            return Err(SyncError::GuardRefused {
                refusals: vec![cmdr_sync::guards::GuardRefusal::ActionOutsideMode {
                    count: u64::from(drafts.outside_mode),
                }],
            });
        }
        if drafts.is_empty() {
            return Err(SyncError::NothingToDo);
        }
        let held_back = drafts.held_back;
        let (cancel, seq) = session.begin_job()?;
        let aside = set_aside_folder(&set_aside_stamp(
            jiff::Timestamp::now(),
            cmdr_fs::timestamps::local_offset_now(),
        ));
        let bound = bind_sources(drafts, &left, &right, review.deletes, &aside, &self.runtime, &cancel).await;
        let Some((steps, changed_since_comparison)) = bound else {
            session.end_job(seq, Err(SyncError::Cancelled));
            return Err(SyncError::Cancelled);
        };
        session.end_job(seq, Ok(()));
        if steps.is_empty() {
            return Err(SyncError::NothingToDo);
        }
        let run = SyncRun {
            left_volume_id: VolumeId::from_wire(left.volume_id.clone()),
            left_root: left.root.clone(),
            right_volume_id: VolumeId::from_wire(right.volume_id.clone()),
            right_root: right.root.clone(),
            steps,
            progress_interval_ms,
            // Refuse: a run that wouldn't fit stops before writing. (The engine's
            // `SpaceShortfall` isn't on its public list yet, so a "copy anyway" can't
            // be passed in.)
            space_shortfall: Default::default(),
            accept_hidden_links,
        };
        let started = engine
            .start_sync(events, run, initiator)
            .await
            .map_err(|error| SyncError::CouldntStart { error })?;
        Ok(SyncStartedAnswer {
            operation_id: started.operation_id.to_string(),
            part_operation_ids: started.part_operation_ids.iter().map(ToString::to_string).collect(),
            changed_since_comparison,
            held_back,
        })
    }
}

/// A review read now: each side's facts (whether it takes writes, where its deletes
/// go, the route, and whether the roots overlap) and the plan's summary and guards.
async fn read_review(session: &Session, settings: SyncSettings) -> Result<SyncReview, SyncError> {
    let (left, right) = {
        let state = session.state.lock_ignore_poison();
        (state.left.clone(), state.right.clone())
    };
    let (left_facts, left_via) = side_facts(&left, &right, settings.no_trash_target).await;
    let (right_facts, right_via) = side_facts(&right, &left, settings.no_trash_target).await;
    let limits = GuardLimits {
        max_removal_percent: settings.max_removal_percent,
    };
    session.with_compared(|c, mode| {
        Ok(SyncReview {
            summary: summarize(&c.pairs, &c.left, &c.right, left_facts.has_trash, right_facts.has_trash),
            guards: check(&c.pairs, &c.left, &c.right, mode, left_facts, right_facts, limits),
            deletes: SyncDeleteRoutes {
                left: left_via,
                right: right_via,
            },
        })
    })
}

//! The review and the start of a session: each side's facts and the plan's
//! guards read now, the start held to the review the frontend showed, and the
//! hand-off of the bound plan to the write engine. `DETAILS.md` § "The review".

use std::sync::Arc;

use cmdr_operations::{OperationEventSink, Operations, SyncRun};
use cmdr_sync::guards::{GuardLimits, GuardRefusal, SideFacts, check};
use cmdr_sync::plan::summarize;

use super::super::error::SyncError;
use super::super::facts::side_facts;
use super::super::steps::{Drafts, bind_sources, draft, set_aside_folder, set_aside_stamp};
use super::super::wire::{SyncDeleteRoutes, SyncDeleteVia, SyncReview, SyncStartedAnswer};
use super::{Session, State, SyncSessions};
use crate::ignore_poison::IgnorePoison;
use crate::settings::SyncSettings;

/// Whether the person's word for a plan's removals answers all of `refusals`. Exhaustive,
/// so a new refusal is decided here; every one but the limit stands whatever anybody says.
fn only_the_removal_limit(refusals: &[GuardRefusal]) -> bool {
    refusals.iter().all(|refusal| match refusal {
        GuardRefusal::TooManyRemovals { .. } => true,
        GuardRefusal::EmptySideWouldMirror { .. }
        | GuardRefusal::ReadOnlyTarget { .. }
        | GuardRefusal::RootsOverlap
        | GuardRefusal::ActionOutsideMode { .. }
        | GuardRefusal::RootInsideRoute { .. } => false,
    })
}

/// What the person agreed to for this one start, each a question the dialog asked them.
/// The session never keeps it: the next start needs it again.
// DEFAULT-OK: nothing agreed to, which every refusal stands against.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct StartConsent {
    /// Go on where nobody can tell a share's links from its folders
    /// (`SyncRun::accept_hidden_links`).
    pub hidden_links: bool,
    /// The plan (`SyncReview::plan_revision`) whose removals past the limit they
    /// accepted. It answers `TooManyRemovals` of that one plan, ❌ never another plan and
    /// never another refusal.
    pub removals_of_plan: Option<u64>,
}

impl SyncSessions {
    /// What a run would do and what the guards say, with each side's facts read now
    /// and the settings as given. The answer is what the frontend shows: a start
    /// holds the run to it.
    pub(crate) async fn review(&self, id: &str, settings: SyncSettings) -> Result<SyncReview, SyncError> {
        let session = self.get(id)?;
        let facts = read_facts(&session, settings).await;
        let mut state = session.state.lock_ignore_poison();
        let review = state.review(&facts, settings)?;
        state.shown_review = Some(review.clone());
        Ok(review)
    }

    /// Hands the reviewed plan to the write engine as one Sync operation. Refuses
    /// while the guards do, bar a removal limit the person's word lifts for this very
    /// plan; copies whose source changed since the comparison are
    /// left out (counted in the answer). `consent` is what the person agreed to for this
    /// start alone.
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
        consent: StartConsent,
    ) -> Result<SyncStartedAnswer, SyncError> {
        let session = self.get(id)?;
        // The facts and settings again, now: a route, a writable side, or a trash
        // that changed since the review the person saw changes what the run does,
        // so it shows them the new one instead of starting.
        let facts = read_facts(&session, settings).await;
        // ❗ One lock from the plan's review to its drafts, ❌ no `await` and no second lock in
        // between: whatever changes the plan (a pick, a re-plan, a job landing) comes before both,
        // and the review is another one, or after, and changes nothing that runs.
        let (drafts, deletes, left, right, initiator) = {
            let mut state = session.state.lock_ignore_poison();
            let review = state.review(&facts, settings)?;
            let drafts = state.approved(&review, consent)?;
            (
                drafts,
                review.deletes,
                state.left.clone(),
                state.right.clone(),
                state.credited(),
            )
        };
        if drafts.outside_mode > 0 {
            return Err(SyncError::GuardRefused {
                refusals: vec![GuardRefusal::ActionOutsideMode {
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
        let bound = bind_sources(drafts, &left, &right, deletes, &aside, &self.runtime, &cancel).await;
        let Some((steps, changed_since_comparison)) = bound else {
            session.end_job(seq, Err(SyncError::Cancelled));
            return Err(SyncError::Cancelled);
        };
        session.end_job(seq, Ok(()));
        if steps.is_empty() {
            return Err(SyncError::NothingToDo);
        }
        let run = SyncRun {
            left_volume_id: left.volume_id.clone(),
            left_root: left.root.clone(),
            right_volume_id: right.volume_id.clone(),
            right_root: right.root.clone(),
            steps,
            progress_interval_ms,
            // Refuse: a run that wouldn't fit stops before writing. (The engine's
            // `SpaceShortfall` isn't on its public list yet, so a "copy anyway" can't
            // be passed in.)
            space_shortfall: Default::default(),
            accept_hidden_links: consent.hidden_links,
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

/// Each side's facts and how its deletes go.
struct Facts {
    left: (SideFacts, SyncDeleteVia),
    right: (SideFacts, SyncDeleteVia),
}

/// Each side's facts, read now: whether it takes writes, where its deletes go, the
/// route, and whether the roots overlap.
async fn read_facts(session: &Session, settings: SyncSettings) -> Facts {
    let (left, right) = {
        let state = session.state.lock_ignore_poison();
        (state.left.clone(), state.right.clone())
    };
    Facts {
        left: side_facts(&left, &right, settings.no_trash_target).await,
        right: side_facts(&right, &left, settings.no_trash_target).await,
    }
}

impl State {
    /// The review of the plan as it stands: its summary and what the guards say.
    fn review(&self, facts: &Facts, settings: SyncSettings) -> Result<SyncReview, SyncError> {
        let (left_facts, left_via) = facts.left;
        let (right_facts, right_via) = facts.right;
        let limits = GuardLimits {
            max_removal_percent: settings.max_removal_percent,
        };
        let c = self.compared.as_ref().ok_or(SyncError::NotReady)?;
        Ok(SyncReview {
            summary: summarize(&c.pairs, &c.left, &c.right, left_facts.has_trash, right_facts.has_trash),
            guards: check(&c.pairs, &c.left, &c.right, self.mode, left_facts, right_facts, limits),
            deletes: SyncDeleteRoutes {
                left: left_via,
                right: right_via,
            },
            plan_revision: self.plan_revision,
        })
    }

    /// The plan's drafts, when the person saw `review` of it and nothing they didn't answer stops
    /// it. Else why not: another review than the one shown (which this one now is), a word given for
    /// another plan, or a refusal.
    fn approved(&mut self, review: &SyncReview, consent: StartConsent) -> Result<Drafts, SyncError> {
        // The plan's revision counts, though the two may read the same: other files go.
        let shown = self.shown_review.as_ref() == Some(review);
        let word = consent.removals_of_plan;
        if !shown || word.is_some_and(|accepted| accepted != review.plan_revision) {
            self.shown_review = Some(review.clone());
            return Err(SyncError::ReviewChanged {
                review: Box::new(review.clone()),
            });
        }
        let refusals = &review.guards.refusals;
        if !refusals.is_empty() && !(word.is_some() && only_the_removal_limit(refusals)) {
            return Err(SyncError::GuardRefused {
                refusals: refusals.clone(),
            });
        }
        let c = self.compared.as_ref().ok_or(SyncError::NotReady)?;
        Ok(draft(&c.pairs, &c.left, &c.right, self.mode))
    }
}

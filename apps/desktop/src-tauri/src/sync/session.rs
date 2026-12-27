//! The dialog's sessions: each holds both sides, the trees, the pair rows, the
//! mode and options, the grid's state, and the one long job running on it (a walk,
//! a re-classify, the content pass, or a run's source check).
//!
//! - **One job at a time**, and Cancel reaches it ([`SyncSessions::cancel`]). A job
//!   works outside the session's lock and swaps its answer in at the end, so the
//!   grid stays readable meanwhile, and a cancelled re-walk leaves the comparison
//!   that was there. The mode and options a job compares with are committed only
//!   when it lands.
//! - **The work runs in its own task on the host's runtime**, never in the command's
//!   future, so no read is dropped mid-flight; commands await the job's readiness.
//! - **At most `max_sessions`**: opening one more closes the oldest (its job
//!   cancelled). `close` and the main window's close end them too.
//!
//! Why: `DETAILS.md` § "Sessions".

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::rt::Runtime;
use cmdr_sync::classify::{apply_content, classify};
use cmdr_sync::content::{ContentEvent, ContentPair, compare_contents};
use cmdr_sync::model::{CompareOptions, NodeId, PlanAction, SyncMode, SyncPairs, SyncSide, SyncTree, Verdict};
use cmdr_sync::plan::{plan, replan_keeping_changes};
use cmdr_sync::presets::SyncLocation;
use cmdr_sync::view::{SyncShowFilters, SyncView};
use cmdr_sync::walk::WalkProgress;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::error::SyncError;
use super::facts::{Side, roots_overlap};
use super::steps::{is_reserved, joined, reserve_set_aside};
use super::walk::walk_trees;
use super::wire::{
    SyncContentProgress, SyncEvent, SyncReady, SyncReview, SyncRowsPage, SyncViewChanged, SyncWalkProgress,
};
use crate::ignore_poison::IgnorePoison;
use crate::settings::SyncSettings;
use cmdr_sync::model::rel_path;
pub(crate) use provenance::{NamedKeys, Proposal};

const LOG_TARGET: &str = "sync::session";

/// The most sessions the app keeps. The dialog is modal, so one is the norm; a few
/// cover a dialog reopened while the last one's close is still on its way.
pub(crate) const MAX_SESSIONS: usize = 4;

/// The most rows one window answers.
pub(crate) const MAX_WINDOW: u32 = 500;

/// The least time between two content-progress events (and grid refreshes).
const CONTENT_PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

/// Where a session's events go: the app's sends Tauri events, a test's collects.
pub(crate) type Emit = Arc<dyn Fn(SyncEvent) + Send + Sync>;

/// The trees, the rows, and the grid of one comparison.
struct Compared {
    left: Arc<SyncTree>,
    right: Arc<SyncTree>,
    pairs: SyncPairs,
    view: SyncView,
}

impl Compared {
    /// Classifies, plans, and lays out the grid: CPU work, run off the async workers.
    fn build(
        left: Arc<SyncTree>,
        right: Arc<SyncTree>,
        options: &CompareOptions,
        mode: SyncMode,
        filters: SyncShowFilters,
    ) -> Self {
        let mut pairs = classify(&left, &right, options);
        plan(&mut pairs, mode);
        reserve_set_aside(&mut pairs, &left, &right);
        let view = SyncView::new(&pairs, &left, &right, filters);
        Self {
            left,
            right,
            pairs,
            view,
        }
    }

    fn total_rows(&self) -> u32 {
        u32::try_from(self.view.visible_count()).unwrap_or(u32::MAX)
    }

    fn view_changed(&self) -> SyncViewChanged {
        SyncViewChanged {
            total_rows: self.total_rows(),
            counts: self.view.counts(),
        }
    }
}

/// Where a session's jobs stand: the latest one's number, whether it runs, and
/// how it ended. A caller waits for ITS job's number, so an earlier job's
/// Cancel never answers a later call.
#[derive(Debug, Clone)]
struct Readiness {
    seq: u64,
    working: bool,
    outcome: Result<(), SyncError>,
}

struct State {
    left: Side,
    right: Side,
    mode: SyncMode,
    options: CompareOptions,
    filters: SyncShowFilters,
    compared: Option<Compared>,
    /// The comparison's generation: bumped whenever its rows are rebuilt or
    /// re-planned (a re-walk, a re-classify, a mode change). Every row-taking
    /// command names the generation its row ids came from, and a stale one is
    /// refused (`SyncError::StaleRows`), ❌ never read against the new rows.
    generation: u32,
    /// Which plan the rows hold ([`State::new_plan`]). New whenever anything a
    /// person could have reviewed moves: a pick or a reset, a re-plan, a re-walk, a
    /// re-classify, a pair the content pass settled, the show filters. Finer than
    /// `generation`, which only says whether row ids still name the same rows.
    plan_revision: u64,
    /// Where the next revision comes from: the store's one counter.
    revisions: PlanRevisions,
    /// The last review the session answered (what the frontend shows). A start
    /// that reads a different one refuses with the new one
    /// (`SyncError::ReviewChanged`), so a person never starts a run they didn't see.
    shown_review: Option<SyncReview>,
    /// The running job's Cancel; `None` when idle.
    job: Option<CancellationToken>,
    /// Whose dialog this is, for crediting the run (`State::credited`).
    provenance: provenance::Provenance,
}

/// Hands out plan revisions, each one new. One counter for the store's every session, so
/// a revision accepted in one never names a plan in another (swapping sides opens a new
/// session).
#[derive(Clone, Default)]
struct PlanRevisions(Arc<AtomicU64>);

impl PlanRevisions {
    fn next(&self) -> u64 {
        self.0.fetch_add(1, Ordering::Relaxed) + 1
    }
}

impl State {
    /// The plan is another one from here on: whatever a person accepted was for the last.
    fn new_plan(&mut self) {
        self.plan_revision = self.revisions.next();
    }
}

/// One dialog's comparison.
pub(crate) struct Session {
    id: String,
    emit: Emit,
    state: Mutex<State>,
    ready: watch::Sender<Readiness>,
}

impl Session {
    /// Marks a job running, refusing when one already is. Answers its Cancel and
    /// its number.
    fn begin_job(&self) -> Result<(CancellationToken, u64), SyncError> {
        let mut state = self.state.lock_ignore_poison();
        if state.job.is_some() {
            return Err(SyncError::Busy);
        }
        let token = CancellationToken::new();
        state.job = Some(token.clone());
        let mut seq = 0;
        self.ready.send_modify(|r| {
            r.seq += 1;
            r.working = true;
            seq = r.seq;
        });
        Ok((token, seq))
    }

    fn end_job(&self, seq: u64, outcome: Result<(), SyncError>) {
        if let Err(e) = &outcome {
            log::debug!(target: LOG_TARGET, "sync session job {seq} ended without an answer: {e}");
        }
        self.state.lock_ignore_poison().job = None;
        self.ready.send_modify(|r| {
            if r.seq == seq {
                r.working = false;
                r.outcome = outcome;
            }
        });
    }

    /// Waits for job `seq` to end and answers how it did.
    async fn wait_job(&self, seq: u64) -> Result<(), SyncError> {
        let mut ready = self.ready.subscribe();
        let settled = ready
            .wait_for(|r| r.seq > seq || !r.working)
            .await
            .map(|r| r.clone())
            .map_err(|_| SyncError::SessionNotFound)?;
        if settled.seq == seq { settled.outcome } else { Ok(()) }
    }

    /// Runs `f` on the comparison when `generation` is still its generation:
    /// `StaleRows` when it isn't, `NotReady` without one.
    fn with_rows_of<T>(
        &self,
        generation: u32,
        f: impl FnOnce(&mut Compared, SyncMode) -> Result<T, SyncError>,
    ) -> Result<T, SyncError> {
        let mut state = self.state.lock_ignore_poison();
        if state.compared.is_some() && state.generation != generation {
            return Err(SyncError::StaleRows);
        }
        let mode = state.mode;
        let compared = state.compared.as_mut().ok_or(SyncError::NotReady)?;
        f(compared, mode)
    }

    /// The comparison's generation.
    fn generation(&self) -> u32 {
        self.state.lock_ignore_poison().generation
    }

    /// Runs `f` on the comparison, or answers `NotReady` without one.
    fn with_compared<T>(
        &self,
        f: impl FnOnce(&mut Compared, SyncMode) -> Result<T, SyncError>,
    ) -> Result<T, SyncError> {
        let mut state = self.state.lock_ignore_poison();
        let mode = state.mode;
        let compared = state.compared.as_mut().ok_or(SyncError::NotReady)?;
        f(compared, mode)
    }
}

/// The app's sessions, oldest first.
pub(crate) struct SyncSessions {
    runtime: Runtime,
    max_sessions: usize,
    sessions: Mutex<Vec<Arc<Session>>>,
    revisions: PlanRevisions,
    /// What proposers asked for, which a dialog's sessions point at.
    proposals: provenance::Proposals,
}

impl SyncSessions {
    /// The runtime jobs run on, for a one-shot comparison that keeps no session (`oneshot.rs`).
    pub(crate) fn runtime(&self) -> &Runtime {
        &self.runtime
    }

    pub(crate) fn new(runtime: Runtime, max_sessions: usize) -> Self {
        Self {
            runtime,
            max_sessions: max_sessions.max(1),
            sessions: Mutex::new(Vec::new()),
            revisions: PlanRevisions::default(),
            proposals: provenance::Proposals::default(),
        }
    }

    fn get(&self, id: &str) -> Result<Arc<Session>, SyncError> {
        self.sessions
            .lock_ignore_poison()
            .iter()
            .find(|s| s.id == id)
            .cloned()
            .ok_or(SyncError::SessionNotFound)
    }

    /// Opens a session over `left` and `right` and starts its walk. Answers its id
    /// at once; [`Self::wait_ready`] hears how the walk ended.
    pub(crate) fn open(
        &self,
        left: Side,
        right: Side,
        mode: SyncMode,
        options: CompareOptions,
        proposal: Option<&str>,
        emit: Emit,
    ) -> String {
        let id = uuid::Uuid::new_v4().to_string();
        let (ready, _) = watch::channel(Readiness {
            seq: 0,
            working: false,
            outcome: Err(SyncError::NotReady),
        });
        let provenance = self.provenance_of(proposal, &options);
        let session = Arc::new(Session {
            id: id.clone(),
            emit,
            state: Mutex::new(State {
                provenance,
                left,
                right,
                mode,
                options: options.clone(),
                filters: SyncShowFilters::default(),
                compared: None,
                generation: 0,
                plan_revision: self.revisions.next(),
                revisions: self.revisions.clone(),
                shown_review: None,
                job: None,
            }),
            ready,
        });
        let evicted: Vec<Arc<Session>> = {
            let mut sessions = self.sessions.lock_ignore_poison();
            sessions.push(Arc::clone(&session));
            let over = sessions.len().saturating_sub(self.max_sessions);
            sessions.drain(..over).collect()
        };
        for old in evicted {
            log::debug!(target: LOG_TARGET, "closing sync session {} to make room", old.id);
            cancel_job(&old);
        }
        if let Ok((cancel, seq)) = session.begin_job() {
            self.spawn_walk(session, mode, options, cancel, seq);
        }
        id
    }

    /// Waits for the running job, if any, then answers the comparison: the grid's
    /// size and counts and the plan's review. Without a comparison (the first walk
    /// was cancelled or refused) it answers why.
    pub(crate) async fn wait_ready(&self, id: &str, settings: SyncSettings) -> Result<SyncReady, SyncError> {
        let session = self.get(id)?;
        let mut ready = session.ready.subscribe();
        let settled = ready
            .wait_for(|r| !r.working)
            .await
            .map(|r| r.clone())
            .map_err(|_| SyncError::SessionNotFound)?;
        if session.state.lock_ignore_poison().compared.is_none() {
            return Err(settled.outcome.err().unwrap_or(SyncError::NotReady));
        }
        self.answer(&session, id, settings).await
    }

    /// The comparison's answer: the grid's size and counts and the plan's review.
    async fn answer(&self, session: &Session, id: &str, settings: SyncSettings) -> Result<SyncReady, SyncError> {
        let review = self.review(id, settings).await?;
        let generation = session.generation();
        session.with_compared(|compared, _| {
            Ok(SyncReady {
                generation,
                total_rows: compared.total_rows(),
                counts: compared.view.counts(),
                review,
            })
        })
    }

    /// Cancels the session's running job. Answers whether one was running.
    pub(crate) fn cancel(&self, id: &str) -> Result<bool, SyncError> {
        Ok(cancel_job(&*self.get(id)?))
    }

    /// Ends a session, cancelling its job. Answers whether it was open.
    pub(crate) fn close(&self, id: &str) -> bool {
        let removed = {
            let mut sessions = self.sessions.lock_ignore_poison();
            let at = sessions.iter().position(|s| s.id == id);
            at.map(|at| sessions.remove(at))
        };
        match removed {
            Some(session) => {
                let _ = cancel_job(&session);
                true
            }
            None => false,
        }
    }

    /// Ends every session: the main window closed.
    pub(crate) fn close_all(&self) {
        #[cfg(test)]
        crate::test_support::note_effect("sync sessions closed");
        let all: Vec<Arc<Session>> = std::mem::take(&mut *self.sessions.lock_ignore_poison());
        for session in all {
            let _ = cancel_job(&session);
        }
    }

    /// How many sessions are open.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.sessions.lock_ignore_poison().len()
    }

    // ── The grid ─────────────────────────────────────────────────────

    /// Visible rows `from..from + count` (at most [`MAX_WINDOW`]).
    pub(crate) fn rows(&self, id: &str, from: u32, count: u32) -> Result<SyncRowsPage, SyncError> {
        let session = self.get(id)?;
        let generation = session.generation();
        session.with_compared(|c, mode| {
            let mut rows = c.view.rows(
                &c.pairs,
                &c.left,
                &c.right,
                mode,
                from as usize,
                count.min(MAX_WINDOW) as usize,
            );
            // The set-aside folder takes no action (`set_action` refuses it).
            for row in &mut rows {
                if c.view
                    .item(row.item_id)
                    .is_some_and(|item| is_reserved(&c.pairs, &c.left, &c.right, item))
                {
                    row.choices = vec![row.action];
                }
            }
            Ok(SyncRowsPage {
                generation,
                total_rows: c.total_rows(),
                rows,
            })
        })
    }

    /// Opens or closes a folder row of comparison `generation`.
    pub(crate) fn set_expanded(
        &self,
        id: &str,
        generation: u32,
        item: u32,
        expanded: bool,
    ) -> Result<SyncViewChanged, SyncError> {
        self.get(id)?.with_rows_of(generation, |c, _| {
            let item = c.view.item(item).ok_or(SyncError::UnknownItem)?;
            let _ = c.view.set_expanded(item, expanded);
            Ok(c.view_changed())
        })
    }

    /// Shows what `filters` take. Kept across re-compares.
    pub(crate) fn set_filters(&self, id: &str, filters: SyncShowFilters) -> Result<SyncViewChanged, SyncError> {
        let session = self.get(id)?;
        {
            let mut state = session.state.lock_ignore_poison();
            state.filters = filters;
            state.new_plan();
        }
        session.with_compared(|c, _| {
            c.view.set_filters(&c.pairs, filters);
            Ok(c.view_changed())
        })
    }

    // ── Options and the long jobs ────────────────────────────────────

    /// New mode and options. A change to `subfolders` or `include_hidden` re-walks
    /// (or the first walk never landed); another option re-classifies the trees in
    /// hand; a mode alone re-plans, keeping the person's changes
    /// (`plan::replan_keeping_changes`). Waits for the work, then answers as
    /// [`Self::wait_ready`].
    pub(crate) async fn set_options(
        &self,
        id: &str,
        mode: SyncMode,
        options: CompareOptions,
        settings: SyncSettings,
    ) -> Result<SyncReady, SyncError> {
        let session = self.get(id)?;
        let rework = {
            let mut state = session.state.lock_ignore_poison();
            if state.job.is_some() {
                return Err(SyncError::Busy);
            }
            let rewalk = state.compared.is_none()
                || options.subfolders != state.options.subfolders
                || options.include_hidden != state.options.include_hidden;
            if rewalk {
                Rework::Walk
            } else if options != state.options {
                let compared = state.compared.as_ref().ok_or(SyncError::NotReady)?;
                Rework::Classify(Arc::clone(&compared.left), Arc::clone(&compared.right))
            } else {
                if mode != state.mode {
                    state.mode = mode;
                    state.generation = state.generation.wrapping_add(1);
                    state.new_plan();
                    if let Some(c) = state.compared.as_mut() {
                        // The person's changes stay: a mode is a default plan.
                        replan_keeping_changes(&mut c.pairs, mode);
                        reserve_set_aside(&mut c.pairs, &c.left, &c.right);
                        c.view.refresh(&c.pairs, &c.left, &c.right);
                    }
                }
                Rework::None
            }
        };
        match rework {
            Rework::None => {}
            Rework::Walk => {
                let (cancel, seq) = session.begin_job()?;
                self.spawn_walk(Arc::clone(&session), mode, options, cancel, seq);
                session.wait_job(seq).await?;
            }
            Rework::Classify(left, right) => {
                let (cancel, seq) = session.begin_job()?;
                let filters = session.state.lock_ignore_poison().filters;
                let job_session = Arc::clone(&session);
                let built = self.runtime.spawn_blocking(move || {
                    let compared = Compared::build(left, right, &options, mode, filters);
                    (compared, options)
                });
                drop(self.runtime.spawn(async move {
                    let outcome = match built.await {
                        Ok(_) if cancel.is_cancelled() => Err(SyncError::Cancelled),
                        Ok((compared, options)) => {
                            land(&job_session, compared, mode, options);
                            Ok(())
                        }
                        Err(e) => Err(SyncError::Internal { detail: e.to_string() }),
                    };
                    job_session.end_job(seq, outcome);
                }));
                session.wait_job(seq).await?;
            }
        }
        self.answer(&session, id, settings).await
    }

    /// Settles every `ContentPending` row by reading both files, a few at a time.
    /// Sends `SyncContentProgress` while it runs, and keeps what it settled when
    /// cancelled. With nothing pending it answers at once.
    pub(crate) async fn compare_contents(&self, id: &str, settings: SyncSettings) -> Result<SyncReady, SyncError> {
        let session = self.get(id)?;
        let (pairs, left, right, mode) = {
            let state = session.state.lock_ignore_poison();
            let compared = state.compared.as_ref().ok_or(SyncError::NotReady)?;
            (
                content_pairs(compared, &state.left, &state.right),
                Arc::clone(&state.left.volume),
                Arc::clone(&state.right.volume),
                state.mode,
            )
        };
        if !pairs.is_empty() {
            let (cancel, seq) = session.begin_job()?;
            let runtime = self.runtime.clone();
            let job_session = Arc::clone(&session);
            drop(self.runtime.spawn(async move {
                let total = pairs.len() as u64;
                let progress = ContentTally::new(total);
                let on_event = |event: ContentEvent| match event {
                    ContentEvent::Read { bytes } => {
                        progress.bytes.fetch_add(bytes, Ordering::Relaxed);
                        progress.maybe_report(&job_session, false);
                    }
                    ContentEvent::Settled { item, outcome } => {
                        {
                            let mut state = job_session.state.lock_ignore_poison();
                            state.new_plan();
                            if let Some(c) = state.compared.as_mut() {
                                apply_content(&mut c.pairs, mode, item, outcome);
                                if is_reserved(&c.pairs, &c.left, &c.right, item) {
                                    let row = c.pairs.get_mut(item);
                                    row.default_action = PlanAction::Nothing;
                                    row.action = PlanAction::Nothing;
                                }
                            }
                        }
                        progress.settled.fetch_add(1, Ordering::Relaxed);
                        progress.maybe_report(&job_session, false);
                    }
                };
                compare_contents(&left, &right, pairs, &runtime, &cancel, &on_event).await;
                progress.report(&job_session, true);
                let outcome = if cancel.is_cancelled() {
                    Err(SyncError::Cancelled)
                } else {
                    Ok(())
                };
                job_session.end_job(seq, outcome);
            }));
            session.wait_job(seq).await?;
        }
        self.answer(&session, id, settings).await
    }

    fn spawn_walk(
        &self,
        session: Arc<Session>,
        mode: SyncMode,
        options: CompareOptions,
        cancel: CancellationToken,
        seq: u64,
    ) {
        let runtime = self.runtime.clone();
        drop(self.runtime.spawn(async move {
            let outcome = walk_job(&session, mode, options, &runtime, &cancel).await;
            session.end_job(seq, outcome);
        }));
    }
}

#[path = "session_action.rs"]
mod action;
#[path = "session_provenance.rs"]
mod provenance;
#[path = "session_start.rs"]
mod start;
pub(crate) use start::StartConsent;

enum Rework {
    None,
    Walk,
    Classify(Arc<SyncTree>, Arc<SyncTree>),
}

fn cancel_job(session: &Session) -> bool {
    match session.state.lock_ignore_poison().job.as_ref() {
        Some(token) => {
            token.cancel();
            true
        }
        None => false,
    }
}

/// Swaps a job's comparison in, with the mode and options it compared with, and the
/// filters as they stand now.
fn land(session: &Session, mut compared: Compared, mode: SyncMode, options: CompareOptions) {
    let mut state = session.state.lock_ignore_poison();
    if compared.view.filters() != state.filters {
        compared.view.set_filters(&compared.pairs, state.filters);
    }
    state.mode = mode;
    state.options = options;
    state.compared = Some(compared);
    state.generation = state.generation.wrapping_add(1);
    state.new_plan();
}

async fn walk_job(
    session: &Arc<Session>,
    mode: SyncMode,
    options: CompareOptions,
    runtime: &Runtime,
    cancel: &CancellationToken,
) -> Result<(), SyncError> {
    let (left, right, filters) = {
        let state = session.state.lock_ignore_poison();
        (state.left.clone(), state.right.clone(), state.filters)
    };
    let emit = Arc::clone(&session.emit);
    let session_id = session.id.clone();
    let on_progress = move |p: WalkProgress| {
        emit(SyncEvent::Walk(SyncWalkProgress {
            session_id: session_id.clone(),
            side: p.side,
            folders: p.folders,
            files: p.files,
            bytes: p.bytes,
            unreadable: p.unreadable,
        }));
    };
    let (left_tree, right_tree) = walk_trees(&left, &right, &options, runtime, cancel, &on_progress).await?;
    let built_options = options.clone();
    let compared = runtime
        .spawn_blocking(move || {
            Compared::build(Arc::new(left_tree), Arc::new(right_tree), &built_options, mode, filters)
        })
        .await
        .map_err(|e| SyncError::Internal { detail: e.to_string() })?;
    if cancel.is_cancelled() {
        return Err(SyncError::Cancelled);
    }
    land(session, compared, mode, options);
    Ok(())
}

/// Every pending pair, with both files' paths and the size both listed.
fn content_pairs(compared: &Compared, left: &Side, right: &Side) -> Vec<ContentPair> {
    compared
        .pairs
        .iter()
        .filter(|(_, row)| row.verdict == Verdict::ContentPending)
        .filter_map(|(item, row)| {
            let (l, r) = (row.left?, row.right?);
            let size = compared.left.node(l).size?;
            Some(ContentPair {
                item,
                left: full_path(&compared.left, l, &left.root)?,
                right: full_path(&compared.right, r, &right.root)?,
                size,
            })
        })
        .collect()
}

fn full_path(tree: &SyncTree, node: NodeId, root: &AppPathBuf) -> Option<AppPathBuf> {
    joined(root, &rel_path(tree, node)?)
}

/// The content pass's running totals and its report throttle.
struct ContentTally {
    total: u64,
    settled: AtomicU64,
    bytes: AtomicU64,
    last: Mutex<Option<Instant>>,
}

impl ContentTally {
    fn new(total: u64) -> Self {
        Self {
            total,
            settled: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            last: Mutex::new(None),
        }
    }

    /// Reports when the throttle allows (or always when `done`), refreshing the
    /// grid first so a window asked for after the event shows the settled rows.
    fn maybe_report(&self, session: &Session, done: bool) {
        {
            let mut last = self.last.lock_ignore_poison();
            if !done && last.is_some_and(|at| at.elapsed() < CONTENT_PROGRESS_INTERVAL) {
                return;
            }
            *last = Some(Instant::now());
        }
        self.report(session, done);
    }

    fn report(&self, session: &Session, done: bool) {
        {
            let mut state = session.state.lock_ignore_poison();
            if let Some(c) = state.compared.as_mut() {
                c.view.refresh(&c.pairs, &c.left, &c.right);
            }
        }
        (session.emit)(SyncEvent::Content(SyncContentProgress {
            session_id: session.id.clone(),
            settled: self.settled.load(Ordering::Relaxed),
            total: self.total,
            bytes: self.bytes.load(Ordering::Relaxed),
            done,
        }));
    }
}

/// Both sides for a comparison: each resolved as [`resolve_side`] does, refused
/// when one root is the other or holds it on the same storage (`facts::roots_overlap`).
pub(crate) async fn resolve_sides(left: &SyncLocation, right: &SyncLocation) -> Result<(Side, Side), SyncError> {
    let left = resolve_side(left, SyncSide::Left).await?;
    let right = resolve_side(right, SyncSide::Right).await?;
    if roots_overlap(&left, &right) {
        return Err(SyncError::RootsOverlap);
    }
    Ok((left, right))
}

/// A side for `location`, through the volume manager's route resolution: the
/// volume that lists the folder (an archive's when one serves it) and the route.
pub(crate) async fn resolve_side(location: &SyncLocation, side: SyncSide) -> Result<Side, SyncError> {
    let root =
        cmdr_fs::app_path::app_text::read_on_volume(&location.path).map_err(|_| SyncError::InvalidPath { side })?;
    let resolved = crate::volume_registry::get_volume_manager()
        .resolve_to_list(&location.volume_id, &root)
        .await;
    let volume = resolved.volume.ok_or(SyncError::VolumeNotFound { side })?;
    Ok(Side {
        volume_id: location.volume_id.clone(),
        root,
        volume,
        route: resolved.routed.or(resolved.unconfirmed),
    })
}

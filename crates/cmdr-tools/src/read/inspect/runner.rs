//! Running many paths under one call: a blocking thread per path, bounded concurrency, a
//! per-path deadline that first asks nicely and then abandons, and a call deadline past
//! which nothing new starts.
//!
//! ## What "unreachable" means here
//!
//! A thread stuck in a kernel call (a `read` on a dead NFS or SMB mount) cannot be
//! cancelled. When a path runs out its budget the tool ABANDONS it: the `spawn_blocking`
//! task keeps running until the syscall returns, holding a blocking-pool thread, and the
//! row reports `unreachable` anyway. Same posture as `commands/file_viewer.rs`'s
//! `blocking_viewer_op`. Two hundred paths on a dead mount can park up to `concurrency`
//! threads for as long as the mount is dead.
//!
//! ## Shared passes
//!
//! The paths of one sequential archive (a solid 7z or RAR, a compressed tar) share ONE
//! decode, a [`Passes`] group, rather than re-decoding the prefix per member (O(n²)). A
//! group is one unit of `concurrency`: a blocking thread runs the pass, which hands over
//! each member it extracted as a ready read, and that read then runs under the member's
//! own path deadline. The pass itself gets a path's budget per member, counted from when
//! the runner asks for the next one, and the call deadline over all. A member the pass
//! didn't hand over (it stalled, failed, or never wanted that path) reads alone, exactly as
//! with no pass, so a pass changes how fast rows come, never what they say.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::StreamExt;
use futures_util::stream;
use tokio::task::JoinError;
use tokio::time::{Instant, timeout_at};

use super::{FileRow, UnreadableReason};

/// The timeout policy, as values so the tests can shrink them.
#[derive(Debug, Clone, Copy)]
pub(super) struct RunnerConfig {
    /// A path's whole budget, cooperative window plus grace. Also a pass's budget to hand
    /// over its next member.
    pub path_timeout: Duration,
    /// How long after flipping the cancel flag a path may still hand back partial,
    /// flagged results before it is abandoned. Must be shorter than `path_timeout`.
    pub cancel_grace: Duration,
    /// After this no new path is launched; in-flight ones get their grace.
    pub call_timeout: Duration,
    /// Units (a path, or a shared pass) in flight at once.
    pub concurrency: usize,
}

/// The per-path blocking work, injectable so the timeout policy is testable without a
/// hung mount. Gets the path and the cancel flag the deadline flips.
pub(super) type InspectFn = Arc<dyn Fn(&str, &AtomicBool) -> FileRow + Send + Sync>;

/// One member's read, ready to run: the pass already holds its bytes. Gets the cancel flag
/// its path deadline flips. Dropped unrun, it releases what it holds (its temp).
pub(super) type MemberRead = Box<dyn FnOnce(&AtomicBool) -> FileRow + Send>;

/// Hands one member over: its position in the group's paths, and its read. `false` means
/// the runner stopped listening, so the pass should stop.
pub(super) type Deliver<'a> = &'a mut dyn FnMut(usize, MemberRead) -> bool;

/// One shared pass over a group's paths, blocking. Stops when `cancel` flips or `deliver`
/// says so; a member it never hands over is read alone.
pub(super) type PassFn = Arc<dyn Fn(&[String], &AtomicBool, Deliver<'_>) + Send + Sync>;

/// Which paths share a pass, and the pass.
pub(super) struct Passes {
    /// Indices into the call's paths, one list per shared pass. An index sits in one group
    /// at most.
    pub groups: Vec<Vec<usize>>,
    pub run: PassFn,
}

impl Passes {
    /// Every path reads alone.
    #[cfg(test)]
    pub(super) fn none() -> Self {
        Self {
            groups: Vec::new(),
            run: Arc::new(|_, _, _| {}),
        }
    }
}

/// What one slot of concurrency runs.
enum Unit {
    One(usize),
    Pass(Vec<usize>),
}

/// The units in request order: a group starts where its first member stands.
fn units(len: usize, groups: Vec<Vec<usize>>) -> Vec<Unit> {
    let mut group_at: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut grouped = vec![false; len];
    for group in groups {
        let group: Vec<usize> = group.into_iter().filter(|&i| i < len && !grouped[i]).collect();
        for &i in &group {
            grouped[i] = true;
        }
        if let Some(&first) = group.iter().min() {
            group_at.insert(first, group);
        }
    }
    (0..len)
        .filter_map(|i| match group_at.remove(&i) {
            Some(group) => Some(Unit::Pass(group)),
            None => (!grouped[i]).then_some(Unit::One(i)),
        })
        .collect()
}

/// Inspect every path, `cfg.concurrency` units at a time, and return one slot per path in
/// request order. `None` is a path that was never launched (the call deadline had
/// passed); a launched path always gets a row, `Unreachable` when abandoned.
pub(super) async fn run_paths(
    paths: &[String],
    cfg: &RunnerConfig,
    inspect: InspectFn,
    passes: Passes,
) -> Vec<Option<FileRow>> {
    let call_deadline = Instant::now() + cfg.call_timeout;
    let Passes { groups, run: pass } = passes;
    let results: Vec<Vec<(usize, Option<FileRow>)>> = stream::iter(units(paths.len(), groups))
        .map(|unit| {
            let inspect = inspect.clone();
            let pass = pass.clone();
            async move {
                match unit {
                    Unit::One(index) => {
                        let path = paths[index].clone();
                        vec![(index, run_one(path, call_deadline, cfg, alone(inspect)).await)]
                    }
                    Unit::Pass(group) => run_pass(paths, group, call_deadline, cfg, pass, inspect).await,
                }
            }
        })
        .buffer_unordered(cfg.concurrency.max(1))
        .collect()
        .await;
    let mut rows: Vec<Option<FileRow>> = (0..paths.len()).map(|_| None).collect();
    for (index, row) in results.into_iter().flatten() {
        rows[index] = row;
    }
    rows
}

/// A path's read with no pass: the injected per-path work.
fn alone(inspect: InspectFn) -> impl FnOnce(&str, &AtomicBool) -> FileRow + Send + 'static {
    move |path, cancel| inspect(path, cancel)
}

/// One group: the pass on its own blocking thread hands members over one at a time, each
/// read under its own path deadline; whatever it didn't hand over then reads alone.
async fn run_pass(
    paths: &[String],
    group: Vec<usize>,
    call_deadline: Instant,
    cfg: &RunnerConfig,
    pass: PassFn,
    inspect: InspectFn,
) -> Vec<(usize, Option<FileRow>)> {
    let member_paths: Vec<String> = group.iter().map(|&i| paths[i].clone()).collect();
    let mut rows: Vec<Option<Option<FileRow>>> = (0..group.len()).map(|_| None).collect();
    if Instant::now() < call_deadline {
        // Room for one member while the previous one is read, so the decode runs ahead by
        // one and at most two temps exist at once.
        let (tx, mut rx) = tokio::sync::mpsc::channel::<(usize, MemberRead)>(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let pass_cancel = cancel.clone();
        let pass_paths = member_paths.clone();
        // Never joined: a wedged pass is abandoned like a wedged path (module docs).
        drop(tokio::task::spawn_blocking(move || {
            let mut deliver = |position: usize, read: MemberRead| tx.blocking_send((position, read)).is_ok();
            pass(&pass_paths, &pass_cancel, &mut deliver);
        }));
        loop {
            let next_until = (Instant::now() + cfg.path_timeout).min(call_deadline);
            match timeout_at(next_until, rx.recv()).await {
                Ok(Some((position, read))) => {
                    let Some(path) = member_paths.get(position) else {
                        continue;
                    };
                    if rows[position].is_some() {
                        continue;
                    }
                    let job = move |_: &str, cancel: &AtomicBool| read(cancel);
                    rows[position] = Some(run_one(path.clone(), call_deadline, cfg, job).await);
                }
                // The pass is done; what it didn't hand over reads alone below.
                Ok(None) => break,
                // Stalled, or out of call: stop it, and stop listening (its next hand-over
                // fails, and a buffered one drops its temp).
                Err(_) => {
                    cancel.store(true, Ordering::Relaxed);
                    break;
                }
            }
        }
    }
    let mut out = Vec::with_capacity(group.len());
    for ((index, path), row) in group.into_iter().zip(member_paths).zip(rows) {
        let row = match row {
            Some(row) => row,
            None => run_one(path, call_deadline, cfg, alone(inspect.clone())).await,
        };
        out.push((index, row));
    }
    out
}

/// One path, two phases: wait the cooperative window (bounded by the call deadline),
/// then flip `cancel` and wait the grace for a partial answer, then abandon.
async fn run_one<F>(path: String, call_deadline: Instant, cfg: &RunnerConfig, inspect: F) -> Option<FileRow>
where
    F: FnOnce(&str, &AtomicBool) -> FileRow + Send + 'static,
{
    let started = Instant::now();
    if started >= call_deadline {
        return None;
    }
    let cancel = Arc::new(AtomicBool::new(false));
    let job_cancel = cancel.clone();
    let job_path = path.clone();
    let mut job = tokio::task::spawn_blocking(move || inspect(&job_path, &job_cancel));

    let cooperative_until = (started + cfg.path_timeout.saturating_sub(cfg.cancel_grace)).min(call_deadline);
    if let Ok(done) = timeout_at(cooperative_until, &mut job).await {
        return Some(finish(path, done));
    }

    // A slow-but-alive read stops on the flag with partial, flagged results (an
    // approximate line window). A wedged one never sees it.
    cancel.store(true, Ordering::Relaxed);
    match timeout_at(Instant::now() + cfg.cancel_grace, &mut job).await {
        Ok(done) => Some(finish(path, done)),
        // Dropping `job` detaches the task: abandoned, not stopped (module docs).
        Err(_) => Some(FileRow::Unreachable { path }),
    }
}

/// A finished job's row. A panic inside one path's read is that path's problem, not the
/// call's: the panic hook has already reported it, and the other rows still answer.
fn finish(path: String, done: Result<FileRow, JoinError>) -> FileRow {
    match done {
        Ok(row) => row,
        Err(e) => {
            log::warn!(target: "agent::tools::inspect", "inspect_file: reading one path panicked: {e}");
            FileRow::Unreadable {
                path,
                reason: UnreadableReason::Io,
            }
        }
    }
}

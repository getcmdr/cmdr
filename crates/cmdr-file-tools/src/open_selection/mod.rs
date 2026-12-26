//! Opening several files at once: Enter on a selection, with "Open all selected files"
//! on (`behavior.enterOpensSelection`, #2192). Each file goes to the app that opens it alone, and
//! each app starts once with all of its files, in the order the pane shows them.
//!
//! - `plan.rs`: pure. Which app each file goes to (an open rule's first, else the OS's default),
//!   the files grouped by app, and the ones that stay closed, each with its reason.
//! - `programs.rs` (and `platform/windows_programs.rs`): pure. Which files run rather than open. ❗ Those never start from here:
//!   a program started by a slip of the finger is one thing, twenty are another.
//! - `platform/`: each OS's default app for a file, and handing an app its files.
//!
//! The caller (the frontend's `selection-open.ts`) has already kept out everything that isn't a
//! file here (a folder in the selection means Enter acts on the cursor alone) and asked before a
//! big selection. The report names every file that stayed closed; the frontend words it.
//!
//! `crates/cmdr-file-tools/DETAILS.md` § "Opening a selection" has the decisions.

mod plan;
pub(super) mod platform;
mod programs;

use std::time::Duration;

use futures_util::StreamExt as _;
use serde::{Deserialize, Serialize};

use super::default_app::{OpenPathError, paths_reach_other_apps};
use super::from_app::from_app;
use plan::{Launch, Plan};

const LOG_TARGET: &str = "file_actions";

/// How long finding every file's app may take, before any app starts: a fixed part for a rule's
/// app on a mount that stopped answering, and a part per file for its `stat` on a slow share.
/// Past it nothing opens, since a half-made plan would start an app twice.
const PLAN_TIMEOUT: Duration = Duration::from_secs(15);
const PLAN_TIMEOUT_PER_FILE: Duration = Duration::from_millis(100);

/// How many launches wait for the OS's answer at once. Apps start in the pane's order, one that
/// takes its time doesn't hold the rest back, and an app that takes one file at a time can't flood
/// the computer.
const LAUNCHES_AT_ONCE: usize = 4;

/// Why one file of a selection stayed closed. The frontend words every variant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[expect(
    missing_docs,
    reason = "a doc comment here lands in `bindings.ts`, and the names say it"
)]
pub enum StayedClosed {
    /// Nothing is at its path any more.
    Gone,
    /// The OS knows no app for it.
    NoApp,
    /// It runs when opened (a program, a script, a shortcut to one), and a selection never
    /// starts those.
    RunsWhenOpened,
    /// The app one of Cmdr's open rules names for it is gone
    /// ([`OpenPathError::RuleAppMissing`]'s fields).
    RuleAppMissing { extension: String, app_name: String },
    /// Its volume hands out paths no other app can open right now
    /// ([`OpenPathError::NotOnThisMac`]).
    NotOnThisMac,
    /// Windows: its path has no plain spelling another app reads ([`OpenPathError::NoPlainPath`]).
    NoPlainPath,
    /// The OS was asked and refused, or it's no plain file any more.
    NotOpened,
    /// The OS didn't answer in time. The app may still open it.
    TimedOut,
}

impl StayedClosed {
    /// The reason a refused launch gives its files. `None` for a person's own "no" on the way,
    /// which they know about.
    fn of(error: &OpenPathError) -> Option<Self> {
        match error {
            OpenPathError::Cancelled => None,
            OpenPathError::NotOnThisMac => Some(Self::NotOnThisMac),
            OpenPathError::NoPlainPath => Some(Self::NoPlainPath),
            OpenPathError::TimedOut => Some(Self::TimedOut),
            OpenPathError::RuleAppMissing { extension, app_name } => Some(Self::RuleAppMissing {
                extension: extension.clone(),
                app_name: app_name.clone(),
            }),
            OpenPathError::NotOpened { .. } | OpenPathError::LaunchRefused { .. } | OpenPathError::Unsupported => {
                Some(Self::NotOpened)
            }
        }
    }
}

/// One file that stayed closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
#[expect(
    missing_docs,
    reason = "a doc comment here lands in `bindings.ts`, and the names say it"
)]
pub struct ClosedFile {
    /// The path as the caller sent it.
    pub path: String,
    pub reason: StayedClosed,
}

/// What opening a selection came to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OpenSelectionReport {
    /// How many files an app took.
    pub opened: u32,
    /// The files that stayed closed, in the order they were sent.
    pub stayed_closed: Vec<ClosedFile>,
}

/// Opens `paths` (files of one pane, in its order), each app started once with its files.
/// `volume_id` is the volume the ROWS live on, asked as a single open asks it
/// (`default_app::open_with_default_app`).
pub async fn open_selection(paths: Vec<String>, volume_id: Option<String>) -> OpenSelectionReport {
    let app = from_app();
    let sent = app.sent_paths;
    let volume_reaches_apps = volume_id
        .as_deref()
        .is_none_or(|id| paths_reach_other_apps((app.volumes)(), id));
    if !volume_reaches_apps {
        log::info!(target: LOG_TARGET, "Not opening a selection of {}: its volume has no OS mount right now", paths.len());
        return report(&paths, |_| Some(StayedClosed::NotOnThisMac));
    }
    let budget = PLAN_TIMEOUT + PLAN_TIMEOUT_PER_FILE * u32::try_from(paths.len()).unwrap_or(u32::MAX).min(1_000);
    let asked = paths.clone();
    let planned = cmdr_fs::deadline::blocking_with_timeout(budget, None, move || {
        platform::with_desktop(sent, move |desktop| plan::plan(&asked, desktop, sent.native))
    })
    .await;
    let Some(plan) = planned else {
        log::warn!(target: LOG_TARGET, "Finding the apps for a selection of {} got no answer", paths.len());
        return report(&paths, |_| Some(StayedClosed::TimedOut));
    };
    run(&paths, plan, |launch, files| platform::launch(launch, files, sent)).await
}

/// Starts `plan`'s launches, in order and at most [`LAUNCHES_AT_ONCE`] waiting at a time, and
/// reports what every file came to. `start` is the OS's, or a test's.
async fn run<F, Fut>(paths: &[String], plan: Plan, start: F) -> OpenSelectionReport
where
    F: Fn(Launch, Vec<String>) -> Fut,
    Fut: Future<Output = Result<(), OpenPathError>>,
{
    let mut answers: Vec<Option<StayedClosed>> = plan.closed;
    let refusals: Vec<(Vec<usize>, OpenPathError)> = futures_util::stream::iter(plan.launches)
        .map(|group| {
            let files = group.files.iter().filter_map(|&at| paths.get(at).cloned()).collect();
            let started = start(group.launch, files);
            async move { (group.files, started.await) }
        })
        .buffered(LAUNCHES_AT_ONCE)
        .filter_map(async |(files, answer)| answer.err().map(|error| (files, error)))
        .collect()
        .await;
    let mut cancelled = 0;
    for (files, error) in refusals {
        let reason = StayedClosed::of(&error);
        if reason.is_none() {
            cancelled += files.len();
        }
        for at in files {
            if let Some(slot) = answers.get_mut(at) {
                slot.clone_from(&reason);
            }
        }
    }
    let mut report = report(paths, |at| answers.get(at).cloned().flatten());
    report.opened = report
        .opened
        .saturating_sub(u32::try_from(cancelled).unwrap_or(u32::MAX));
    log::info!(
        target: LOG_TARGET,
        "Opened {} of a selection of {}; {} stayed closed",
        report.opened,
        paths.len(),
        report.stayed_closed.len()
    );
    report
}

/// The report for `paths` when `reason(index)` says why a file stayed closed, `None` for opened.
fn report(paths: &[String], reason: impl Fn(usize) -> Option<StayedClosed>) -> OpenSelectionReport {
    let stayed_closed: Vec<ClosedFile> = paths
        .iter()
        .enumerate()
        .filter_map(|(at, path)| {
            reason(at).map(|reason| ClosedFile {
                path: path.clone(),
                reason,
            })
        })
        .collect();
    OpenSelectionReport {
        opened: u32::try_from(paths.len() - stayed_closed.len()).unwrap_or(u32::MAX),
        stayed_closed,
    }
}

#[cfg(test)]
mod open_selection_test;

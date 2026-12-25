//! The Suggested ops list's two destination checks (`destination_state`, whether the folder is
//! there, and `destination_lands_on`, where a write into it really lands), and the gate in front
//! of them.
//!
//! Both checks time out DETACHED, so on a hung mount (a dead NFS or SMB kernel mount, where
//! `stat` and `realpath` block for minutes) every list read would otherwise leave a blocking-pool
//! thread per pending group stuck behind it, and a dialog re-opened a few times could fill the
//! pool. Two bounds stop that:
//!
//! - **Single-flight per destination**: a read finding a check of the same kind still running for
//!   the same destination answers "couldn't check" at once, ❌ never starts a second one. Stuck
//!   threads stay at one per distinct destination, whatever the read rate.
//! - **A shared ceiling** ([`DESTINATION_CHECKS`]) over both kinds: past it, a read answers
//!   "couldn't check" at once too, so many distinct dead destinations can't fill the pool either.
//!
//! An admitted check's [`RunningCheck`] moves INTO the detached work and lives as long as the
//! blocking thread does, so the slot frees only when the kernel finally answers.

use std::collections::BTreeSet;
use std::sync::Mutex;
use std::time::Duration;

use cmdr_fs::deadline::{BlockingBudget, BudgetHold, io_budget, timeout_detached_typed};
use cmdr_fs::log_error::LogError;
use serde::Serialize;

use crate::agent::store::proposals::ProposalGroup;
use crate::agent::types::ProposalVerb;
use crate::file_system::volume::VolumeError;
use crate::ignore_poison::IgnorePoison;
use crate::tools::agent_path::Landing;

/// How long the destination check may take on a local disk or a kernel mount before the row
/// says it doesn't know; a volume with a live session gets `io_budget`'s longer wait. A dead
/// mount must leave the dialog usable rather than hanging the whole list.
const DESTINATION_CHECK_TIMEOUT: Duration = Duration::from_secs(2);

/// Whether the "target folder will be created" marker means anything for this verb. Pure, so
/// the verbs it deliberately stays silent about are pinned by a test rather than by a comment.
pub(super) fn destination_check_applies(verb: ProposalVerb) -> bool {
    matches!(verb, ProposalVerb::Move | ProposalVerb::Copy | ProposalVerb::Extract)
}

/// Every destination check the Suggested ops list runs, both kinds together. A healthy check
/// answers in milliseconds, so eight covers a long list read at once; the ceiling only bites
/// when that many are stuck on mounts that stopped answering.
static DESTINATION_CHECKS: BlockingBudget = BlockingBudget::new(8);

/// The app's one gate over [`DESTINATION_CHECKS`].
pub(super) static DESTINATION_CHECK_GATE: CheckGate = CheckGate::new(&DESTINATION_CHECKS);

/// Which check, of which destination. Two kinds of one destination may run side by side: they
/// ask different things (`stat` on its volume, a link walk on the host).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum CheckKey {
    /// Whether the folder is there, asked of the volume it's on.
    Exists { volume_id: String, destination: String },
    /// Where a write into it really lands (the link walk).
    Landing { destination: String },
}

/// Why a check didn't start. Both read as "couldn't check" on the card; the variant is for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NotStarted {
    /// The same check of the same destination is still running, likely stuck on its mount.
    AlreadyRunning,
    /// The ceiling over every destination check is reached.
    BudgetSpent,
}

/// Tracks which destination checks are running, under one blocking budget.
pub(super) struct CheckGate {
    running: Mutex<BTreeSet<CheckKey>>,
    budget: &'static BlockingBudget,
}

impl CheckGate {
    /// A gate whose checks share `budget`.
    pub(super) const fn new(budget: &'static BlockingBudget) -> Self {
        Self {
            running: Mutex::new(BTreeSet::new()),
            budget,
        }
    }

    /// Admit `key`'s check, or say at once why not. Never waits.
    pub(super) fn admit(&'static self, key: CheckKey) -> Result<RunningCheck, NotStarted> {
        let mut running = self.running.lock_ignore_poison();
        if running.contains(&key) {
            return Err(NotStarted::AlreadyRunning);
        }
        let hold = self.budget.try_hold().ok_or(NotStarted::BudgetSpent)?;
        running.insert(key.clone());
        Ok(RunningCheck {
            gate: self,
            key,
            _hold: hold,
        })
    }

    /// How many checks are running now.
    #[cfg(test)]
    pub(super) fn running(&self) -> usize {
        self.running.lock_ignore_poison().len()
    }
}

/// An admitted check. Dropping it ends the check's turn: its key and its permit go back.
#[must_use = "the check's slot frees the moment this is dropped"]
pub(super) struct RunningCheck {
    gate: &'static CheckGate,
    key: CheckKey,
    _hold: BudgetHold,
}

impl Drop for RunningCheck {
    fn drop(&mut self) {
        self.gate.running.lock_ignore_poison().remove(&self.key);
    }
}

/// Whether approving this group would create its target folder.
///
/// Only the verbs binding a shared destination FOLDER answer here. A rename binds the parent
/// its sources already live in, and a compress binds an archive path whose overwrite risk is
/// already carried by `reversible`; a second marker there would look the same while meaning
/// something else.
///
/// The check goes through the volume manager for EVERY volume, root included, so there is no
/// second copy of "is this path local" to drift against the one the rename preflight owns.
///
/// It asks for the entry rather than `exists`, because `exists` folds "the volume refused" into
/// "not there", and that would read as "will be created" on a share that merely didn't answer.
/// Every answer short of a real one is logged with its reason.
///
/// A check of this destination still running from an earlier read (a hung mount), or a spent
/// ceiling over every destination check, answers `Unknown` at once (`suggested_ops_checks.rs`).
pub(super) async fn destination_state(group: &ProposalGroup) -> DestinationState {
    if !destination_check_applies(group.verb) {
        return DestinationState::NotApplicable;
    }
    let Some(destination) = group.destination.clone() else {
        return DestinationState::NotApplicable;
    };
    let volume_id = group
        .destination_volume_id
        .as_deref()
        .unwrap_or(group.source_volume_id.as_str());
    let Some(volume) = crate::volume_registry::get_volume_manager().get(volume_id) else {
        // A `saved` share or server row is published only while its volume ISN'T registered, so
        // this is the branch every such destination lands in. Asking never dials.
        return match crate::unregistered_volumes::why_unregistered(volume_id).await {
            crate::unregistered_volumes::Unregistered::NotConnected => {
                log::debug!(
                    target: "agent::suggested_ops",
                    "group {}: the destination's volume {volume_id} isn't connected",
                    group.id
                );
                DestinationState::NotConnected
            }
            crate::unregistered_volumes::Unregistered::Gone => {
                log::warn!(
                    target: "agent::suggested_ops",
                    "group {}: no volume is registered as {volume_id}, so its destination can't be checked",
                    group.id
                );
                DestinationState::Unknown
            }
        };
    };
    // Already the app path the store typed (`typed_place`), its `..`s answered by the MCP
    // path door when the proposal was made, so it goes to the volume as is.
    let key = CheckKey::Exists {
        volume_id: volume_id.to_string(),
        destination: destination.wire().into_owned(),
    };
    let running = match DESTINATION_CHECK_GATE.admit(key) {
        Ok(running) => running,
        Err(not_started) => {
            log::debug!(
                target: "agent::suggested_ops",
                "group {}: the destination check didn't start ({not_started:?})",
                group.id
            );
            return DestinationState::Unknown;
        }
    };
    let budget = io_budget(volume.connection_state(), DESTINATION_CHECK_TIMEOUT);
    let answer = timeout_detached_typed(
        budget,
        || DestinationGap::TimedOut,
        DestinationGap::Panicked,
        // The slot rides along, so a check still stuck past the deadline keeps it until it ends.
        async move {
            let _running = running;
            Ok(volume.get_metadata(&destination).await)
        },
    )
    .await;
    match answer {
        Ok(Ok(_)) => DestinationState::Exists,
        Ok(Err(VolumeError::NotFound(_))) => DestinationState::WillBeCreated,
        Ok(Err(e)) => {
            log::debug!(
                target: "agent::suggested_ops",
                "group {}: the destination check was refused: {:?}",
                group.id,
                LogError(&e)
            );
            DestinationState::Unknown
        }
        Err(DestinationGap::TimedOut) => {
            log::debug!(
                target: "agent::suggested_ops",
                "group {}: the destination's volume {volume_id} didn't answer within {budget:?}",
                group.id
            );
            DestinationState::Unknown
        }
        Err(DestinationGap::Panicked(detail)) => {
            log::warn!(
                target: "agent::suggested_ops",
                "group {}: the destination check panicked: {detail}",
                group.id
            );
            DestinationState::Unknown
        }
    }
}

/// The place a write into the group's destination really lands, when a link leads it off the
/// volume its text names (`tools/agent_path.rs::write_lands_off_volume`), for every verb whose
/// card shows a destination. A rename's parent is where its rows already are, so it's not asked.
/// Bounded by the registry host's own resolve deadline, its blocking walk off the async threads.
/// A walk of this destination still running from an earlier read, or a spent ceiling, answers
/// `Unchecked` at once (`suggested_ops_checks.rs`).
pub(super) async fn destination_lands_on(group: &ProposalGroup) -> Landing {
    if matches!(
        group.verb,
        ProposalVerb::Rename | ProposalVerb::Trash | ProposalVerb::Delete
    ) {
        return Landing::AsNamed;
    }
    let Some(destination) = group.destination.as_ref() else {
        return Landing::AsNamed;
    };
    let key = CheckKey::Landing {
        destination: destination.wire().into_owned(),
    };
    let running = match DESTINATION_CHECK_GATE.admit(key) {
        Ok(running) => running,
        Err(not_started) => {
            log::debug!(
                target: "agent::suggested_ops",
                "group {}: the link walk under its destination didn't start ({not_started:?})",
                group.id
            );
            return Landing::Unchecked;
        }
    };
    let landing =
        crate::tools::agent_path::write_lands_off_volume(destination, &crate::go_to_path::AppHost::registry(), running)
            .await;
    match &landing {
        Landing::AsNamed => {}
        Landing::OffVolume(_) => log::info!(
            target: "agent::suggested_ops",
            "group {}: its destination leads through a link onto another volume",
            group.id
        ),
        Landing::Unchecked => log::debug!(
            target: "agent::suggested_ops",
            "group {}: the link walk under its destination didn't finish in time",
            group.id
        ),
    }
    landing
}

/// The destination's state and where it really lands, from both checks. A link walk that didn't
/// finish leaves where the files land unknown, as a destination check past its deadline does:
/// the card says it couldn't check, ❌ never the drive its text names.
pub(super) fn with_landing(
    destination_state: DestinationState,
    landing: Landing,
) -> (DestinationState, Option<String>) {
    match landing {
        Landing::AsNamed => (destination_state, None),
        Landing::OffVolume(physical) => (destination_state, Some(physical.wire().into_owned())),
        Landing::Unchecked => (DestinationState::Unknown, None),
    }
}

/// Why the destination check gave no answer. Only ever logged.
enum DestinationGap {
    TimedOut,
    Panicked(String),
}

#[cfg(test)]
#[path = "suggested_ops_checks_test.rs"]
mod suggested_ops_checks_test;

/// Whether approving a group would create its target folder.
///
/// `Unknown` is a real answer, not a failure: a remote volume that isn't responding leaves the
/// row honest instead of guessing, and the user still sees the destination path itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum DestinationState {
    /// The verb binds no target (trash, delete), so there is nothing to create.
    NotApplicable,
    Exists,
    /// Approving creates it, exactly as a user-started move into a missing folder would.
    WillBeCreated,
    /// The destination's volume is one Cmdr knows (a saved share or server, a listed phone) but
    /// nothing has connected it, so there's nothing to ask. Approving refuses until it's
    /// connected, the same as a clicked move onto it would.
    NotConnected,
    /// The volume didn't answer in time, refused the check, or left the registry.
    Unknown,
}

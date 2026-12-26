//! Turning one drive's index on or off, walking it again, and forgetting it.
//!
//! What `commands/indexing.rs` answers the drive's badge menu with and the agent tools' `indexing`
//! runs, so both go through the same drive-release gate. It sits above `index_host`, which names no
//! other part of the app: a start waits for an unmount (`volume_lifecycle::drive_release`), and a
//! forgotten drive leaves the search arenas too.

use cmdr_fs::volume::VolumeId;
use cmdr_index::{EnableIndexingOutcome, IndexError, StartOutcome};

use crate::index_host::index;
use crate::volume_lifecycle::drive_release::{self, Gated, SkipReason, StartKind};

/// Turns on indexing for a drive, as the person asking (`StartKind::UserEnable`).
/// `commands::indexing::enable_drive_index` says what the caller sees.
pub async fn enable_drive_index(volume_id: String) -> Result<EnableIndexingOutcome, String> {
    start_drive_index_as(VolumeId::from_wire(volume_id), StartKind::UserEnable).await
}

/// Start a drive's index as `kind`, holding the drive-release ticket for the whole
/// start call.
pub(crate) async fn start_drive_index_as(
    volume_id: VolumeId,
    kind: StartKind,
) -> Result<EnableIndexingOutcome, String> {
    let gated = drive_release::gate()
        .start(volume_id.as_str(), kind, || index().start_volume(&volume_id))
        .await;
    gated_outcome(&volume_id, gated)
}

/// What the caller hears about a start that went through the drive-release gate.
fn gated_outcome(
    volume_id: &VolumeId,
    gated: Gated<Result<StartOutcome, IndexError>>,
) -> Result<EnableIndexingOutcome, String> {
    match gated {
        Gated::Ran(outcome) => outcome.map(EnableIndexingOutcome::from).map_err(|e| e.to_string()),
        Gated::Skipped(SkipReason::DriveLeaving) => Ok(EnableIndexingOutcome::DriveLeaving),
        Gated::Skipped(SkipReason::AnotherStartStillRunning) => {
            Err(format!("another start of the index for {volume_id} is still running"))
        }
    }
}

/// Turns off indexing for a drive, keeping its database.
/// `commands::indexing::disable_drive_index` says what the caller sees.
pub async fn disable_drive_index(volume_id: String) -> Result<(), String> {
    let id = VolumeId::from_wire(volume_id.as_str());
    drive_release::gate()
        .disable(&volume_id, move || index().disable_volume(&id))
        .await
        .map_err(|e| e.to_string())
}

/// Forgets a drive because the person asked: its index, its search arena, and which of its
/// folders they opened. `commands::indexing::forget_drive_index` says what the caller sees.
///
/// ❗ Only for the person's own click. An agent's request goes to [`forget_drive_index`],
/// which keeps the visits: the question Cmdr asks for it names the index alone.
///
/// The visits go last: an index that couldn't be let go of comes back as an error with
/// everything still in place, so asking again does the whole job.
pub async fn forget_drive(volume_id: String) -> Result<(), String> {
    forget_drive_index(volume_id.clone()).await?;
    let Some(visits) = crate::visits_host::visits() else {
        return Ok(());
    };
    let volume_id = VolumeId::from_wire(volume_id);
    // Off the async worker: it may wait for an older build's visits to finish moving.
    tauri::async_runtime::spawn_blocking(move || visits.forget_drive(&volume_id))
        .await
        .map_err(|e| format!("Deleting the drive's visits didn't finish: {e}"))?
        .map_err(|e| e.to_string())
}

/// Deletes a drive's index and drops its search arena, keeping the person's visits.
pub async fn forget_drive_index(volume_id: String) -> Result<(), String> {
    index()
        .forget_volume(&VolumeId::from_wire(volume_id.as_str()))
        .map_err(|e| e.to_string())?;
    crate::search::forget_volume(&volume_id);
    Ok(())
}

/// Walks a drive again from scratch, starting its index first when it isn't running.
/// `commands::indexing::rescan_drive_index` says what the caller sees.
pub async fn rescan_drive_index(volume_id: String) -> Result<EnableIndexingOutcome, String> {
    let volume_id = VolumeId::from_wire(volume_id);
    let gated = drive_release::gate()
        .start(volume_id.as_str(), StartKind::UserRescan, || {
            index().rescan_volume(&volume_id)
        })
        .await;
    gated_outcome(&volume_id, gated)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use cmdr_fs::testing::test_volume_id;
    use cmdr_index::Index;
    use cmdr_index::testing::host::test_lock;
    use cmdr_visits::VisitStore;

    use super::*;

    /// Only the person's own "Forget this drive" takes what they visited. An agent's
    /// forget and "Clear index" take the index alone.
    ///
    /// The one test that installs the app's visit store, whose slot is set once.
    #[test]
    fn only_the_persons_own_forget_deletes_their_visits() {
        let _serialized = test_lock();
        let dir = tempfile::tempdir().expect("temp dir");
        let (_index, _installed) = Index::builder().data_dir(dir.path()).install_for_test();
        crate::visits_host::install(Arc::new(VisitStore::new(dir.path())));
        let visits = crate::visits_host::visits().expect("installed");
        let (id, other) = ("smb-forget-visits", test_volume_id("smb-forget-visits-other"));
        let volume_id = test_volume_id(id);
        for volume_id in [&volume_id, &other] {
            visits.record(volume_id, "/photos", 1).expect("visit");
        }
        let index_db = dir.path().join(format!("index-{id}.db"));
        let write_index = || std::fs::write(&index_db, [0u8; 16]).expect("an index to forget");

        write_index();
        tauri::async_runtime::block_on(forget_drive_index(id.to_string())).expect("an agent's forget");
        assert!(!index_db.exists(), "the index went");
        assert_eq!(visits.counts(&volume_id)["/photos"], 1);

        write_index();
        tauri::async_runtime::block_on(crate::commands::indexing::clear_drive_index()).expect("Clear index");
        assert!(!index_db.exists(), "the index went");
        assert_eq!(visits.counts(&volume_id)["/photos"], 1);

        write_index();
        tauri::async_runtime::block_on(crate::commands::indexing::forget_drive_index(id.to_string()))
            .expect("the person's forget");
        assert!(!index_db.exists(), "the index went");
        assert!(visits.counts(&volume_id).is_empty(), "and the visits with it");
        assert_eq!(visits.counts(&other)["/photos"], 1, "another drive keeps its own");
    }
}

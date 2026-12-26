//! Tauri commands for extracting a whole archive: the start, and the look inside that the
//! transfer dialog takes first.
//!
//! Pass-throughs to `cmdr_operations`' `start_extract` and `examine_archive`.

use std::sync::Arc;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::deadline::{BlockingBudget, timeout_detached_typed};
use cmdr_fs::volume::VolumeId;
use cmdr_operation_log::types::{Initiator, OperationId};
use cmdr_operations::{
    ArchiveExamination, ExtractLanding, OperationEventSink, Operations, VolumeCopyConfig, WriteOperationError,
    WriteOperationStartResult,
};
use tokio::time::Duration;

use crate::commands::wire_path;
use crate::operations_host::{NotInstalled, event_sink, operations, refuse_not_installed};

/// How long the dialog waits to hear what's in an archive. The read goes on past it, and the
/// extract finds it done.
const EXAMINE_DEADLINE: Duration = Duration::from_secs(10);

/// How many looks run at once, ones past their deadline included. The dialog asks about one
/// archive at a time, so a taken slot is a read still going: a big compressed tar, or a drive
/// that stopped answering. With none free the answer is `Unknown` right away, ❌ never one
/// more parse on the pile.
static EXAMINATIONS: BlockingBudget = BlockingBudget::new(2);

/// Extracts the one archive at `archive_path` into the folder `dest_path` on `dest_volume_id`:
/// a copy out of the archive, as its own operation, with `copy_between_volumes`' events. Which
/// folder it lands in is settled when the operation gets its turn ([`ExtractLanding`]), so two
/// same-named archives queued together never merge. A Retry extracts again.
#[tauri::command]
#[specta::specta]
pub async fn extract_archive(
    source_volume_id: String,
    archive_path: String,
    dest_volume_id: String,
    dest_path: String,
    landing: ExtractLanding,
    config: Option<VolumeCopyConfig>,
    initiator: Initiator,
) -> Result<WriteOperationStartResult, WriteOperationError> {
    let events: Arc<dyn OperationEventSink> = event_sink().map_err(refuse_not_installed)?;
    // Boxed to keep the dispatched future small (`commands/DETAILS.md` § "What a dispatch costs the main thread").
    Box::pin(extract_archive_on(
        operations(),
        events,
        source_volume_id,
        archive_path,
        dest_volume_id,
        dest_path,
        landing,
        config,
        initiator,
    ))
    .await
}

/// [`extract_archive`] on the engine `engine` answers, with the sink passed in.
#[allow(
    clippy::too_many_arguments,
    reason = "the command's own arguments plus its engine and sink"
)]
async fn extract_archive_on(
    engine: Result<&'static Operations, NotInstalled>,
    events: Arc<dyn OperationEventSink>,
    source_volume_id: String,
    archive_path: String,
    dest_volume_id: String,
    dest_path: String,
    landing: ExtractLanding,
    config: Option<VolumeCopyConfig>,
    initiator: Initiator,
) -> Result<WriteOperationStartResult, WriteOperationError> {
    // Before `install` there is no engine to start on: refuse, never write.
    let engine = engine.map_err(refuse_not_installed)?;
    let archive = wire_path::start_path(&archive_path)?;
    // A typed `..` resolves here, where the probes resolve it, so the engine gets none.
    let dest_path = wire_path::transfer_destination(&dest_volume_id, dest_path).await?;
    let started = engine
        .start_extract(
            events,
            VolumeId::from_wire(source_volume_id),
            archive.clone(),
            VolumeId::from_wire(dest_volume_id),
            dest_path,
            landing,
            config.unwrap_or_default(),
            initiator,
        )
        .await?;
    let operation_id = OperationId::from_wire(started.operation_id.as_str());
    // As a copy out of a promised drop's folder does (`volume_copy.rs`).
    let _ = crate::drop_in::folders::claim_for_operation(&operation_id, &[archive]);
    Ok(started)
}

/// What extracting the archive at `archive_path` would do, for the transfer dialog's Extract
/// mode. Every outcome is an answer, bounded in time, and none of them holds up a start: the
/// extract reads the archive itself.
#[tauri::command]
#[specta::specta]
pub async fn examine_archive(volume_id: String, archive_path: String) -> ArchiveExamination {
    let (Ok(engine), Ok(archive)) = (operations(), wire_path::start_path(&archive_path)) else {
        return ArchiveExamination::Unknown;
    };
    examine_within(engine, &EXAMINATIONS, EXAMINE_DEADLINE, volume_id, archive).await
}

/// [`examine_archive`] with its engine, its slots, and its deadline passed in.
async fn examine_within(
    engine: &'static Operations,
    slots: &'static BlockingBudget,
    deadline: Duration,
    volume_id: String,
    archive: AppPathBuf,
) -> ArchiveExamination {
    let Some(slot) = slots.try_hold() else {
        return ArchiveExamination::Unknown;
    };
    let looking = async move {
        // The slot goes back when the read ends, ❌ not when the dialog stops waiting for it.
        let _slot = slot;
        Ok(engine.examine_archive(&VolumeId::from_wire(volume_id), archive).await)
    };
    timeout_detached_typed(deadline, || (), |_| (), looking)
        .await
        .unwrap_or(ArchiveExamination::Unknown)
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;

    use cmdr_archive::test_fixtures::build_tar_gz;
    use cmdr_archive::{ArchiveVolume, format_for_name};
    use cmdr_fs::ignore_poison::IgnorePoison;
    use cmdr_fs::testing::wait_until_async;
    use cmdr_fs::volume::host::VolumeHost;
    use cmdr_fs::volume::{InMemoryVolume, RoutedKind, Volume};
    use cmdr_operations::testing::{CollectorEventSink, TestOperations, app_path_buf};

    use super::*;

    /// As a copy's start: refused with the generic failure, and nothing starts.
    #[tokio::test]
    async fn an_extract_before_install_is_refused() {
        static NEVER_INSTALLED: OnceLock<Operations> = OnceLock::new();
        let events = Arc::new(CollectorEventSink::new());
        let refused = extract_archive_on(
            crate::operations_host::operations_in(&NEVER_INSTALLED),
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            "root".to_string(),
            "/photos.zip".to_string(),
            "root".to_string(),
            "/out".to_string(),
            ExtractLanding::OwnFolder,
            None,
            Initiator::User,
        )
        .await;
        assert!(
            matches!(refused, Err(WriteOperationError::IoError { .. })),
            "{refused:?}"
        );
        assert!(events.settled.lock_ignore_poison().is_empty());
    }

    /// A read past its deadline answers `Unknown` and keeps its slot until it ends, so a drive
    /// that stopped answering costs as many threads as there are slots, however often the
    /// dialog opens.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_read_that_hangs_answers_unknown_and_keeps_its_slot() {
        static ONE: BlockingBudget = BlockingBudget::new(1);
        let engine: &'static TestOperations = Box::leak(Box::new(TestOperations::new()));
        let disk: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("Disk").with_local_fs_access());
        engine
            .volumes()
            .register(&VolumeId::from_wire("disk"), Arc::clone(&disk));
        let dir = crate::test_support::TestDir::new("examine-hang");
        let file = dir.join("photos.tar.gz");
        std::fs::write(&file, build_tar_gz(&[("a.txt", b"a")])).expect("write the archive");
        let at = app_path_buf(&file.display().to_string().replace('\\', "/"));
        let (release, held) = std::sync::mpsc::channel::<()>();
        let held = std::sync::Mutex::new(held);
        let format = format_for_name("photos.tar.gz").expect("a known name");
        let archive = ArchiveVolume::new_at(disk, at.clone(), format, VolumeHost::detached()).with_read_hook(Arc::new(
            move || {
                let _ = held.lock_ignore_poison().recv();
            },
        ));
        engine.volumes().route(&at, RoutedKind::Archive, Arc::new(archive));

        let ask = |deadline| examine_within(engine, &ONE, deadline, "disk".to_string(), at.clone());
        assert_eq!(ask(Duration::from_millis(50)).await, ArchiveExamination::Unknown);
        assert!(ONE.try_hold().is_none(), "the read is still going");
        assert_eq!(ask(Duration::from_secs(60)).await, ArchiveExamination::Unknown);

        drop(release);
        wait_until_async(Duration::from_secs(10), "the read ends", || ONE.try_hold().is_some()).await;
        let answer = ask(Duration::from_secs(60)).await;
        assert!(
            matches!(answer, ArchiveExamination::Ready { files: 1, .. }),
            "{answer:?}"
        );
    }
}

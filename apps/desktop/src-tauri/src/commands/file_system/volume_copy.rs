//! Tauri commands for cross-volume copy/move operations.
//!
//! These are pass-throughs: they take the operation's sink (`event_sink`) at the edge and hand
//! the whole routed transfer to `cmdr_operations::routing`, which owns the volume
//! and destination-path resolution and the archive forks. That split is what lets
//! a backend caller start the same transfer with its own injected sink.

use crate::commands::wire_path;
use crate::operations_host::{NotInstalled, event_sink, operations, refuse_not_installed};
use cmdr_fs::copy_filter::CopyFilter;
use cmdr_fs::name_filter::NameFilter;
use cmdr_fs::volume::ScanConflict;
use cmdr_fs::volume::VolumeId;
use cmdr_operations::{
    CONFLICT_CHECK_BUDGET, CompressEncryption, OperationEventSink, Operations, SourceItemInput, VolumeCopyConfig,
    VolumeScanError, WriteOperationError, WriteOperationStartResult,
};
use std::sync::Arc;
use tokio::time::Duration;

use cmdr_fs::deadline::{Deadline, timeout_detached_typed};
use cmdr_operation_log::types::{Initiator, OperationId};

/// Unified copy across volume types (local, MTP, extract out of a `.zip`).
/// Emits write-progress, write-complete, write-error, write-cancelled.
#[tauri::command]
#[specta::specta]
pub async fn copy_between_volumes(
    source_volume_id: String,
    source_paths: Vec<String>,
    dest_volume_id: String,
    dest_path: String,
    config: Option<VolumeCopyConfig>,
    initiator: Initiator,
) -> Result<WriteOperationStartResult, WriteOperationError> {
    let source_volume_id = VolumeId::from_wire(source_volume_id);
    let dest_volume_id = VolumeId::from_wire(dest_volume_id);
    let events: Arc<dyn OperationEventSink> = event_sink().map_err(refuse_not_installed)?;
    // Boxed to keep the dispatched future small (`commands/DETAILS.md` § "What a dispatch costs the main thread").
    Box::pin(copy_between_volumes_on(
        operations(),
        events,
        source_volume_id,
        source_paths,
        dest_volume_id,
        dest_path,
        config,
        initiator,
    ))
    .await
}

/// [`copy_between_volumes`] on the engine `engine` answers, with the sink passed in.
#[allow(
    clippy::too_many_arguments,
    reason = "the command's own arguments plus its engine and sink"
)]
async fn copy_between_volumes_on(
    engine: Result<&'static Operations, NotInstalled>,
    events: Arc<dyn OperationEventSink>,
    source_volume_id: VolumeId,
    source_paths: Vec<String>,
    dest_volume_id: VolumeId,
    dest_path: String,
    config: Option<VolumeCopyConfig>,
    initiator: Initiator,
) -> Result<WriteOperationStartResult, WriteOperationError> {
    // Before `install` there is no engine to start on: refuse, never write.
    let engine = engine.map_err(refuse_not_installed)?;
    // Read at the edge as app paths, like every start's rows: a `..` refuses.
    let sources = wire_path::start_paths(source_paths.iter().map(String::as_str))?;
    // A typed `..` resolves here, where the probes resolve it, so the engine gets none.
    let dest_path = wire_path::transfer_destination(&dest_volume_id, dest_path).await?;
    let started = engine
        .start_volume_copy(
            events,
            source_volume_id,
            sources.clone(),
            dest_volume_id,
            dest_path,
            config.unwrap_or_default(),
            initiator,
            // No source binding: the user picked these in the pane they are looking at.
            None,
        )
        .await?;
    let operation_id = OperationId::from_wire(started.operation_id.as_str());
    // A copy out of a promised drop's folder (a browser image) holds that folder until
    // it ends: `drop_in/folders.rs`. A no-op for every other copy.
    let _ = crate::drop_in::folders::claim_for_operation(&operation_id, &sources);
    Ok(started)
}

/// Unified move across volume types, and the window's ONE move door: the engine picks the
/// route (a local move runs the local engine, which renames within a filesystem and stages a
/// copy across one; the rest are same-volume, cross-volume, and both directions across a
/// `.zip` boundary), so the frontend sends the volumes and paths and nothing about an engine.
#[tauri::command]
#[specta::specta]
pub async fn move_between_volumes(
    source_volume_id: String,
    source_paths: Vec<String>,
    dest_volume_id: String,
    dest_path: String,
    config: Option<VolumeCopyConfig>,
    initiator: Initiator,
) -> Result<WriteOperationStartResult, WriteOperationError> {
    let source_volume_id = VolumeId::from_wire(source_volume_id);
    let dest_volume_id = VolumeId::from_wire(dest_volume_id);
    let events: Arc<dyn OperationEventSink> = event_sink().map_err(refuse_not_installed)?;
    // Boxed to keep the dispatched future small (`commands/DETAILS.md` § "What a dispatch costs the main thread").
    Box::pin(move_between_volumes_on(
        operations(),
        events,
        source_volume_id,
        source_paths,
        dest_volume_id,
        dest_path,
        config,
        initiator,
    ))
    .await
}

/// [`move_between_volumes`] on the engine `engine` answers, with the sink passed in.
#[allow(
    clippy::too_many_arguments,
    reason = "the command's own arguments plus its engine and sink"
)]
pub(crate) async fn move_between_volumes_on(
    engine: Result<&'static Operations, NotInstalled>,
    events: Arc<dyn OperationEventSink>,
    source_volume_id: VolumeId,
    source_paths: Vec<String>,
    dest_volume_id: VolumeId,
    dest_path: String,
    config: Option<VolumeCopyConfig>,
    initiator: Initiator,
) -> Result<WriteOperationStartResult, WriteOperationError> {
    // From the frontend's "Starting move operation" line to this one is the IPC hop (#1952).
    let (received, count) = (std::time::Instant::now(), source_paths.len());
    log::debug!("move command: received, paths: {count}");
    // Before `install` there is no engine to start on: refuse, never write.
    let engine = engine.map_err(refuse_not_installed)?;
    // Read at the edge as app paths, like every start's rows: a `..` refuses.
    let sources = wire_path::start_paths(source_paths.iter().map(String::as_str))?;
    let dest_path = wire_path::transfer_destination(&dest_volume_id, dest_path).await?;
    log::debug!("move command: paths read in {:.1?}", received.elapsed());
    let mut config = config.unwrap_or_default();
    if config.pastes_cut {
        // The same cut again after a stop goes on from there, as "Move the rest" does.
        let last = crate::clipboard::cut_paste::last_paste(&sources);
        config.landed_before.go_on_from(last);
    }
    let started = engine
        .start_volume_move(
            events,
            source_volume_id,
            sources.clone(),
            dest_volume_id,
            dest_path,
            config,
            initiator,
            // No source binding: the user picked these in the pane they are looking at.
            None,
        )
        .await?;
    log::debug!("move command: started {:.1?} after receipt", received.elapsed());
    let operation_id = OperationId::from_wire(started.operation_id.as_str());
    // The dialog's Move on a promised drop (`drop_in/folders.rs`), same as a copy.
    let _ = crate::drop_in::folders::claim_for_operation(&operation_id, &sources);
    // A paste of a cut: its end leaves the rest on the clipboard (`clipboard/cut_paste.rs`).
    let _ = crate::clipboard::cut_paste::claim_for_operation(&operation_id, &sources);
    Ok(started)
}

/// A rename that runs as a move on one volume: `source_path` moves into
/// `dest_path` under `new_name`. What the Move dialog confirms when F2 opens
/// it for a rename that copies (an S3 folder past the small-rename count,
/// `RenameValidityResult::by_move`). Same events as `move_between_volumes`.
#[tauri::command]
#[specta::specta]
pub async fn rename_by_move(
    volume_id: String,
    source_path: String,
    dest_path: String,
    new_name: String,
    config: Option<VolumeCopyConfig>,
    initiator: Initiator,
) -> Result<WriteOperationStartResult, WriteOperationError> {
    // Before `install` there is no engine to start on: refuse, never write.
    let engine = operations().map_err(refuse_not_installed)?;
    let events: Arc<dyn OperationEventSink> = event_sink().map_err(refuse_not_installed)?;
    engine
        .start_rename_by_move(
            events,
            VolumeId::from_wire(volume_id),
            vec![(wire_path::start_path(&source_path)?, new_name)],
            dest_path,
            config.unwrap_or_default(),
            initiator,
            // No source binding: the user picked it in the pane they are looking at.
            None,
        )
        .await
}

/// Compresses `source_paths` into a NEW zip at `dest_zip_path` on `dest_volume_id`.
/// Same events as `copy_between_volumes`. The destination may be LOCAL or REMOTE
/// (SMB/MTP).
///
/// `encryption`, when present, encrypts every entry with its password. It is its
/// own argument, ❌ never a `VolumeCopyConfig` field: the config is `Debug` and
/// rides retry recipes. ❌ Never log it; `CompressEncryption`'s `Debug` redacts.
#[tauri::command]
#[specta::specta]
#[allow(clippy::too_many_arguments, reason = "Tauri commands require top-level arguments")]
pub async fn compress_files(
    source_volume_id: String,
    source_paths: Vec<String>,
    dest_volume_id: String,
    dest_zip_path: String,
    config: Option<VolumeCopyConfig>,
    encryption: Option<CompressEncryption>,
    initiator: Initiator,
) -> Result<WriteOperationStartResult, WriteOperationError> {
    let source_volume_id = VolumeId::from_wire(source_volume_id);
    let dest_volume_id = VolumeId::from_wire(dest_volume_id);
    // Before `install` there is no engine to start on: refuse, never write.
    let engine = operations().map_err(refuse_not_installed)?;
    let events: Arc<dyn OperationEventSink> = event_sink().map_err(refuse_not_installed)?;
    // Read at the edge as app paths, like every start's rows: a `..` refuses.
    let sources = wire_path::start_paths(source_paths.iter().map(String::as_str))?;
    let dest_zip_path = wire_path::transfer_destination(&dest_volume_id, dest_zip_path).await?;
    let started = engine
        .start_volume_compress(
            events,
            source_volume_id,
            sources.clone(),
            dest_volume_id,
            dest_zip_path,
            config.unwrap_or_default(),
            encryption,
            initiator,
        )
        .await?;
    let operation_id = OperationId::from_wire(started.operation_id.as_str());
    // The dialog's Compress on a promised drop (`drop_in/folders.rs`), same as a copy.
    let _ = crate::drop_in::folders::claim_for_operation(&operation_id, &sources);
    Ok(started)
}

/// Whether the transfer dialog's destination folder takes writes, for the notice
/// under its path box. Resolved and anchored the way the copy op does it
/// (`resolve_dest_path` expands a local `~`), and bounded: a volume that isn't
/// registered (a phone nobody dialed) or doesn't answer in 2 s is `Unknown`, which
/// shows nothing. ❌ Never a refusal of its own: the transfer asks again before it
/// writes, and that answer is the one that refuses.
#[tauri::command]
#[specta::specta]
pub async fn destination_write_access(dest_volume_id: String, dest_path: String) -> cmdr_fs::volume::WriteAccess {
    let dest_volume_id = VolumeId::from_wire(dest_volume_id);
    use cmdr_fs::volume::WriteAccess;

    let Some(dest_volume) = super::path_checks::box_volume(&dest_volume_id, &dest_path).await else {
        return WriteAccess::Unknown;
    };
    // `resolve_dest_path`'s anchor, typed: a local `~` expands, and a trailing `/` goes.
    let expanded = if dest_volume.local_path().is_some() {
        cmdr_fs::tilde::expand_tilde(&dest_path)
    } else {
        dest_path
    };
    // Detached, like the scan: dropping a probe mid-round-trip wedges an MTP phone. A `..`
    // the person typed resolves the way the write's will, inside the same 2 s; a place
    // that names nothing on this volume shows nothing.
    timeout_detached_typed(
        Duration::from_secs(2),
        || WriteAccess::Unknown,
        |_| WriteAccess::Unknown,
        async move {
            let Ok((dest_volume, dest_path)) =
                wire_path::probed_destination(&dest_volume_id, dest_volume, &expanded).await
            else {
                return Ok::<_, WriteAccess>(WriteAccess::Unknown);
            };
            Ok::<_, WriteAccess>(dest_volume.write_access_at(&dest_path).await)
        },
    )
    .await
    .unwrap_or_else(|unknown| unknown)
}

/// The transfer dialog's destination when it starts with the place's own root
/// folder: both readings, for the warning under the path box. Paths are
/// server-side (`resolved`, `rootFolder`) or volume-relative (`stripped`, what
/// the box would hold instead). The rule: `cmdr_fs::volume::root_echo`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DestinationRootEcho {
    /// The server-side folder the place is rooted at (`/srv/data`).
    pub root_folder: String,
    /// Where the transfer goes as typed (`/srv/data/srv/data/photos`).
    pub resolved: String,
    /// The box's text with the repeated root folder taken off (`/photos`).
    pub stripped: String,
}

/// Whether the destination box's path repeats the place's own root folder, so
/// the dialog can warn. ❌ Never rewrites anything: the transfer still anchors
/// the path as typed (`resolve_dest_path`), because the doubled folder can be
/// real. `None` for an unregistered volume and for any path that reads one way.
#[tauri::command]
#[specta::specta]
pub async fn destination_root_echo(dest_volume_id: String, dest_path: String) -> Option<DestinationRootEcho> {
    let dest_volume_id = VolumeId::from_wire(dest_volume_id);
    let dest_volume = super::path_checks::box_volume(&dest_volume_id, &dest_path).await?;
    let echo = cmdr_fs::volume::root_echo(dest_volume.root(), &dest_path)?;
    Some(DestinationRootEcho {
        root_folder: echo.root_folder.wire().into_owned(),
        resolved: echo.resolved.wire().into_owned(),
        stripped: echo.stripped.wire().into_owned(),
    })
}

/// Checks which source items already exist at the destination. Returns conflict details for UI.
///
/// When `source_volume_id` and `source_paths` are both provided, each item's
/// `is_directory` and `size` are resolved authoritatively on the source volume
/// via one `get_metadata` per top-level path (see `stat_source_paths`: strictly
/// O(top-level items), never a subtree walk), overriding whatever the caller
/// passed in `source_items`. This lets the dialog classify dir-vs-dir collisions
/// as silent merges without the FE having to plumb per-item types. Callers that
/// don't pass the source volume keep the legacy name-only behavior.
///
/// A thin wrapper: the budgeted scan itself is
/// `Operations::scan_volume_for_conflicts_within`,
/// which is what a test hands a budget it can wait out.
#[tauri::command]
#[specta::specta]
pub async fn scan_volume_for_conflicts(
    // Minted by the dialog, so it can stop this check by id (`cancel_conflict_check`)
    // when it closes or its target changes, even before this call arrives.
    check_id: String,
    volume_id: String,
    source_items: Vec<SourceItemInput>,
    dest_path: String,
    source_volume_id: Option<String>,
    source_paths: Option<Vec<String>>,
    // The files a copy takes, by name: one it leaves out is no conflict. `None` takes all.
    only_files: Option<NameFilter>,
) -> Result<Vec<ScanConflict>, VolumeScanError> {
    let volume_id = VolumeId::from_wire(volume_id);
    let source_volume_id = source_volume_id.map(VolumeId::from_wire);
    // Before `install` no volume is registered, so the destination isn't found.
    let Ok(engine) = operations() else {
        return Err(VolumeScanError::DestinationVolumeNotFound { volume_id });
    };
    // The preview names the place the write will: a typed `..` resolves as the start's does.
    let dest_path = match wire_path::box_destination(&volume_id, &dest_path).await {
        Ok(Some(resolved)) => resolved,
        Ok(None) => dest_path,
        Err(refusal) => return Err(refusal.into_scan_error(dest_path)),
    };
    // The sources are only hints for the dialog (types and sizes, the self-collision
    // filter): a set the edge refuses (a `..` no pane sends) falls back to the
    // name-only check the caller's items already allow, ❌ never a failed scan.
    let source_paths = source_paths.and_then(|texts| wire_path::start_paths(texts.iter().map(String::as_str)).ok());
    engine
        .scan_volume_for_conflicts_within(
            Deadline::new(CONFLICT_CHECK_BUDGET),
            check_id,
            volume_id,
            source_items,
            dest_path,
            source_volume_id,
            source_paths,
        )
        .await
        .map(|conflicts| CopyFilter::of(&only_files.unwrap_or_default()).conflicts_it_meets(conflicts))
}

/// Stops the dialog's conflict check under `check_id`: the dialog closed, or its
/// target changed and a new check replaced it. A check still on its way stops
/// as it arrives.
#[tauri::command]
#[specta::specta]
pub fn cancel_conflict_check(check_id: String) {
    // Before `install` no check can be running.
    if let Ok(engine) = operations() {
        engine.cancel_conflict_check(&check_id);
    }
}

#[cfg(test)]
#[path = "destination_root_echo_test.rs"]
mod destination_root_echo_test;

#[cfg(test)]
mod tests {
    use cmdr_fs::volume::root_volume_id;
    use std::sync::{Arc, OnceLock};

    use crate::test_support::TestDir;
    use cmdr_operation_log::types::OperationId;
    use cmdr_operations::testing::CollectorEventSink;
    use cmdr_operations::{OperationEventSink, Operations, WriteOperationError};

    /// A copy started before the engine is installed is refused with the
    /// generic I/O failure the frontend already renders, and writes nothing.
    #[tokio::test]
    async fn a_copy_before_install_is_refused_and_writes_nothing() {
        static NEVER_INSTALLED: OnceLock<Operations> = OnceLock::new();
        let dir = TestDir::new("copy-before-install");
        let source = dir.join("a.txt");
        std::fs::write(&source, b"a").expect("write the source");
        let destination = dir.join("dest");
        std::fs::create_dir(&destination).expect("make the destination");
        let events = Arc::new(CollectorEventSink::new());

        let refused = super::copy_between_volumes_on(
            crate::operations_host::operations_in(&NEVER_INSTALLED),
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            root_volume_id(),
            vec![source.display().to_string()],
            root_volume_id(),
            destination.display().to_string(),
            None,
            cmdr_operation_log::types::Initiator::User,
        )
        .await;

        assert!(
            matches!(refused, Err(WriteOperationError::IoError { .. })),
            "refused with the generic I/O failure, got {refused:?}"
        );
        assert!(!destination.join("a.txt").exists(), "nothing was written");
        use cmdr_fs::ignore_poison::IgnorePoison;
        assert!(
            events.settled.lock_ignore_poison().is_empty() && events.errors.lock_ignore_poison().is_empty(),
            "no operation started, so nothing was emitted"
        );
    }

    /// A copy credits exactly the initiator the window stamped on it, and a person's own is
    /// `user`: the command decides nothing about provenance, the engine's row carries what it
    /// was handed.
    #[tokio::test]
    async fn a_copy_is_journaled_under_the_initiator_it_was_started_with() {
        use cmdr_operation_log::store::{open_read_connection, read_operation};
        use cmdr_operation_log::types::{ExecutionStatus, Initiator};
        use cmdr_operations::testing::TestOperationLog;

        /// The sent text for a native path: app paths take `/`, so a Windows `D:\a\b` goes as `D:/a/b`.
        fn app_text(path: &std::path::Path) -> String {
            path.display().to_string().replace('\\', "/")
        }
        let scratch = cmdr_fs::testing::scratch_root();
        crate::volume_registry::get_volume_manager().register_if_absent(
            &cmdr_fs::testing::test_volume_id("root"),
            Arc::new(cmdr_local::LocalVolume::local_folder(
                "Test root",
                scratch.ancestors().last().expect("an absolute path has a root"),
                crate::volume_host::host(),
            )),
        );
        for initiator in [Initiator::User, Initiator::Agent, Initiator::AiClient] {
            let log = TestOperationLog::new("copy-credits-initiator");
            let engine: &'static Operations =
                Box::leak(Box::new(crate::operations_host::test_engine_journaling_into(&log)));
            let dir = TestDir::new("copy-credits-initiator");
            let source = dir.join("a.txt");
            std::fs::write(&source, b"a").expect("write the source");
            let destination = dir.join("dest");
            std::fs::create_dir(&destination).expect("make the destination");

            let started = super::copy_between_volumes_on(
                Ok(engine),
                Arc::new(CollectorEventSink::new()),
                root_volume_id(),
                vec![app_text(&source)],
                root_volume_id(),
                app_text(&destination),
                None,
                initiator,
            )
            .await
            .expect("the copy starts");

            let db = log.db().to_path_buf();
            let op_id = started.operation_id.clone();
            crate::test_support::wait_until_async(std::time::Duration::from_secs(5), "the copy's row finishes", || {
                open_read_connection(&db)
                    .ok()
                    .and_then(|c| read_operation(&c, &OperationId::from_wire(&op_id)).ok().flatten())
                    .is_some_and(|row| row.execution_status != ExecutionStatus::Running)
            })
            .await;
            let row = read_operation(
                &open_read_connection(log.db()).expect("read"),
                &OperationId::from_wire(&started.operation_id),
            )
            .expect("read")
            .expect("the copy journaled a row");
            assert_eq!(row.initiator, initiator);
        }
    }
}

//! Copy, move, delete, and trash, their scan preview, and the questions a running
//! transfer asks (`commands/file_system/{write_ops,volume_copy}.rs` and
//! `commands/volumes.rs`'s `get_volume_space` in the app).

use std::sync::Arc;

use cmdr_fs::app_path::{AppPathBuf, PathArithmetic};
use cmdr_fs::copy_filter::CopyFilter;
use cmdr_fs::deadline::{Deadline, TimedOut};
use cmdr_fs::name_filter::NameFilter;
use cmdr_fs::volume::{LeftOutFiles, SpaceInfo, VolumeError, VolumeId, WriteAccess, anchor_at_root};
use cmdr_operation_log::rollback::VolumeLookup;
use cmdr_operation_log::types::{Initiator, OperationId};
use cmdr_operations::{
    CONFLICT_CHECK_BUDGET, ConflictId, ConflictResolution, ConflictResolutionOutcome, HomeFolderAction,
    LockedSourcesAnswer, LockedSourcesAnswerOutcome, ScanPreviewPurpose, SourceItemInput, SourcesGoneAnswerOutcome,
    TrashRoutingAnswer, UnopenableArchiveAnswer, UnopenableArchiveAnswerOutcome, VolumeCopyConfig, VolumeScanError,
    WriteOperationConfig, WriteOperationError,
};
use serde::Deserialize;
use serde_json::Value;

use super::super::DemoOperations;
use super::super::sinks::DemoScanPreviewSink;
use super::OperationIdArgs;
use crate::invoke::{answer, ok, parse};

pub(super) const NAMES: &[&str] = &[
    "copy_between_volumes",
    "move_between_volumes",
    "delete_files",
    "trash_files",
    "trash_routing_for_paths",
    "check_home_folder_guard",
    "cancel_write_operation",
    "start_scan_preview",
    "cancel_scan_preview",
    "scan_volume_for_conflicts",
    "cancel_conflict_check",
    "destination_write_access",
    "edited_destination",
    "resolve_write_conflict",
    "continue_without_gone_sources",
    "answer_locked_sources",
    "answer_unopenable_archive",
    "get_volume_space",
];

impl DemoOperations {
    pub(super) async fn transfers(&self, command: &str, args: Value) -> Result<Value, Value> {
        let e = &self.engine;
        match command {
            "copy_between_volumes" => {
                let a: TransferArgs = parse(command, args)?;
                let (sources, dest_path) = match self.transfer_ends(&a).await {
                    Ok(ends) => ends,
                    Err(refused) => return answer(Err::<(), _>(refused)),
                };
                answer(
                    e.start_volume_copy(
                        self.op_sink(),
                        a.source_volume_id,
                        sources,
                        a.dest_volume_id,
                        dest_path,
                        a.config.unwrap_or_default(),
                        a.initiator,
                        None,
                    )
                    .await,
                )
            }
            "move_between_volumes" => {
                let a: TransferArgs = parse(command, args)?;
                let (sources, dest_path) = match self.transfer_ends(&a).await {
                    Ok(ends) => ends,
                    Err(refused) => return answer(Err::<(), _>(refused)),
                };
                answer(
                    e.start_volume_move(
                        self.op_sink(),
                        a.source_volume_id,
                        sources,
                        a.dest_volume_id,
                        dest_path,
                        a.config.unwrap_or_default(),
                        a.initiator,
                        None,
                    )
                    .await,
                )
            }
            "delete_files" => {
                let a: DeleteArgs = parse(command, args)?;
                let sources = match self.wire_paths(&a.sources) {
                    Ok(sources) => sources,
                    Err(refused) => return answer(Err::<(), _>(refused)),
                };
                answer(
                    e.delete_files_start(
                        self.op_sink(),
                        sources,
                        a.config.unwrap_or_default(),
                        a.volume_id,
                        a.initiator,
                        None,
                    )
                    .await,
                )
            }
            // The engine refuses it typed: the OS trash needs the local disk.
            "trash_files" => {
                let a: TrashArgs = parse(command, args)?;
                let sources = match self.wire_paths(&a.sources) {
                    Ok(sources) => sources,
                    Err(refused) => return answer(Err::<(), _>(refused)),
                };
                answer(
                    e.trash_files_start(
                        self.op_sink(),
                        sources,
                        a.item_sizes,
                        a.config.unwrap_or_default(),
                        a.initiator,
                        None,
                    )
                    .await,
                )
            }
            // No cloud folder holds anything online-only here: the trash answer, as
            // the desktop's timeout default is.
            "trash_routing_for_paths" => ok(TrashRoutingAnswer::TRASH),
            "check_home_folder_guard" => {
                let a: HomeFolderGuardArgs = parse(command, args)?;
                let volume_id = a.volume_id.unwrap_or_else(|| self.volume_id.clone());
                // A row the page can't have sent is refused as the guard's own answer.
                match self.wire_paths(&a.sources) {
                    Ok(sources) => ok(e.home_folder_guard(&volume_id, &sources, a.action)),
                    Err(refused) => ok(Some(refused)),
                }
            }
            "cancel_write_operation" => {
                let a: CancelArgs = parse(command, args)?;
                e.cancel_write_operation(&OperationId::from_wire(a.operation_id), a.rollback);
                Ok(Value::Null)
            }
            "start_scan_preview" => {
                let a: ScanPreviewArgs = parse(command, args)?;
                let volume_id = a.source_volume_id.unwrap_or_else(|| self.volume_id.clone());
                answer(
                    e.start_scan_preview(
                        Arc::new(DemoScanPreviewSink {
                            sink: Arc::clone(&self.sink),
                        }),
                        a.preview_id,
                        // A row the page can't have sent has nothing to preview; the start refuses it.
                        a.sources.iter().filter_map(|text| self.wire_path(text).ok()).collect(),
                        volume_id,
                        a.progress_interval_ms.unwrap_or(500),
                        a.purpose,
                        LeftOutFiles::of_copy(a.os_junk_files.unwrap_or_default(), &a.only_files.unwrap_or_default()),
                    )
                    .await,
                )
            }
            "cancel_scan_preview" => {
                let a: PreviewIdArgs = parse(command, args)?;
                e.cancel_scan_preview(&a.preview_id);
                Ok(Value::Null)
            }
            "cancel_conflict_check" => {
                let a: CheckIdArgs = parse(command, args)?;
                e.cancel_conflict_check(&a.check_id);
                Ok(Value::Null)
            }
            "scan_volume_for_conflicts" => {
                let a: ConflictScanArgs = parse(command, args)?;
                let dest_path = match self.box_destination(&a.volume_id, &a.dest_path).await {
                    Ok(Some(resolved)) => resolved.wire().into_owned(),
                    Ok(None) => a.dest_path,
                    Err(_) => {
                        return answer(Err::<(), _>(VolumeScanError::Volume {
                            error: VolumeError::NotFound(a.dest_path),
                        }));
                    }
                };
                answer(
                    e.scan_volume_for_conflicts_within(
                        Deadline::new(CONFLICT_CHECK_BUDGET),
                        a.check_id,
                        a.volume_id,
                        a.source_items,
                        dest_path,
                        a.source_volume_id,
                        a.source_paths.and_then(|texts| self.wire_paths(&texts).ok()),
                    )
                    .await
                    .map(|conflicts| CopyFilter::of(&a.only_files.unwrap_or_default()).conflicts_it_meets(conflicts)),
                )
            }
            // The desktop's `edited_destination`: the box's text back to its address.
            "edited_destination" => {
                let a: EditedDestinationArgs = parse(command, args)?;
                let sources: Vec<cmdr_fs::app_path::AppNameBuf> = a
                    .source_paths
                    .iter()
                    .filter_map(|path| self.wire_mutation_path(path).ok())
                    .filter_map(|path| path.file_name().map(ToOwned::to_owned))
                    .collect();
                let sources: Vec<_> = sources.iter().map(cmdr_fs::app_path::AppNameBuf::as_app_name).collect();
                ok(cmdr_fs::app_path::edited_address(
                    &a.prefill,
                    &a.edited,
                    &sources,
                    cmdr_fs::typed_path::namer_of(&a.edited),
                ))
            }
            "destination_write_access" => {
                let a: DestArgs = parse(command, args)?;
                let Some(volume) = self.volumes.get(&a.dest_volume_id) else {
                    return ok(WriteAccess::Unknown);
                };
                // With no `..`, the desktop's `resolve_dest_path` with no `~` to expand (the volume
                // has no local path); a box naming no place on the volume has no known access.
                let dest = match self.box_destination(&a.dest_volume_id, &a.dest_path).await {
                    Ok(Some(resolved)) => Some(resolved),
                    Ok(None) => anchor_at_root(volume.root(), &a.dest_path).ok(),
                    Err(_) => None,
                };
                match dest {
                    Some(dest) => ok(volume.write_access_at(&dest).await),
                    None => ok(WriteAccess::Unknown),
                }
            }
            "resolve_write_conflict" => {
                let a: ResolveConflictArgs = parse(command, args)?;
                let outcome: ConflictResolutionOutcome = e.resolve_write_conflict(
                    &OperationId::from_wire(a.operation_id),
                    a.conflict_id,
                    a.resolution,
                    a.apply_to_all,
                );
                ok(outcome)
            }
            "continue_without_gone_sources" => {
                let a: OperationIdArgs = parse(command, args)?;
                let outcome: SourcesGoneAnswerOutcome =
                    e.continue_without_gone_sources(&OperationId::from_wire(a.operation_id));
                ok(outcome)
            }
            "answer_locked_sources" => {
                let a: LockedArgs = parse(command, args)?;
                let outcome: LockedSourcesAnswerOutcome =
                    e.answer_locked_sources(&OperationId::from_wire(a.operation_id), a.answer);
                ok(outcome)
            }
            "answer_unopenable_archive" => {
                let a: UnopenableArchiveArgs = parse(command, args)?;
                let outcome: UnopenableArchiveAnswerOutcome =
                    e.answer_unopenable_archive(&OperationId::from_wire(a.operation_id), a.answer);
                ok(outcome)
            }
            // The page has one volume, so every path's space is its space.
            "get_volume_space" => {
                let _: PathArgs = parse(command, args)?;
                let space: Option<SpaceInfo> = self.volume.get_space_info().await.ok();
                ok(TimedOut {
                    data: space,
                    timed_out: false,
                })
            }
            other => Err(Value::String(format!("the demo doesn't answer `{other}`"))),
        }
    }

    /// A copy or move's two ends as the engine takes them: the sources as the rows they are, and
    /// the destination box with a typed `..` resolved.
    async fn transfer_ends(&self, args: &TransferArgs) -> Result<(Vec<AppPathBuf>, String), WriteOperationError> {
        let sources = self.wire_paths(&args.source_paths)?;
        let dest_path = self.transfer_destination(&args.dest_volume_id, &args.dest_path).await?;
        Ok((sources, dest_path))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TransferArgs {
    #[serde(with = "cmdr_fs::volume::stored_volume_id")]
    source_volume_id: VolumeId,
    source_paths: Vec<String>,
    #[serde(with = "cmdr_fs::volume::stored_volume_id")]
    dest_volume_id: VolumeId,
    dest_path: String,
    config: Option<VolumeCopyConfig>,
    initiator: Initiator,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteArgs {
    sources: Vec<String>,
    #[serde(default, with = "cmdr_fs::volume::stored_volume_id::option")]
    volume_id: Option<VolumeId>,
    config: Option<WriteOperationConfig>,
    initiator: Initiator,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrashArgs {
    sources: Vec<String>,
    item_sizes: Option<Vec<u64>>,
    config: Option<WriteOperationConfig>,
    initiator: Initiator,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CancelArgs {
    operation_id: String,
    rollback: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScanPreviewArgs {
    preview_id: String,
    sources: Vec<String>,
    #[serde(default, with = "cmdr_fs::volume::stored_volume_id::option")]
    source_volume_id: Option<VolumeId>,
    progress_interval_ms: Option<u64>,
    purpose: ScanPreviewPurpose,
    // The page sends `null` for a choice nobody made, as the desktop's commands take it.
    os_junk_files: Option<cmdr_fs::os_junk_files::OsJunkFiles>,
    only_files: Option<NameFilter>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HomeFolderGuardArgs {
    sources: Vec<String>,
    #[serde(default, with = "cmdr_fs::volume::stored_volume_id::option")]
    volume_id: Option<VolumeId>,
    action: HomeFolderAction,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviewIdArgs {
    preview_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConflictScanArgs {
    check_id: String,
    #[serde(with = "cmdr_fs::volume::stored_volume_id")]
    volume_id: VolumeId,
    source_items: Vec<SourceItemInput>,
    dest_path: String,
    #[serde(default, with = "cmdr_fs::volume::stored_volume_id::option")]
    source_volume_id: Option<VolumeId>,
    source_paths: Option<Vec<String>>,
    only_files: Option<NameFilter>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckIdArgs {
    check_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EditedDestinationArgs {
    prefill: String,
    edited: String,
    source_paths: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DestArgs {
    #[serde(with = "cmdr_fs::volume::stored_volume_id")]
    dest_volume_id: VolumeId,
    dest_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResolveConflictArgs {
    operation_id: String,
    conflict_id: ConflictId,
    resolution: ConflictResolution,
    apply_to_all: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LockedArgs {
    operation_id: String,
    answer: LockedSourcesAnswer,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnopenableArchiveArgs {
    operation_id: String,
    answer: UnopenableArchiveAnswer,
}

#[derive(Deserialize)]
struct PathArgs {
    #[serde(rename = "path")]
    _path: String,
}

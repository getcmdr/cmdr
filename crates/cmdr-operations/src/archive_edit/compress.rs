//! Fresh zip and 7z routing. The managed seedless creator owns creation; existing
//! zip mutation continues through the archive mutator's separate routes.

use cmdr_fs::app_path::AppPathBuf;
use std::sync::Arc;

use super::super::OperationEventSink;
use super::super::look_alike::{LookAlike, folder_and_name, look_alike_in, spelled_new_path_at};
use super::super::transfer::volume::{PathRole, failed_path_text, map_volume_error};
use super::super::types::{CompressSettings, ConflictResolution, WriteOperationError, WriteOperationStartResult};
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_fs::volume::Volume;

/// Picks the concrete remote spelling that the overwrite warning referred to.
/// One equivalent spelling is the target; several are ambiguous and refused.
pub(super) async fn archive_landing(
    parent: &dyn Volume,
    target: AppPathBuf,
) -> Result<(AppPathBuf, bool), WriteOperationError> {
    if parent.exists(&target).await {
        return Ok((target, true));
    }
    // Split by the app path: on Windows `Path` read a POSIX server's `a\b.zip` as `b.zip`
    // in `a`, so a look-alike there was the archive the compress replaced.
    let Some((dir, name)) = folder_and_name(&target) else {
        return Ok((target, false));
    };
    match look_alike_in(parent, dir, &name).await {
        Ok(LookAlike::None) => Ok((spelled_new_path_at(parent, &target).unwrap_or(target), false)),
        // The look-alike's own name in the folder, joined as its listing spelled it.
        Ok(LookAlike::One(entry)) => Ok((
            crate::wire_paths::app_child(dir, &entry.name.wire()).unwrap_or_else(|_| entry.path.clone()),
            true,
        )),
        Ok(LookAlike::Several) => Err(WriteOperationError::DestinationExists {
            path: failed_path_text(&target),
        }),
        Err(error) => Err(map_volume_error(
            &failed_path_text(&target),
            PathRole::Destination,
            error,
        )),
    }
}

impl crate::Operations {
    /// Starts one managed fresh compression that keeps OS junk files, for the
    /// tests. The app starts through [`Self::compress_start_leaving_out`].
    #[cfg(any(test, feature = "testing"))]
    #[allow(
        clippy::too_many_arguments,
        reason = "command seam carries both endpoints, operation settings, preview ownership, and provenance"
    )]
    pub(crate) async fn compress_start(
        &self,
        events: Arc<dyn OperationEventSink>,
        source_volume: Arc<dyn Volume>,
        source_paths: Vec<std::path::PathBuf>,
        dest_zip_full_path: std::path::PathBuf,
        parent_volume_id: String,
        conflict: ConflictResolution,
        progress_interval_ms: u64,
        compression_level: Option<i64>,
        preview_id: Option<String>,
        initiator: cmdr_operation_log::types::Initiator,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        self.compress_start_leaving_out(
            events,
            source_volume,
            // A test hands its paths as `std::path` values, read as the app paths they name.
            crate::testing::app_paths_of(&source_paths),
            crate::testing::app_path_of(&dest_zip_full_path),
            parent_volume_id,
            conflict,
            progress_interval_ms,
            CompressSettings {
                level: compression_level,
                ..CompressSettings::default()
            },
            preview_id,
            initiator,
            OsJunkFiles::Include,
            None,
        )
        .await
    }

    /// Starts one managed fresh compression. Nothing at the destination changes
    /// until the producer has closed, byte counts agree, and the staged ZIP parses.
    ///
    /// `settings` carries the deflate level and, when the person set one, the
    /// password every entry is encrypted with (`types::ArchivePassword`).
    ///
    /// `os_junk` says whether to leave out OS junk files below the
    /// selection; on a Mac, with them every `__MACOSX` sidecar the zip would
    /// otherwise carry, which a person on another system sees as the same clutter
    /// (#314, #1305, `OsJunkFiles::leaves_out_apple_double_sidecars`).
    ///
    /// `answers` are an agent's (`types::StartAnswers`): the clash policy is held
    /// to them, and the plan walk leaves out what the host protects.
    #[allow(
        clippy::too_many_arguments,
        reason = "command seam carries both endpoints, operation settings, preview ownership, and provenance"
    )]
    pub(crate) async fn compress_start_leaving_out(
        &self,
        events: Arc<dyn OperationEventSink>,
        source_volume: Arc<dyn Volume>,
        source_paths: Vec<AppPathBuf>,
        dest_zip_full_path: AppPathBuf,
        parent_volume_id: String,
        conflict: ConflictResolution,
        progress_interval_ms: u64,
        settings: CompressSettings,
        preview_id: Option<String>,
        initiator: cmdr_operation_log::types::Initiator,
        os_junk: OsJunkFiles,
        answers: Option<crate::types::StartAnswers>,
    ) -> Result<WriteOperationStartResult, WriteOperationError> {
        // An agent's answers decide the clash policy, ❌ never the caller's
        // (`WriteOperationConfig::held_to_its_answers`).
        let conflict = answers.as_ref().map_or(conflict, |answers| answers.on_clash.policy());
        // The name decides the format: `.zip` or `.7z`. The caller's settings
        // never do, so a `.7z` can't be written as a zip or the other way round.
        let settings = CompressSettings {
            format: super::routing::creatable_format(&dest_zip_full_path)?,
            ..settings
        };
        // Plain `get`: the `.zip` file itself is a plain file on its parent drive.
        let (dest_zip_full_path, existed) = match self.host().volumes().get(&parent_volume_id) {
            Some(parent) if !parent.supports_local_fs_access() => {
                archive_landing(parent.as_ref(), dest_zip_full_path).await?
            }
            Some(parent) => {
                let existed = parent.exists(&dest_zip_full_path).await;
                (dest_zip_full_path, existed)
            }
            None => {
                // An unregistered parent is the local disk: asked at the native path.
                let probe_path = dest_zip_full_path.native_if_any();
                let existed = self
                    .host()
                    .runtime()
                    .spawn_blocking(move || {
                        probe_path.is_some_and(|path| cmdr_fs::disk::symlink_metadata(path).is_ok())
                    })
                    .await
                    .map_err(|error| WriteOperationError::IoError {
                        path: failed_path_text(&dest_zip_full_path),
                        message: error.to_string().into(),
                    })?;
                (dest_zip_full_path, existed)
            }
        };
        // A fresh archive over one that's there ends the undo (`ArchiveOverwrite`): the old bytes
        // are gone. An operation told it's fully rollbackable refuses before it writes a byte.
        if existed && answers.as_ref().is_some_and(|answers| answers.requires_rollbackable) {
            return Err(WriteOperationError::DestinationExists {
                path: failed_path_text(&dest_zip_full_path),
            });
        }
        super::fresh_compress::start(
            self,
            events,
            source_volume,
            source_paths,
            dest_zip_full_path,
            parent_volume_id,
            conflict,
            progress_interval_ms,
            settings,
            preview_id,
            !existed,
            initiator,
            os_junk,
            answers,
        )
        .await
    }
}

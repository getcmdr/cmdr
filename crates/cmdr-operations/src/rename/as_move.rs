//! A single rename whose entry copies (`Volume::rename_work`), or a confirmed replace of a file,
//! run as a background move. `../DETAILS.md` § "Renames that run as moves".

use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::log_private::LogPrivate;
use cmdr_operation_log::types::Initiator;

use super::app_name_of;
use crate::mutation_error::MutationError;
use crate::target_names::FolderClash;
use crate::types::{ConflictResolution, StartAnswers, VolumeCopyConfig};

/// Starts the background move a rename that copies runs as
/// (`routing/renames.rs`): `from` moves into `to`'s folder under `to`'s name. A
/// confirmed replace (`force`) runs under Overwrite.
///
/// Anything else meets a clash only by a race, since the name was checked free just
/// above. A person's then asks, and a folder merges, as their moves do. ❗ An agent's
/// answers for itself (`StartAnswers`): nobody may be there to ask, so what met the taken
/// name stays where it is, and two folders never merge, `force` or not.
pub(super) async fn start_rename_as_move(
    engine: &crate::Operations,
    from: &AppPath,
    to: &AppPath,
    force: bool,
    volume_id: &str,
    initiator: Initiator,
) -> Result<(), MutationError> {
    let events = engine
        .host()
        .operation_sink()
        .ok_or_else(|| MutationError::Unexpected {
            detail: "the operation manager isn't ready to start a move".into(),
        })?;
    let parent = to.parent().ok_or(MutationError::CantRenameVolumeRoot)?;
    let by_agent = initiator != Initiator::User;
    let config = VolumeCopyConfig {
        conflict_resolution: if force {
            ConflictResolution::Overwrite
        } else {
            ConflictResolution::Stop
        },
        answers: (by_agent && !force).then(StartAnswers::skipping_clashes),
        ..VolumeCopyConfig::default()
    }
    .held_to_its_answers();
    let folder_clash = if by_agent {
        FolderClash::Skip
    } else {
        FolderClash::Merge
    };
    engine
        .start_renames_by_move(
            events,
            volume_id.to_string(),
            vec![(from.to_owned(), app_name_of(to))],
            parent.wire().into_owned(),
            config,
            folder_clash,
            initiator,
            None,
        )
        .await
        .map(|started| {
            log::info!(
                target: "volume",
                "rename of {} runs as move {} on '{volume_id}'",
                LogPrivate::path(from),
                started.operation_id
            );
        })
        .map_err(|e| MutationError::Unexpected {
            detail: cmdr_fs::error_detail::ErrorDetail::after("the move a rename runs as couldn't start: ", e),
        })
}

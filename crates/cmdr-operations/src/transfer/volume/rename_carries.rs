//! What an agent's rename on one volume would take along or tear apart, walked and refused before
//! anything moves (`crate::carried_protected`).

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::Volume;

use super::super::volume_outage::through_outages;
use super::transfer_error::{PathRole, PathedVolumeError, WriteFailure};
use crate::carried_protected::{Walking, carried_on};
use crate::host::ProtectedEntries;
use crate::state::WriteOperationState;
use crate::types::AgreedGround;

/// Refuses an agent's one-call renames that would carry a protected entry nobody agreed to: a
/// rename takes a folder whole. A folder it can't list fails closed, as that folder's own read
/// failure. A person's move asks nothing.
pub(super) async fn refuse_what_a_rename_carries(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    sources: &[AppPathBuf],
    dest_path: &AppPath,
) -> Result<(), WriteFailure> {
    match state.rename_must_not_carry() {
        Some((protected, agreed)) => refuse_outside(protected, agreed, state, volume, sources, dest_path).await,
        None => Ok(()),
    }
}

/// Refuses an agent's RENAME by copy (a move under new names) that would split a folder: the copy
/// leaves a protected entry out, so half the folder would have the new name and half the old one.
/// A plain move by copy has two places to split between, and says what stayed.
///
/// What the person agreed to carry doesn't count, since the copy leaves an entry that's protected
/// where it sits behind whatever anyone agreed to. What they agreed to land does.
pub(super) async fn refuse_a_split_rename(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    sources: &[AppPathBuf],
    dest_path: &AppPath,
) -> Result<(), WriteFailure> {
    let Some((protected, agreed)) = state.rename_must_not_carry() else {
        return Ok(());
    };
    if state.target_names.is_empty() {
        return Ok(());
    }
    let landing_only = AgreedGround {
        carried: Vec::new(),
        landing: agreed.landing.clone(),
    };
    refuse_outside(protected, &landing_only, state, volume, sources, dest_path).await
}

async fn refuse_outside(
    protected: &dyn ProtectedEntries,
    agreed: &AgreedGround,
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    sources: &[AppPathBuf],
    dest_path: &AppPath,
) -> Result<(), WriteFailure> {
    let walk = || async {
        carried_on(
            volume.as_ref(),
            protected,
            Walking::Against(agreed),
            sources,
            dest_path,
            &state.target_names,
        )
        .await
        .map_err(|(path, e)| PathedVolumeError::new(PathRole::Source, &path, e))
    };
    // Reads only, so a share that drops under it is waited for and walked again.
    let carried = through_outages(state, &[volume], walk)
        .await
        .map_err(WriteFailure::from)?;
    match carried.into_iter().next() {
        Some(carried) => Err(WriteFailure::synthetic(carried.refusal())),
        None => Ok(()),
    }
}

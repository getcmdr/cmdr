//! Trying again when something else holds an original this operation set aside, as it goes
//! back to its name: another app has it open, a scanner reads it, a server is still closing
//! it. Most of those let go within a second.
//!
//! The waits are the undo's ([`InUseWaits`], `crates/cmdr-operation-log/DETAILS.md` § "An item
//! something else holds"). **One allowance for the whole operation** ([`PutBackWaits`] on its
//! state, shared with a synchronize run's parts), so a thousand held files wait no longer
//! than two.
//!
//! ❗ **What a stop means here.** A cancel is what sends most originals home, so a wind-down
//! that began with one still waits. A stop that arrives DURING a wait ends it at once, and so
//! does one that arrives while the operation is winding down already; no later original of the
//! operation waits then either. Each is still tried once.
//!
//! ❌ Never a forced rename: whatever took the name during the wait stays, and so does the
//! original, at its aside.

use std::io;
use std::path::Path;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::volume::{Volume, VolumeError};
use cmdr_operation_log::rollback::InUseWaits;

use super::operation_intent::OperationIntent;
use super::put_back_waits::PutBackWaits;
use super::state::WriteOperationState;

/// Whether the wait that began while the intent read `began` has to end now.
fn stops(state: &WriteOperationState, began: OperationIntent) -> bool {
    state.put_back_waits.is_over() || state.backend_abort.is_cancelled() || state.intent().load() != began
}

/// Whether `e` says something else holds the original right now.
pub(super) fn is_in_use(e: &io::Error) -> bool {
    OsErrorClass::of_io(e).is_some_and(OsErrorClass::is_in_use)
}

/// The rename that gives a local original its name back, or a ` (recovered)` one, refusing
/// whatever stands there. Tried again while something else holds the original; blocks between
/// the tries, so it belongs on the blocking thread the local engine runs on.
pub(super) fn put_back_local(state: &WriteOperationState, aside: &Path, name: &Path) -> io::Result<()> {
    let waits = &state.put_back_waits;
    let mut retries = 0;
    loop {
        let result = try_local(waits, retries, aside, name);
        let Err(e) = &result else { return result };
        if !is_in_use(e) {
            return result;
        }
        let Some(wait) = waits.next(retries) else { return result };
        retries += 1;
        let began = state.intent().load();
        if !InUseWaits::block_quietly(wait, &|| stops(state, began)) {
            waits.end();
        }
    }
}

#[cfg_attr(
    not(test),
    allow(unused_variables, reason = "only the test script reads which try it is")
)]
fn try_local(waits: &PutBackWaits, tried: usize, aside: &Path, name: &Path) -> io::Result<()> {
    #[cfg(test)]
    if let Some(refusal) = waits.scripted(tried) {
        return Err(refusal);
    }
    crate::local_disk::rename_exclusive(aside, name)
}

/// [`put_back_local`] for an original on a volume, awaiting between the tries. Only a refusal
/// that says "in use" is tried again: a lost connection is the caller's to settle, since the
/// server may have performed that rename.
pub(super) async fn put_back_on_volume(
    state: &WriteOperationState,
    volume: &dyn Volume,
    aside: &AppPath,
    name: &AppPath,
) -> Result<(), VolumeError> {
    let waits = &state.put_back_waits;
    let mut retries = 0;
    loop {
        let result = volume.rename(aside, name, false).await;
        if !result.as_ref().is_err_and(VolumeError::is_in_use) {
            return result;
        }
        let Some(wait) = waits.next(retries) else { return result };
        retries += 1;
        let began = state.intent().load();
        if !InUseWaits::wait_quietly(wait, &|| stops(state, began)).await {
            waits.end();
        }
    }
}

#[cfg(test)]
#[path = "put_back_tests.rs"]
mod tests;

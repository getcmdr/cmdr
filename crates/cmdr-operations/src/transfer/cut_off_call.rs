//! One volume call whose reply the transport cut off, settled from what the
//! volume shows once it's back: a same-volume move's rename
//! (`volume/cut_off_rename.rs`) and an instant op's rename, new folder, or new
//! file (`../instant_outage.rs`).
//!
//! **The ambiguity.** A share drops while the call is on the wire, and its reply
//! is lost with the session. The server may have performed it or never seen
//! it, and only the volume can say which.
//!
//! **The loop.** The call runs. A refusal (anything that isn't a
//! [`VolumeError::transport_fault`]) ends it at once with that answer. A cut-off
//! waits for the share (`volume_outage.rs`, the same wait every transfer step
//! takes: its budget, Cancel, Pause, and the lane's shared record), then asks
//! the caller's `settle` what the volume shows. A caller no transfer probe
//! speaks for (an instant op) hands an `announce`, which hears the wait start
//! and end, so the UI can say what it's waiting for.
//!
//! - [`Settled::Landed`]: the call happened. Done, ❌ never run again.
//! - [`Settled::RunAgain`]: nothing shows it happened, and the caller has made
//!   sure a second run can only do what the first didn't (a `force = false`
//!   rename, a create that refuses a taken name), or say truthfully why not.
//! - A look the share cuts off again: wait again, within the call's one
//!   [`WaitBudget`].
//! - A look the share answers with a refusal: nothing proves the call either
//!   way, so it ends with that answer, ❌ never a guess.
//!
//! ❌ Never decide from timing: only the volume's typed answers count.

use std::future::Future;
use std::sync::Arc;

use super::super::state::WriteOperationState;
use super::retry::WaitBudget;
use super::volume_outage::{
    OutageAnnounce, OutageEnd, StartedOn, cancelled, run_again, wait_after_failure, wait_after_failure_announced,
};
use cmdr_fs::volume::{Volume, VolumeError};

/// What the volume shows about a call the transport cut off, once it's back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Settled {
    /// The call happened before its reply was lost.
    Landed,
    /// Nothing shows it happened: run it again.
    RunAgain,
}

/// Why [`ride_out_drops`] ended without the call landing: the error to report,
/// and how the wait ended. A refusal, of the call or of a look, ends as
/// [`OutageEnd::NotWaitable`], so a caller that words a lost connection
/// (`volume_outage::lost_connection`) finds none in it.
#[derive(Debug)]
pub(crate) struct CutOff {
    pub(crate) error: VolumeError,
    pub(crate) ended: OutageEnd,
    /// Nobody knows whether the call happened: the transport cut it off, and nothing settled it.
    pub(crate) in_doubt: bool,
}

/// Runs `call` on `volume`, riding out a dropped session: a call the transport
/// cut off waits for the volume, then `settle` says whether it happened.
/// `announce`, when given, hears each wait start and end (module docs).
///
/// A call that ends with nobody knowing what it did is something the operation can't account for.
pub(crate) async fn ride_out_drops<C, CF, S, SF>(
    state: &Arc<WriteOperationState>,
    volume: &Arc<dyn Volume>,
    announce: Option<&OutageAnnounce<'_>>,
    mut call: C,
    mut settle: S,
) -> Result<(), CutOff>
where
    C: FnMut() -> CF,
    CF: Future<Output = Result<(), VolumeError>>,
    S: FnMut() -> SF,
    SF: Future<Output = Result<Settled, VolumeError>>,
{
    let volumes = [volume];
    let budget = WaitBudget::for_one_call();
    let stopped = || {
        state.endings.something_unaccounted();
        CutOff {
            error: cancelled(),
            ended: OutageEnd::Cancelled,
            in_doubt: true,
        }
    };
    loop {
        let mut started_on = StartedOn::now(&volumes);
        let answered = match budget.runs_again() {
            0 => call().await,
            _ => run_again(state, call()).await.ok_or_else(stopped)?,
        };
        let mut error = match answered {
            Ok(()) => return Ok(()),
            Err(refused) if refused.transport_fault().is_none() => {
                return Err(CutOff {
                    error: refused,
                    ended: OutageEnd::NotWaitable,
                    in_doubt: false,
                });
            }
            Err(cut_off) => cut_off,
        };
        // The server may have performed it: wait, then look.
        let ended = loop {
            let waited = match announce {
                Some(announce) => {
                    wait_after_failure_announced(state, &error, &volumes, &started_on, &budget, announce).await
                }
                None => wait_after_failure(state, &error, &volumes, &started_on, &budget).await,
            };
            match waited {
                OutageEnd::Back => {}
                ended => break ended,
            }
            started_on = StartedOn::now(&volumes);
            match run_again(state, settle()).await.ok_or_else(stopped)? {
                Ok(Settled::Landed) => {
                    log::info!(
                        target: "copy",
                        "a call the connection cut off had landed; counting it as done"
                    );
                    return Ok(());
                }
                Ok(Settled::RunAgain) => break OutageEnd::Back,
                Err(look) if look.transport_fault().is_some() => error = look,
                // The share answers but won't say: nothing proves the call
                // either way, so it ends as a give-up would.
                Err(look) => {
                    error = look;
                    break OutageEnd::NotWaitable;
                }
            }
        };
        if ended != OutageEnd::Back {
            state.endings.something_unaccounted();
            return Err(CutOff {
                error,
                ended,
                in_doubt: true,
            });
        }
    }
}

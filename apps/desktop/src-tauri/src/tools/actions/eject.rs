//! The `eject` tool: detaches a volume by id, whichever kind it is.
//!
//! Thin adapter over the typed `volume_lifecycle::eject::eject` (smart backend
//! / thin frontend). It dispatches no FE action and invents no ack — it calls the
//! backend directly and returns OK (the `connect_to_server` / `indexing` / `queue`
//! precedent, so there is no FE action to ack). It has parity with the one-click Eject button, and
//! the backend refuses honestly while a write op touches the volume (`Busy`) or
//! when the volume can't be detached, surfaced as errors rather than false OKs.
//!
//! ❗ **Every answer is typed, both ways.** Success carries which teardown ran and
//! a refusal carries WHY as `data.refusal`, because a sentence is the one thing an
//! agent may not branch on (`no-error-string-match` applies to an agent parsing us
//! too). The message beside it is for a human reading a transcript.

use serde_json::{Value, json};

use super::{ToolError, ToolResult};
use crate::tools::refusal_tokens::{self, RefusalToken};
use crate::volume_lifecycle::eject::{EjectError, EjectScope};

pub async fn execute_eject(params: &Value) -> ToolResult {
    let volume_id = params
        .get("volumeId")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::invalid_params("Missing 'volumeId' parameter"))?;

    let scope = match params.get("scope").and_then(|v| v.as_str()) {
        None | Some("volume") => EjectScope::Volume,
        Some("disk") => EjectScope::Disk,
        Some(other) => {
            return Err(ToolError::invalid_params(format!(
                "Unknown scope '{other}': use 'volume' or 'disk'"
            )));
        }
    };
    match crate::volume_lifecycle::eject::eject_scoped(volume_id, scope).await {
        Ok(outcome) => Ok(json!({
            "outcome": outcome_tag(outcome),
            "volumeId": volume_id,
            "message": success_message(outcome, volume_id),
        })),
        Err(error) => {
            let mut refusal = ToolError::refused(refusal_tag(&error), format!("Couldn't detach {volume_id}: {error}"))
                .with_internal_code()
                .fact("volumeId", volume_id);
            // ❗ An absent key is "we couldn't tell you", ❌ never an empty answer,
            // which is why a failed conversion omits it rather than writing a null.
            // The holders carry that same distinction in their own tag.
            match &error {
                EjectError::UnmountRefused { holders, .. } | EjectError::HeldBeforeEject { holders } => {
                    if let Ok(holders) = serde_json::to_value(holders) {
                        refusal = refusal.fact("holders", holders);
                    }
                }
                EjectError::DeviceDisconnectRefused { provider, .. } => refusal = refusal.fact("provider", provider),
                // Which step stalled decides whether a retry is worth anything.
                EjectError::NotResponding { step } => {
                    if let Ok(step) = serde_json::to_value(step) {
                        refusal = refusal.fact("step", step);
                    }
                }
                _ => {}
            }
            Err(refusal)
        }
    }
}

/// What a teardown did, as the tag an agent branches on.
///
/// Exhaustive on purpose: a new outcome doesn't compile until it answers.
fn outcome_tag(outcome: crate::volume_lifecycle::eject::EjectOutcome) -> &'static str {
    use crate::volume_lifecycle::eject::EjectOutcome;

    match outcome {
        EjectOutcome::DeviceDisconnected => "deviceDisconnected",
        EjectOutcome::RemoteDisconnected => "remoteDisconnected",
        EjectOutcome::Unmounted => "unmounted",
        EjectOutcome::DiskEjected => "diskEjected",
        EjectOutcome::AlreadyGone => "alreadyGone",
        EjectOutcome::VolumeEjectedDiskStays => "volumeEjectedDiskStays",
    }
}

/// The human half of a successful answer, for someone reading the transcript.
fn success_message(outcome: crate::volume_lifecycle::eject::EjectOutcome, volume_id: &str) -> String {
    use crate::volume_lifecycle::eject::EjectOutcome;

    match outcome {
        EjectOutcome::DeviceDisconnected => format!("Disconnected the device behind {volume_id}."),
        EjectOutcome::RemoteDisconnected => format!("Closed the connection to {volume_id}."),
        EjectOutcome::Unmounted => format!("Unmounting {volume_id}. It disappears once teardown completes."),
        EjectOutcome::DiskEjected => {
            format!("Ejecting the whole disk under {volume_id}, every volume on it included.")
        }
        EjectOutcome::AlreadyGone => format!("{volume_id} was already gone, so there was nothing to detach."),
        EjectOutcome::VolumeEjectedDiskStays => {
            format!("Unmounted {volume_id}. Its disk stays attached, since other volumes on it are still mounted.")
        }
    }
}

/// Why a detach didn't happen, as the tag an agent branches on.
///
/// The tags match `EjectError`'s own serde names, so this side and the wire type
/// stay one vocabulary. Exhaustive on purpose: a new refusal doesn't compile
/// until it answers.
fn refusal_tag(error: &EjectError) -> RefusalToken {
    match error {
        EjectError::Busy => refusal_tokens::BUSY,
        EjectError::VolumeNotFound { .. } => refusal_tokens::VOLUME_NOT_FOUND,
        EjectError::NotEjectable { .. } => refusal_tokens::NOT_EJECTABLE,
        EjectError::NotAnSmbVolume { .. } => refusal_tokens::NOT_AN_SMB_VOLUME,
        EjectError::RemoteNotConnected { .. } => refusal_tokens::REMOTE_NOT_CONNECTED,
        EjectError::DeviceDisconnectRefused { .. } => refusal_tokens::DEVICE_DISCONNECT_REFUSED,
        EjectError::UnmountRefused { .. } => refusal_tokens::UNMOUNT_REFUSED,
        EjectError::HeldBeforeEject { .. } => refusal_tokens::HELD_BEFORE_EJECT,
        EjectError::NeedsAdministrator { .. } => refusal_tokens::NEEDS_ADMINISTRATOR,
        EjectError::OsDeclined { .. } => refusal_tokens::OS_DECLINED,
        EjectError::TimedOut => refusal_tokens::TIMED_OUT_EJECT,
        EjectError::NotResponding { .. } => refusal_tokens::NOT_RESPONDING,
        EjectError::Unexpected { .. } => refusal_tokens::UNEXPECTED,
    }
}

#[cfg(test)]
#[path = "eject_test.rs"]
mod eject_test;

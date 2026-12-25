//! The Enter probe for a self-extracting RAR: one `.exe`, one bounded look, one answer.
//!
//! A row's `isArchive` is false for every `.exe`, so Enter asks here before it launches
//! the file. The probe reads at most 1 MiB, once (the verdict is remembered by path, size,
//! and mtime), within `SFX_PROBE_DEADLINE` (2 s, in `sfx_routing.rs`),
//! and Esc cancels it. `crates/cmdr-archive/DETAILS.md` § "Self-extracting RAR".

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::IgnorePoison;
use crate::volume_registry::{SfxProbeVerdict, get_volume_manager};

/// What Enter does with an `.exe` after the probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum SfxProbeAnswer {
    /// A RAR archive follows the stub: browse the path as the archive.
    Archive,
    /// A plain program (or the probe timed out or couldn't read it): launch it as ever.
    Program,
    /// The person pressed Esc: do nothing.
    Cancelled,
}

/// The in-flight probes by id, plus cancels that overtook theirs.
static IN_FLIGHT: LazyLock<Mutex<HashMap<String, CancellationToken>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// Past this many entries a cancel sweeps out the cancelled ones (cancels whose probe
/// already finished). One Enter probes one file at a time, so it's never near.
const IN_FLIGHT_SWEEP_AT: usize = 32;

/// Takes the token for `probe_id`: the one an earlier cancel left (already cancelled), or a fresh one.
fn claim(probe_id: &str) -> CancellationToken {
    IN_FLIGHT
        .lock_ignore_poison()
        .entry(probe_id.to_string())
        .or_default()
        .clone()
}

/// Drops the entry when its probe ends, however it ends.
struct InFlightGuard(String);

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        IN_FLIGHT.lock_ignore_poison().remove(&self.0);
    }
}

/// Probes the `.exe` at `path` on `volume_id`. `probe_id` is the caller's, so an Esc can
/// name the probe it stops ([`cancel_sfx_probe`]). Answers
/// [`SfxProbeAnswer::Program`] for anything but a clear archive or a cancel, so a failure
/// launches the file exactly as before.
#[tauri::command]
#[specta::specta]
pub async fn probe_sfx_archive(volume_id: String, path: String, probe_id: String) -> SfxProbeAnswer {
    let token = claim(&probe_id);
    let _guard = InFlightGuard(probe_id);
    let Ok(path) = crate::commands::wire_path::read_on_volume(&path) else {
        return SfxProbeAnswer::Program;
    };
    match get_volume_manager().probe_sfx_archive(&volume_id, &path, &token).await {
        SfxProbeVerdict::SfxRar(_) => SfxProbeAnswer::Archive,
        SfxProbeVerdict::Cancelled => SfxProbeAnswer::Cancelled,
        SfxProbeVerdict::NotAnArchive | SfxProbeVerdict::TimedOut | SfxProbeVerdict::Unreadable => {
            SfxProbeAnswer::Program
        }
    }
}

/// Stops the probe the caller named: it answers `Cancelled` and remembers nothing. A no-op
/// for a probe that already answered; one that hasn't started yet is cancelled the moment it does.
#[tauri::command]
#[specta::specta]
pub async fn cancel_sfx_probe(probe_id: String) {
    let mut in_flight = IN_FLIGHT.lock_ignore_poison();
    if in_flight.len() >= IN_FLIGHT_SWEEP_AT {
        in_flight.retain(|_, token| !token.is_cancelled());
    }
    in_flight.entry(probe_id).or_default().cancel();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_cancel_that_overtakes_its_probe_is_claimed_by_it() {
        cancel_sfx_probe("probe_overtaken".to_string()).await;
        assert!(
            claim("probe_overtaken").is_cancelled(),
            "the probe starts already cancelled"
        );
        drop(InFlightGuard("probe_overtaken".to_string()));
        assert!(
            !claim("probe_overtaken").is_cancelled(),
            "the guard cleaned the entry up"
        );
        drop(InFlightGuard("probe_overtaken".to_string()));
    }

    #[tokio::test]
    async fn a_name_that_is_no_path_launches_as_a_program() {
        let answer = probe_sfx_archive("root".to_string(), "not a path".to_string(), "probe_bad".to_string()).await;
        assert_eq!(answer, SfxProbeAnswer::Program);
    }
}

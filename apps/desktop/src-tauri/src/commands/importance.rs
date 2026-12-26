//! The `record_visit` IPC command: the navigation-visit signal feeder.
//!
//! The frontend's navigation-commit point calls this fire-and-forget when a pane
//! settles on a folder. It records a compact per-volume visit count + last-visit
//! timestamp in the person's visit store (crate `cmdr-visits`; counts and timestamps
//! only — no content, local-only; privacy posture in `docs/security.md`). The scorer's
//! visit-activity signal reads this on the next recompute.
//!
//! Thin per the commands-layer rule: resolve the drive and hand off the visit.
//! Failure-silent by contract — a visit that can't be recorded must never break or
//! block navigation, so the command returns `Ok(())` even on a write hiccup (it logs
//! it). Recorded for any background-scored volume (Local/SMB), skipped for MTP
//! (on-demand only, never scored — a typed check on the registered kind, not the
//! volume-id string).
//!
//! The pane hands over an APP path; the store keys visits by the path the
//! recompute looks them up by, its volume-relative index path. So the visit is
//! translated first ([`store_path_of_visit`], through `cmdr_agent_tools::place`
//! and the one root rule): `/Volumes/testshare-1/documents` is stored as `/documents`, and a
//! cloud drive's folder relative to the drive's own root.

use cmdr_fs::volume::VolumeId;

use crate::location::Location;
use crate::location::resolve::{RootSources, volume_root};
use cmdr_agent_tools::place::to_store_path;

use cmdr_index::importance::is_background_scored;

/// Record that the user navigated into `location`. Fire-and-forget and
/// failure-silent: never blocks or breaks navigation.
///
/// Recorded for any background-scored volume — Local and SMB. A volume
/// that isn't registered, or is MTP (on-demand only, never scored), is silently
/// ignored: recording a visit no recompute ever reads is dead weight, so the gate
/// is the volume's TYPED kind, never its id string.
#[tauri::command]
#[specta::specta]
pub async fn record_visit(location: Location) -> Result<(), String> {
    // Gate on the registered volume's typed kind: record for a background-scored
    // volume (Local/SMB), skip an unregistered or on-demand-only (MTP) one.
    let volume_id = VolumeId::from_wire(location.volume_id.as_str());
    match crate::index_host::index().volume_kind(&volume_id) {
        Some(kind) if is_background_scored(kind) => {}
        _ => return Ok(()),
    }

    let Some(visits) = crate::visits_host::visits() else {
        return Ok(());
    };

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let live_root = crate::volume_registry::get_volume_manager()
        .get(&volume_id)
        .map(|volume| volume.root().wire().into_owned());
    let Some(path) = store_path_of_visit(&location, live_root.as_deref()) else {
        log::debug!(target: "visits", "record_visit skipped (path not on its volume's root)");
        return Ok(());
    };
    // Off the IPC thread: it writes to disk. A failure is swallowed to `Ok(())`:
    // navigation never depends on it.
    match tauri::async_runtime::spawn_blocking(move || visits.record(&volume_id, &path, now)).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => log::warn!(target: "visits", "a visit wasn't recorded: {e}"),
        Err(e) => log::warn!(target: "visits", "the task recording a visit panicked: {e}"),
    }
    Ok(())
}

/// The visit's path in its volume's store, the path space the recompute
/// looks visits up in. `None` for a volume that isn't registered, or a path off it.
fn store_path_of_visit(location: &Location, live_root: Option<&str>) -> Option<String> {
    let root = volume_root(RootSources {
        live: live_root,
        ..RootSources::default()
    })?;
    to_store_path(&location.path, &root)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(volume_id: &str, path: &str) -> Location {
        Location {
            volume_id: volume_id.to_string(),
            path: path.to_string(),
        }
    }

    #[test]
    fn a_share_visit_is_stored_relative_to_the_share() {
        let visit = at("smb-192-168-50-10-445-testshare", "/Volumes/testshare-1/documents/x");
        assert_eq!(
            store_path_of_visit(&visit, Some("/Volumes/testshare-1")).as_deref(),
            Some("/documents/x")
        );
    }

    /// The drive's store is relative to the DRIVE, though `root`'s index walks it.
    #[test]
    fn a_cloud_drive_visit_is_stored_relative_to_the_drive() {
        let drive = "/Users/test/Library/CloudStorage/GoogleDrive-test@example.com";
        let visit = at("cloud-google-drive", &format!("{drive}/Apps"));
        assert_eq!(store_path_of_visit(&visit, Some(drive)).as_deref(), Some("/Apps"));
    }

    #[test]
    fn a_boot_disk_visit_keeps_its_absolute_path() {
        let visit = at("root", "/Users/test/Projects");
        assert_eq!(
            store_path_of_visit(&visit, Some("/")).as_deref(),
            Some("/Users/test/Projects")
        );
    }

    #[test]
    fn a_visit_with_no_volume_root_or_off_its_root_is_not_recorded() {
        let visit = at("smb-192-168-50-10-445-testshare", "/Volumes/testshare/documents");
        assert_eq!(store_path_of_visit(&visit, None), None, "not registered");
        assert_eq!(
            store_path_of_visit(&visit, Some("/Volumes/testshare-1")),
            None,
            "a path the volume doesn't hold"
        );
    }
}

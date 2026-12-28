//! The honesty surface: the per-volume enrichment state the search UI voices, and the
//! covered-count preview behind the importance slider. Both answer "how much of this
//! volume is (or will be) indexed", from the same cached counts, so they can't disagree.

use cmdr_fs::volume::VolumeId;
use tauri::AppHandle;

use crate::media_index_state::{OVERLAY_QUERIES, resolve_enabled_volumes, volume_state};
use cmdr_index::MediaIndexVolumeState;
use cmdr_index::media_index::coverage;
use cmdr_index::media_index::gate;
use cmdr_index::media_index::network::config as network_config;

/// Report the honest per-volume enrichment state for `volume_id`: the master toggle,
/// whether a pass is running now, and how many images are already enriched. The search
/// UI reads this to voice its own coverage rather than showing a confident-looking
/// empty result that's really "not indexed yet".
///
/// The count read runs off the IPC thread (`spawn_blocking`); the running-pass flag is
/// a cheap in-memory snapshot off the scheduler's coalescing coordinator. A volume with
/// no `media.db` (never enriched / offline) reports `enriched_count: 0`, never an error.
#[tauri::command]
#[specta::specta]
pub async fn media_index_volume_state(app: AppHandle, volume_id: String) -> Result<MediaIndexVolumeState, String> {
    volume_state(&app, &VolumeId::from_wire(volume_id)).await
}

/// The live preview behind the importance slider: across the ENABLED volumes in
/// `volume_ids`, how many folders score at or above `threshold` and how many images
/// they hold ((importance ≥ `threshold`) AND volume opted-in — never a non-opted-in
/// SMB/MTP volume). `pending` is `true` when any requested enabled volume isn't ready
/// (still scanning, or importance hasn't scored it), so the UI voices "testshare still
/// scanning" instead of a confident wrong number. Debounce-friendly: the per-folder
/// image counts are cached, so a drag only re-runs the cheap importance filter.
#[derive(Debug, Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CoveredCount {
    /// Folders scoring at or above the threshold across the enabled volumes.
    pub folders: u64,
    /// Qualifying images in those folders across the enabled volumes.
    pub images: u64,
    /// Whether some enabled volume's count is unknown (scanning / not yet scored), so
    /// the total is a lower bound the UI must caveat.
    pub pending: bool,
}

#[tauri::command]
#[specta::specta]
pub async fn media_index_covered_count(
    app: AppHandle,
    threshold: f64,
    volume_ids: Vec<String>,
) -> Result<CoveredCount, String> {
    let volume_ids = volume_ids.into_iter().map(VolumeId::from_wire).collect::<Vec<_>>();
    // Feature off ⇒ nothing is covered (the slider is disabled anyway).
    if !gate::is_enabled() {
        return Ok(CoveredCount {
            folders: 0,
            images: 0,
            pending: false,
        });
    }
    let data_dir = crate::config::resolved_app_data_dir(&app)?;
    let scope = gate::scope();

    OVERLAY_QUERIES
        .run(move || {
            // The enabled volumes + their OS mount roots, resolved by the ONE shared rule
            // (local always, SMB only when opted in, MTP / LocalExternal never); a requested
            // volume that isn't ready comes back `pending`.
            let (volumes, mut pending) = resolve_enabled_volumes(&volume_ids);

            let mut folders = 0u64;
            let mut images = 0u64;

            for (vid, mount_root) in &volumes {
                let Some(counts) = coverage::get_or_build(vid) else {
                    // The drive index isn't ready ⇒ unknown for now.
                    pending = true;
                    continue;
                };
                // The automatic scope needs importance; the narrow one counts the chosen
                // folders alone, so an unscored volume is answerable there.
                let scores = match coverage::importance_scores(&data_dir, vid, None) {
                    Some(scores) => scores,
                    None if !scope.consults_importance() => coverage::FolderScores::empty(),
                    None => {
                        pending = true;
                        continue;
                    }
                };
                // Override coverage is OS-path keyed; map each folder into OS space, as the
                // enrichment gate and the reclaim partition both do.
                let config = network_config::snapshot();
                let is_override = |folder: &str| {
                    config.covers(
                        vid,
                        &cmdr_index::media_index::network::fetch::os_join(mount_root, folder),
                    )
                };
                let (f, i) = coverage::covered_in_scope(&counts, &scores, threshold, scope, &is_override);
                folders += f;
                images += i;
            }

            Ok(CoveredCount {
                folders,
                images,
                pending,
            })
        })
        .await
        .map_err(|e| format!("covered-count task panicked: {e}"))?
}

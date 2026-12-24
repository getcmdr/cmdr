//! How much of a volume's images are indexed: the one answer the search UI
//! (`commands/media_index/state.rs`) and the agent tools (`search_photos`, `image_facts`) both
//! voice, with the two things the other media-index commands share with it: which volumes count as
//! enabled, and the budget for these database reads.

use std::sync::Arc;

use cmdr_fs::deadline::BlockingBudget;
use cmdr_fs::volume::VolumeId;
use cmdr_index::media_index::coverage;
use cmdr_index::media_index::gate;
use cmdr_index::media_index::network::config as network_config;
use cmdr_index::media_index::read::MediaIndex;
use cmdr_index::media_index::scheduler::MediaScheduler;
use tauri::{AppHandle, Manager};

/// The shared blocking-pool budget for the queries the FRONTEND re-issues on its own
/// schedule: the per-file badge, the per-folder coverage badge, the per-volume state
/// poll, and the covered-count preview.
///
/// They're on ONE budget because they contend for the same thing — `media.db`,
/// `importance.db`, and the drive index behind them — so a cap on each separately
/// would still let their sum take the pool. ❌ Don't give one of them its own budget
/// to "unblock" it; that reopens the hole.
///
/// **Four permits**, because these queries serialize on SQLite anyway: more
/// concurrency buys no throughput and costs contention, while four covers both panes
/// asking at once with room to spare. A burst past that queues (cheap async futures,
/// in order) instead of taking pool threads other subsystems need.
///
/// This is defense in depth, not the fix for any one pileup: a query that's slow
/// enough to need the cap should also be made cheap. The badge query's own fix is the
/// score cache in `cmdr_index::media_index::coverage`.
pub(crate) static OVERLAY_QUERIES: BlockingBudget = BlockingBudget::new(4);

/// The minimal, honest per-volume enrichment state the search UI reads to voice its
/// own coverage (`media_index/DETAILS.md` § Coverage honesty). Deliberately NOT a
/// progress percentage or ETA — those are a later milestone; this only lets the UI
/// tell apart "indexing is off", "still indexing", "indexed but empty result", and
/// "not indexed yet". Crosses the IPC boundary, so it derives `Serialize` +
/// `specta::Type` (camelCase).
#[derive(Debug, Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MediaIndexVolumeState {
    /// Whether image indexing is enabled at all (the master toggle / gate). When
    /// `false`, no volume is enriched and the UI hints the user to turn it on.
    pub enabled: bool,
    /// Whether an enrichment pass is running for this volume right now. Drives the
    /// "still indexing images, results may be incomplete" honesty line.
    pub indexing: bool,
    /// How many images are already enriched (stored OCR rows) for this volume. `0`
    /// with `indexing == false` and `enabled == true` reads as "not indexed yet",
    /// distinct from a genuinely empty search result over a populated index.
    pub enriched_count: u64,
    /// How many images the drive index says QUALIFY for enrichment on this volume —
    /// the honest denominator behind "12,000 of 38,900 images indexed"
    /// (`media_index/DETAILS.md` § Coverage honesty). `None` when there's no honest number
    /// YET: the volume's index
    /// isn't ready (offline / still scanning), OR nothing has computed the counts (this
    /// command reads the coverage cache and never builds it — a cold build is a
    /// whole-index walk). Either way the UI voices the wait rather than a fabricated
    /// total. ETA math lives UI-side off `(enriched_count, qualifying_count)`.
    pub qualifying_count: Option<u64>,
    /// Whether this volume is opted into background network (SMB) enrichment. Only
    /// meaningful for network volumes; a local volume enriches by default when
    /// `enabled`, so the UI shows the opt-in toggle only for network volumes (network-enrichment UI).
    pub network_opt_in: bool,
    /// Whether this volume is marked "always index" (enrich regardless of the
    /// importance threshold). The per-folder overrides aren't summarized here.
    pub always_indexed: bool,
    /// Whether enrichment is paused because the volume disconnected mid-pass. Its
    /// coverage is intact and resumes on reconnect (never GC'd, never marked failed).
    pub paused: bool,
    /// Whether image indexing is DEFERRED on this volume because importance hasn't
    /// scored its folders yet: the master toggle is on, the drive index is ready, but
    /// importance has no data (fresh or a recompute still running). The scheduler
    /// enriches only override-covered folders until importance lands, then the
    /// unscored → scored bridge kicks the rest. The settings UI voices this honestly
    /// ("Working out which folders matter — image indexing starts right after")
    /// instead of the generic covered-count spinner, so a persistently-failing
    /// importance recompute surfaces as a visible wait rather than a silent "0 of N"
    /// (defer-until-scored: the residual risk must be VISIBLE, never silent).
    pub waiting_for_importance: bool,
    /// How many drive-index qualifying images fall in the folders COVERED at the
    /// current slider threshold — the honest denominator for the settings progress line
    /// "N of M in your covered folders", which can reach done at any slider position
    /// (unlike `qualifying_count`, the full volume total). `None` when importance hasn't
    /// scored the volume yet or image indexing is off (the same `stored_coverage` single
    /// source as the reclaim numbers, so they never disagree).
    pub covered_qualifying_count: Option<u64>,
    /// How many STORED rows fall OUTSIDE current coverage — indexed under a broader past
    /// setting and kept searchable (the slider is forward-only). Drives the quiet
    /// kept-rows line "K more indexed from broader settings — still searchable", which
    /// composes with the reclaim line as one narrative. `None` when importance is
    /// unscored or image indexing is off.
    pub kept_count: Option<u64>,
    /// How many of the covered images have no entry because their bytes are only in the cloud:
    /// the index leaves them out rather than download them. Not work that's left, so progress
    /// counts them out, and ❌ never "all indexed" while there are any. `None` until a pass has
    /// asked where the bytes are, and while image indexing is off.
    pub online_only_count: Option<u64>,
}

/// The honest per-volume enrichment state — the shared derivation behind both the
/// `media_index_volume_state` command (the search UI) and the Ask Cmdr / MCP
/// `search_photos` tool (`tools::actions::photos`). Generic over the Tauri runtime so
/// the agent tool dispatch (also generic) reuses this ONE source rather than deriving
/// coverage a second time (the reuse-the-core rule).
pub(crate) async fn volume_state<R: tauri::Runtime>(
    app: &AppHandle<R>,
    volume_id: &VolumeId,
) -> Result<MediaIndexVolumeState, String> {
    let enabled = gate::is_enabled();
    // The scheduler is `app.manage`d only once `MediaScheduler::start` ran; a
    // missing state (e.g. an early call) honestly reads as "not enriching".
    let scheduler = app.try_state::<Arc<MediaScheduler>>().map(|s| Arc::clone(s.inner()));
    let indexing = scheduler.as_ref().is_some_and(|s| s.is_enriching(volume_id));

    let data_dir = crate::config::resolved_app_data_dir(app)?;
    let threshold = gate::importance_threshold();
    let scope = gate::scope();
    let vid = volume_id.clone();
    // The threshold-aware stored-coverage split (`covered_qualifying_count` + `kept_count`)
    // needs the volume's OS mount root to map override/exclude config; resolving
    // it here (a reclaim-eligible enabled volume only) keeps the split `None` for a
    // volume that isn't background-enriched.
    let mount_root = resolve_enabled_volumes(std::slice::from_ref(&vid))
        .0
        .into_iter()
        .next()
        .map(|(_, mount)| mount);
    let (enriched_count, qualifying_count, importance_scored, coverage_counts) = OVERLAY_QUERIES
        .run(move || {
            let enriched = MediaIndex::open(&data_dir, &vid)
                .enriched_count()
                .map_err(|e| e.to_string())?;
            // The honest denominator: how many images qualify per the drive index.
            // CACHED only — this is a poll that also runs at launch, and a cold build is a
            // whole-index O(entries) walk (the 50 GB launch runaway). `None` therefore means
            // "no honest number yet": the index isn't registered (offline / still scanning),
            // no pass has walked it, and nobody has asked for the count. The settings panel
            // asks via `media_index_covered_count` when it opens, which warms this.
            let qualifying = coverage::cached(&vid).map(|c| c.total);
            // Whether importance has data for this volume — the same "has it scored?"
            // check the scheduler gates enrichment on (live weight rows OR a stamped
            // generation), so the deferred state can't disagree with the scheduler.
            let importance_scored = {
                use cmdr_index::importance::{ImportanceIndex, SignalSet};
                ImportanceIndex::open(&data_dir, &vid, SignalSet::all()).is_scored()
            };
            // The scope- and threshold-aware split (`None` unless the volume is
            // reclaim-eligible AND the partition is safe — the SAME single source as the
            // reclaim numbers, via `stored_coverage_counts`, so they never disagree).
            // ❌ Not while the feature is off: the split reads the volume's importance
            // score table, which stays resident once read (31 MiB of paths on a 180,000-
            // folder boot volume before it was hashed), and nothing shows these numbers
            // for a disabled feature. This poll runs at launch for every user, so reading
            // here kept the table alive for people who never turned indexing on.
            let coverage_counts = match (&scheduler, &mount_root) {
                (Some(scheduler), Some(mount)) if enabled => {
                    scheduler.stored_coverage_counts(&vid, mount, threshold, scope)
                }
                _ => None,
            };
            Ok::<_, String>((enriched, qualifying, importance_scored, coverage_counts))
        })
        .await
        .map_err(|e| format!("media volume state task panicked: {e}"))??;

    // Deferred-on-importance: enabled, the index is ready (a real qualifying count), but
    // importance has no data yet, so enrichment waits on the recompute. Only in the
    // automatic scope — the narrow one never consults importance, so reporting a wait
    // there would voice a wait that isn't happening.
    let waiting_for_importance =
        enabled && scope.consults_importance() && qualifying_count.is_some() && !importance_scored;

    Ok(MediaIndexVolumeState {
        enabled,
        indexing,
        enriched_count,
        qualifying_count,
        network_opt_in: network_config::is_opted_in(volume_id),
        always_indexed: network_config::snapshot().always_index_volumes.contains(volume_id),
        paused: network_config::is_paused(volume_id),
        waiting_for_importance,
        covered_qualifying_count: coverage_counts.as_ref().and_then(|c| c.covered_qualifying),
        kept_count: coverage_counts.as_ref().map(|c| c.doomed_stored),
        online_only_count: coverage_counts.as_ref().and_then(|c| c.covered_online_only),
    })
}

/// Resolve the ENABLED media-index volumes from `volume_ids`, each with the OS mount root
/// the stored (index) paths map into: a local volume (mount `/`), or an opted-in SMB volume
/// (its mount root). MTP and non-opted-in SMB are dropped. The `pending` flag is set when a
/// requested volume the user expects isn't ready (offline / not scanned, or
/// opted-in-but-unmounted SMB), so the caller can caveat the totals.
///
/// The ONE enabled-volume rule, shared by the covered-count preview, the reclaim preview,
/// the prune, and the per-volume state — so none of them can disagree about which volumes
/// count, or map a stored path into OS space differently.
pub(crate) fn resolve_enabled_volumes(volume_ids: &[VolumeId]) -> (Vec<(VolumeId, String)>, bool) {
    use cmdr_index::IndexVolumeKind;
    use cmdr_index::media_index::network::config as network_config;
    let kinds: std::collections::HashMap<VolumeId, IndexVolumeKind> =
        crate::index_host::index().ready_volumes().into_iter().collect();
    let mounts: std::collections::HashMap<VolumeId, String> = crate::file_system::volume::manager::get_volume_manager()
        .list_volumes_with_handles()
        .into_iter()
        .filter_map(|(id, vol)| Some((id, crate::volumes::mount_text_of(vol.root())?)))
        .collect();
    let mut enabled = Vec::new();
    let mut pending = false;
    for vid in volume_ids {
        match kinds.get(vid) {
            // A local volume's index path == its OS path, so the mount root is `/`.
            Some(IndexVolumeKind::Local) => {
                let mount = mounts.get(vid).cloned().unwrap_or_else(|| "/".to_string());
                enabled.push((vid.clone(), mount));
            }
            // An opted-in SMB volume: needs its live mount root to map index paths back to
            // OS space; opted-in-but-unmounted is pending (its rows are reachable only on
            // reconnect).
            Some(IndexVolumeKind::Smb) if network_config::is_opted_in(vid) => match mounts.get(vid) {
                Some(mount) => enabled.push((vid.clone(), mount.clone())),
                None => pending = true,
            },
            // Not opted-in SMB / a phone / LocalExternal: never reclaimed here (nothing was
            // enriched — LocalExternal is skipped by the passes since its index paths are
            // mount-relative, so it has no stored rows to reclaim).
            Some(IndexVolumeKind::Smb)
            | Some(IndexVolumeKind::Mtp)
            | Some(IndexVolumeKind::Adb)
            | Some(IndexVolumeKind::LocalExternal) => {}
            // Requested but offline / not scanned: the user expects it, so it's pending.
            None => pending = true,
        }
    }
    (enabled, pending)
}

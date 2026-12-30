//! The transfer dialog's pre-flight conflict check: which destination items
//! `source_items` would already collide with, budgeted so a volume that has
//! stopped answering reports "I couldn't check" instead of hanging the dialog.
//!
//! Distinct from `conflict.rs`, which resolves a clash a write has ALREADY hit
//! mid-copy; this is the BEFORE-the-write scan the transfer dialog runs to
//! decide whether to show the overwrite/skip/rename radios at all. Also
//! distinct from `scan.rs` / `scan_preview.rs`, which size a transfer (byte and
//! file totals) rather than check for name collisions.
//!
//! `commands/file_system/volume_copy.rs::scan_volume_for_conflicts` is the thin
//! `#[tauri::command]` wrapper that calls `Operations::scan_volume_for_conflicts_within`
//! with the production budget.

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use std::sync::Arc;

use tokio::time::Duration;
use tokio_util::sync::CancellationToken;

use cmdr_fs::deadline::{Deadline, timeout_detached_within};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::log_error::{ErrorLogText, ErrorText, LogError, write_plain};
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::host::listings::ListingHost;
use cmdr_fs::volume::{ScanConflict, Volume, VolumeError, VolumeId};

use super::host::{EngineHost, UnregisteredVolume};
use super::routing::{landings_on_a_source, resolve_dest_path};

/// Why a pre-flight scan or a conflict check couldn't answer.
///
/// ❌ Not prose: the transfer dialog shows its own "couldn't check" state and
/// logs the variant. `VolumeError` is the wire type the frontend already words,
/// so a scan that fails on the device says exactly what the device said.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum VolumeScanError {
    /// The destination volume isn't registered.
    DestinationVolumeNotFound {
        /// The id that no longer resolves.
        #[serde(with = "cmdr_fs::volume::stored_volume_id")]
        #[specta(type = String)]
        volume_id: VolumeId,
    },
    /// The destination is a listed phone or a saved server that nothing has
    /// connected yet (`OperationVolumes::unregistered`).
    DestinationVolumeNotConnected {
        /// The id nothing has connected.
        #[serde(with = "cmdr_fs::volume::stored_volume_id")]
        #[specta(type = String)]
        volume_id: VolumeId,
    },
    /// The volume refused, and said why in its own vocabulary.
    Volume {
        /// The backend's typed answer.
        error: VolumeError,
    },
    /// The scan didn't finish inside the command's budget. ❗ It was NOT
    /// cancelled: the deadline bounds the dialog's wait, not the scan.
    TimedOut,
    /// The dialog stopped the check (it closed, or its target changed), so
    /// nobody wants the answer (`Operations::cancel_conflict_check`).
    Cancelled,
    /// The scan task panicked, so no answer is coming.
    Unexpected {
        /// What the runtime reported, for the log.
        detail: String,
    },
}

impl VolumeScanError {
    /// The refusal for a destination id the registry had nothing for: not
    /// connected yet, or gone (`OperationVolumes::unregistered`).
    pub(crate) async fn destination_missing(host: &EngineHost, volume_id: VolumeId) -> Self {
        match host.volumes().unregistered(&volume_id).await {
            UnregisteredVolume::NotConnected => Self::DestinationVolumeNotConnected { volume_id },
            UnregisteredVolume::Gone => Self::DestinationVolumeNotFound { volume_id },
        }
    }
}

impl std::fmt::Display for VolumeScanError {
    /// ❗ For logs and debugging only. A log line prints it through `LogError`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write_plain(self, f)
    }
}

/// The one text behind `Display` and `LogError`: a volume's error marks its path.
impl ErrorLogText for VolumeScanError {
    fn write_log_text(&self, out: &mut ErrorText<'_>) -> std::fmt::Result {
        use std::fmt::Write as _;
        match self {
            Self::DestinationVolumeNotFound { volume_id } => {
                write!(out, "destination volume not found: {volume_id}")
            }
            Self::DestinationVolumeNotConnected { volume_id } => {
                write!(out, "destination volume not connected yet: {volume_id}")
            }
            Self::Volume { error } => {
                out.write_str("volume: ")?;
                out.error(error)
            }
            Self::TimedOut => out.write_str("timed out"),
            Self::Cancelled => out.write_str("cancelled"),
            Self::Unexpected { detail } => write!(out, "unexpected: {detail}"),
        }
    }
}

// Manual: `Display` is `write_plain` over the `ErrorLogText` text, which `#[error]` can't express.
impl std::error::Error for VolumeScanError {}

impl crate::Operations {
    /// Stops the conflict check under `check_id`: the dialog closed, or its
    /// target changed. A check whose IPC hasn't arrived yet stops on arrival.
    pub fn cancel_conflict_check(&self, check_id: &str) {
        self.stores().conflict_checks().cancel(check_id);
    }

    /// The whole conflict check, under ONE wall-clock budget.
    ///
    /// The dialog says "Checking for conflicts…" while this runs, so what it owes
    /// the user is a knowable wait: an answer, or an honest "couldn't check", within
    /// `deadline`. Every leg below can reach a device that has stopped answering —
    /// two volume resolves (a `.zip`-crossing path probes the network), the source
    /// batch stat, and the destination listing — and each takes what's LEFT rather
    /// than a fresh 30 s, because four legs with their own timeouts add up to a
    /// two-minute promise nobody ever wrote down.
    ///
    /// `check_id` is the dialog's own, so [`cancel_conflict_check`](Self::cancel_conflict_check)
    /// stops this run: between legs, and the source stats stop fanning out,
    /// answering [`VolumeScanError::Cancelled`]. A leg already talking to a
    /// device finishes detached, as on a timeout.
    ///
    /// Split out from the command so a test can hand it a budget it can wait out.
    #[allow(
        clippy::too_many_arguments,
        reason = "the IPC command's arguments, one each, plus its budget"
    )]
    pub async fn scan_volume_for_conflicts_within(
        &self,
        deadline: Deadline,
        check_id: String,
        volume_id: VolumeId,
        source_items: Vec<SourceItemInput>,
        dest_path: String,
        source_volume_id: Option<VolumeId>,
        source_paths: Option<Vec<AppPathBuf>>,
    ) -> Result<Vec<ScanConflict>, VolumeScanError> {
        // Held for the run: dropping it frees the id.
        let registration = self.stores().conflict_checks().register(check_id);
        let cancel = registration.token();
        log::debug!(
            target: CONFLICT_LOG_TARGET,
            // Keyed so the redactor can find it: for a network volume this is a
            // volume-relative path, which no mount-prefix pattern recognizes.
            "checking {} item(s) against path={:?} on volume {}",
            source_items.len(),
            LogPrivate::dir_path(dest_path.as_str()),
            volume_id
        );

        // Both ends as the transfer itself takes them (`serving_root.rs`).
        let dest_path = self.serving_root(&volume_id).await.place_text(dest_path);
        let source_paths = match (&source_volume_id, source_paths) {
            (Some(source), Some(paths)) => Some(self.transfer_root(source, &volume_id).await.places(paths)),
            (_, paths) => paths,
        };

        // Resolve the destination so a conflict scan against an archive-inner dest
        // routes to its ArchiveVolume (consistent with the copy op's routing).
        let engine = self.clone();
        let resolve_id = volume_id.clone();
        // Anchored on its drive first, typed, so the route question gets the place the
        // box names, as the copy's own start asks it (`routing/destination.rs`).
        let Some(drive) = self.host().volumes().get(&volume_id) else {
            return Err(VolumeScanError::destination_missing(self.host(), volume_id.clone()).await);
        };
        let no_such_place = |text: &str| VolumeScanError::Volume {
            error: VolumeError::NotFound(text.to_string()),
        };
        let resolve_path = resolve_dest_path(&drive, &dest_path).map_err(|_| no_such_place(&dest_path))?;
        let volume = unless_cancelled(
            &cancel,
            timeout_detached_within(
                &deadline,
                || VolumeScanError::TimedOut,
                |detail| VolumeScanError::Unexpected { detail },
                async move {
                    Ok::<_, VolumeScanError>(engine.host().volumes().resolve(&resolve_id, &resolve_path).await.volume)
                },
            ),
        )
        .await
        .inspect_err(|e| log_conflict_outcome(&deadline, "couldn't reach the destination volume", e))?;
        let Some(volume) = volume else {
            return Err(VolumeScanError::destination_missing(self.host(), volume_id.clone()).await);
        };

        // Same anchoring the copy op applies: the dialog's box is volume-relative,
        // so without it the scan asks a share for a path outside its mount and
        // reports "no conflicts" for a folder full of them.
        let dest_path = resolve_dest_path(&volume, &dest_path).map_err(|_| no_such_place(&dest_path))?;

        // A path the list names twice is one item, as the copy reads it
        // (`wire_paths::distinct_sources`). An item is a name landing at the
        // destination, and one name meets one existing entry there, so a repeated
        // name is one collision, ❌ never two rows for one file.
        let source_paths = source_paths.map(super::wire_paths::distinct_sources);
        let distinct_names = super::wire_paths::first_appearances(source_items.iter().map(|item| item.name.clone()));
        let source_items: Vec<cmdr_fs::volume::SourceItemInfo> =
            super::wire_paths::at_positions(source_items, &distinct_names)
                .into_iter()
                .map(|item| cmdr_fs::volume::SourceItemInfo {
                    name: item.name,
                    size: item.size,
                    modified: item.modified,
                    is_directory: item.is_directory,
                })
                .collect();

        // The source volume, resolved up front: the self-collision filter and the
        // source stats below both read through it. It stays `None` when the caller
        // sent no source volume: the filter is then inert and the scan keeps its
        // name-only behavior.
        let mut resolved_source: Option<(Arc<dyn Volume>, Vec<AppPathBuf>)> = None;
        let mut stat_volume_id: Option<VolumeId> = None;
        if let (Some(src_volume_id), Some(paths)) = (source_volume_id, source_paths) {
            let first = paths.first().cloned();
            // The listing cache keys a pane by the caller's volume id, which the
            // resolve below moves; the stat leg asks the cache with it.
            stat_volume_id = Some(src_volume_id.clone());
            let resolving = self.clone();
            let resolved = unless_cancelled(
                &cancel,
                timeout_detached_within(
                    &deadline,
                    || VolumeScanError::TimedOut,
                    |detail| VolumeScanError::Unexpected { detail },
                    async move {
                        Ok::<_, VolumeScanError>(
                            resolving.resolve_source_volume(&src_volume_id, first.as_deref()).await,
                        )
                    },
                ),
            )
            .await;
            if let Err(VolumeScanError::Cancelled) = resolved {
                log_cancelled(&deadline);
                return Err(VolumeScanError::Cancelled);
            }
            if let Ok(Some((src_volume, _))) = resolved {
                resolved_source = Some((src_volume, paths));
            }
        }

        // The destination first, with the caller's name-only items, detached so the
        // destination device isn't left mid-transaction if the scan overruns. It
        // answers by name alone (the items' kind and size only ride along into each
        // collision), so the source side is read afterwards, for the collisions only:
        // a 200,000-item paste into an empty folder stats no source at all.
        let dest_volume = Arc::clone(&volume);
        let found = unless_cancelled(
            &cancel,
            timeout_detached_within(
                &deadline,
                || VolumeScanError::TimedOut,
                |detail| VolumeScanError::Unexpected { detail },
                async move {
                    volume
                        .scan_for_conflicts(&source_items, &dest_path)
                        .await
                        .map_err(|error| VolumeScanError::Volume { error })
                },
            ),
        )
        .await;
        let mut conflicts = match found {
            Ok(conflicts) => conflicts,
            Err(e) => {
                log_conflict_outcome(&deadline, "couldn't read the destination", &e);
                return Err(e);
            }
        };

        if let (false, Some((src_volume, paths)), Some(stat_volume_id)) =
            (conflicts.is_empty(), resolved_source.as_ref(), stat_volume_id)
        {
            self.correct_source_sides(&deadline, &cancel, src_volume, &stat_volume_id, paths, &mut conflicts)
                .await?;
        }

        let total = conflicts.len();
        // Off the async workers: the local arm stats every source once.
        let conflicts = match resolved_source {
            Some(source) if total > 0 => {
                let dest = Arc::clone(&dest_volume);
                self.host()
                    .runtime()
                    .spawn_blocking(move || drop_self_collisions(conflicts, Some(&source), &dest))
                    .await
                    .map_err(|e| VolumeScanError::Unexpected { detail: e.to_string() })?
            }
            _ => conflicts,
        };
        log::debug!(
            target: CONFLICT_LOG_TARGET,
            "found {} collision(s) in {:.1}s, {} of them the sources themselves",
            total,
            deadline.elapsed().as_secs_f64(),
            total - conflicts.len()
        );
        Ok(conflicts)
    }

    /// Overlays the real kind and size of each COLLIDING source onto its collision,
    /// read from the source volume: from a watched pane's listing where one holds
    /// it, else one `get_metadata` per path, never recursive. Only the paths whose
    /// name collided are read, so the leg costs O(collisions), ❌ never O(sources).
    ///
    /// OPTIONAL, so it runs on a sub-budget, and a leg that doesn't come back leaves
    /// the caller's values in place: detection already happened by name, only the
    /// dir/size hints degrade. Detached (see `timeout_detached`): the stats reach the
    /// source device, so the deadline must not drop them mid-request.
    async fn correct_source_sides(
        &self,
        deadline: &Deadline,
        cancel: &CancellationToken,
        src_volume: &Arc<dyn Volume>,
        stat_volume_id: &VolumeId,
        paths: &[AppPathBuf],
        conflicts: &mut [ScanConflict],
    ) -> Result<(), VolumeScanError> {
        // One explicit target name may differ from its source's basename: that one
        // source is read whatever it's called (`merge_source_sides_from_stats`).
        let single_source = (paths.len() == 1).then(|| paths[0].clone());
        let colliding: std::collections::HashSet<&str> = conflicts.iter().map(|c| c.source_path.as_str()).collect();
        let wanted: Vec<AppPathBuf> = paths
            .iter()
            .filter(|path| {
                single_source.is_some() || path.file_name().is_some_and(|name| colliding.contains(&*name.wire()))
            })
            .cloned()
            .collect();
        let stat_deadline = deadline.fraction(SOURCE_STAT_BUDGET_DIVISOR);
        let stating = self.clone();
        let src_volume = Arc::clone(src_volume);
        let stat_volume_id = stat_volume_id.to_owned();
        // The detached task gets the token too: a cancel stops it issuing stats, ❌ not
        // only this wait (200,000 of them ran on, #1950).
        let stat_cancel = cancel.clone();
        let stats = unless_cancelled(
            cancel,
            timeout_detached_within(
                &stat_deadline,
                || VolumeScanError::TimedOut,
                |detail| VolumeScanError::Unexpected { detail },
                async move {
                    Ok::<_, VolumeScanError>(
                        stat_source_paths(
                            stating.host().listings(),
                            &src_volume,
                            &stat_volume_id,
                            &wanted,
                            stat_cancel,
                        )
                        .await,
                    )
                },
            ),
        )
        .await;
        match stats {
            Ok(stats) => merge_source_sides_from_stats(conflicts, &stats, single_source.as_deref()),
            Err(VolumeScanError::Cancelled) => {
                log_cancelled(deadline);
                return Err(VolumeScanError::Cancelled);
            }
            Err(e) => {
                log::debug!(
                    target: CONFLICT_LOG_TARGET,
                    "source stats unavailable after {:.1}s of their {:.1}s share, keeping the caller's kinds and sizes: {}",
                    stat_deadline.elapsed().as_secs_f64(),
                    stat_deadline.total().as_secs_f64(),
                    LogError(&e)
                );
            }
        }
        Ok(())
    }
}

/// Drops the collisions that name a source itself, which the engines duplicate
/// silently instead of asking about.
///
/// The per-backend `scan_for_conflicts` can't do this: it gets `SourceItemInfo`,
/// a name and a size with no source path in it, so widening it would mean
/// touching three backends and every test double for a question one place can
/// answer. `routing::landings_on_a_source` is that one place, and it gives
/// the answer the engine that will actually run gives.
///
/// Every source is tried against every collision, rather than paired by the name
/// each collision carries. Identity is what the engines redirect on, and a batch
/// whose sources share a basename lands in ONE redirected destination, so a
/// collision is gone the moment ANY source turns out to be the item sitting
/// there. `landings_on_a_source` answers that by hashing each side once, so it
/// costs O(collisions + sources), ❌ never their product.
fn drop_self_collisions(
    conflicts: Vec<ScanConflict>,
    resolved_source: Option<&(Arc<dyn Volume>, Vec<AppPathBuf>)>,
    dest_volume: &Arc<dyn Volume>,
) -> Vec<ScanConflict> {
    let Some((source_volume, source_paths)) = resolved_source else {
        return conflicts;
    };
    // The backend built each row's path: read it as a listed row, so a POSIX server's
    // `a\b.txt` is one name on Windows. A row no typed reading takes (a `..`) is no
    // source, so its collision stays.
    let dest_paths: Vec<Option<AppPathBuf>> = conflicts
        .iter()
        .map(|conflict| {
            AppPath::from_listed_row(&conflict.dest_path)
                .ok()
                .map(std::borrow::Cow::into_owned)
        })
        .collect();
    let readable: Vec<&AppPath> = dest_paths.iter().flatten().map(AppPathBuf::as_app_path).collect();
    let mut lands_on_a_source = landings_on_a_source(source_volume, source_paths, dest_volume, &readable).into_iter();
    conflicts
        .into_iter()
        .zip(dest_paths)
        .filter(|(_, dest_path)| dest_path.is_none() || !lands_on_a_source.next().unwrap_or(false))
        .map(|(conflict, _)| conflict)
        .collect()
}

/// Races a leg against the dialog's cancel, the cancel first when both are ready.
async fn unless_cancelled<T>(
    cancel: &CancellationToken,
    leg: impl Future<Output = Result<T, VolumeScanError>>,
) -> Result<T, VolumeScanError> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(VolumeScanError::Cancelled),
        answer = leg => answer,
    }
}

/// A check the dialog stopped: nothing went wrong, so DEBUG.
fn log_cancelled(deadline: &Deadline) {
    log::debug!(
        target: CONFLICT_LOG_TARGET,
        "conflict check cancelled after {:.1}s",
        deadline.elapsed().as_secs_f64()
    );
}

/// The one line a check that couldn't answer leaves behind. WARN, because the
/// dialog is about to tell the user it doesn't know what's at their destination,
/// and that's exactly the state worth noticing in a log. A cancel is no such
/// state (`log_cancelled`).
fn log_conflict_outcome(deadline: &Deadline, what: &str, e: &VolumeScanError) {
    if matches!(e, VolumeScanError::Cancelled) {
        log_cancelled(deadline);
        return;
    }
    log::warn!(
        target: CONFLICT_LOG_TARGET,
        "conflict check gave up after {:.1}s: {} ({})",
        deadline.elapsed().as_secs_f64(),
        what,
        LogError(e)
    );
}

/// Stats each top-level source path: from a watched pane listing where one
/// holds it, otherwise one `get_metadata` apiece, concurrently.
///
/// ❗ Deliberately NOT `scan_for_copy_batch`: that walks a directory source's
/// whole subtree to produce a recursive `total_bytes`, and the only two fields
/// the conflict check wants — `is_directory`, and a FILE's size — need a plain
/// stat. On a single directory source the SMB and SFTP backends take their
/// `paths.len() == 1` fast path straight into `scan_recursive`, so a 119k-file
/// folder spent the entire conflict budget on a number the merge below throws
/// away (a real user's copy, 2026-08-27, `ERR-AYVM4`).
///
/// ❗ The pane comes first because a paste's sources almost always sit in the
/// folder a pane shows, and a stat isn't always cheap: MTP has no single-file
/// stat, so each one lists the whole parent. Fanned out 16 at a time, a
/// 101-photo paste out of `/DCIM/Camera` queued sixteen 818-entry listings back
/// to back while the copy waited (`ERR-44S2Q`).
///
/// A path the source can't stat is simply absent from the result; the merge
/// leaves the caller's values in place for it.
async fn stat_source_paths(
    listings: &dyn ListingHost,
    source_volume: &Arc<dyn Volume>,
    source_volume_id: &VolumeId,
    paths: &[AppPathBuf],
    cancel: CancellationToken,
) -> Vec<(AppPathBuf, FileEntry)> {
    use futures_util::stream::{self, StreamExt};

    let (mut stats, unanswered) = stats_from_watched_panes(listings, source_volume_id, paths);
    let stated: Vec<(AppPathBuf, FileEntry)> = stream::iter(unanswered)
        // A cancelled check issues no further stat; the ones in flight finish.
        .take_until(cancel.cancelled_owned())
        .map(|path| async move {
            let entry = source_volume.get_metadata(&path).await.ok()?;
            Some((path, entry))
        })
        .buffer_unordered(SOURCE_STAT_CONCURRENCY)
        .filter_map(|hit| async move { hit })
        .collect()
        .await;
    stats.extend(stated);
    stats
}

/// Splits `paths` into the stats a watched pane listing already answers and the
/// paths that still need one, asking the fresh-listing oracle once per parent
/// folder, never once per path.
///
/// Only a listing a live watch keeps fresh answers (`Listings::authoritative_listing`),
/// the same bar the delete walker and the copy scan hold a cached entry to.
fn stats_from_watched_panes(
    listings: &dyn ListingHost,
    source_volume_id: &VolumeId,
    paths: &[AppPathBuf],
) -> (Vec<(AppPathBuf, FileEntry)>, Vec<AppPathBuf>) {
    use std::collections::HashMap;

    // Split by the app path, so on Windows a POSIX server's `a\b.txt` is one name in
    // its folder. A root has no folder to list it in: it's stated.
    let mut by_parent: HashMap<&AppPath, Vec<&AppPathBuf>> = HashMap::new();
    let mut unanswered = Vec::new();
    for path in paths {
        match path.parent() {
            Some(parent) => by_parent.entry(parent).or_default().push(path),
            None => unanswered.push(path.clone()),
        }
    }

    let source_volume_id = source_volume_id.clone();
    let mut answered = Vec::new();
    for (parent, children) in by_parent {
        let listing = listings.authoritative_listing(&source_volume_id, parent);
        let by_name: HashMap<std::borrow::Cow<'_, str>, &FileEntry> = listing
            .iter()
            .flatten()
            .map(|entry| (entry.name.wire(), entry))
            .collect();
        for path in children {
            match path.file_name().and_then(|name| by_name.get(&*name.wire())) {
                Some(entry) => answered.push((path.clone(), (*entry).clone())),
                None => unanswered.push(path.clone()),
            }
        }
    }
    (answered, unanswered)
}

/// Overlays authoritative `is_directory` + `size` from the source-volume stats
/// onto each collision's source side, matched by base filename.
///
/// The match key is the path's final component, which is exactly the `name`
/// the FE derives for each `SourceItemInput` and the backend echoes as the
/// collision's `source_path`. A collision with no stat hit keeps the values the
/// caller sent (the safe fallback). A directory keeps the caller's `size` too: a
/// directory's conflict-UI size is meaningless and the dir-dir case never
/// renders one.
fn merge_source_sides_from_stats(
    conflicts: &mut [ScanConflict],
    stats: &[(AppPathBuf, FileEntry)],
    single_source: Option<&AppPath>,
) {
    use std::collections::HashMap;
    let by_name: HashMap<std::borrow::Cow<'_, str>, &FileEntry> = stats
        .iter()
        .filter_map(|(path, entry)| path.file_name().map(|n| (n.wire(), entry)))
        .collect();
    // One explicit target name may differ from its original source basename.
    // Bind that alias by the actual stat path, never by a guessed filename.
    let bound_entry = single_source
        .filter(|_| conflicts.len() == 1)
        .and_then(|source| stats.iter().find(|(path, _)| path == source).map(|(_, entry)| entry));
    for conflict in conflicts.iter_mut() {
        if let Some(entry) = bound_entry.or_else(|| by_name.get(conflict.source_path.as_str()).copied()) {
            conflict.source_is_directory = entry.is_directory;
            if !entry.is_directory
                && let Some(size) = entry.size
            {
                conflict.source_size = size;
            }
        }
    }
}

/// How long the whole conflict check may take before it answers "I couldn't".
///
/// One budget for every leg, not one per leg. 30 s is the tier this codebase
/// already gives a recursive scan over IPC, and it's what the dialog's spinner
/// is sized against.
pub const CONFLICT_CHECK_BUDGET: Duration = Duration::from_secs(30);

/// What share of the budget the OPTIONAL source-stat leg may spend: `1/N` of it.
///
/// The leg after it is the destination scan, which is the one that actually
/// answers "does this clash?". Letting an optional leg run to the shared
/// deadline leaves that one with zero budget, so it fails instantly and the
/// dialog reports a destination timeout for a destination it never asked.
const SOURCE_STAT_BUDGET_DIVISOR: u32 = 3;

/// How many top-level source paths to stat at once.
///
/// Each is one round trip on a remote backend, so a wide selection wants
/// overlap; the cap keeps a 10k-item selection from opening 10k of them.
const SOURCE_STAT_CONCURRENCY: usize = 16;

/// The log target every conflict-check line carries.
const CONFLICT_LOG_TARGET: &str = "conflict_scan";

/// Input type for source item information (used by `scan_volume_for_conflicts`).
#[derive(Debug, Clone, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SourceItemInput {
    /// File/directory name.
    pub name: String,
    /// Size in bytes.
    pub size: u64,
    /// Modification time (Unix timestamp in seconds).
    pub modified: Option<i64>,
    /// `true` when the source item is a directory. The FE has this from the
    /// `FileEntry` it already holds; it lets `scan_for_conflicts` flag a
    /// dir-vs-dir collision the FE can classify as a silent merge.
    #[serde(default)]
    pub is_directory: bool,
}

#[cfg(test)]
#[path = "conflict_preflight_tests.rs"]
mod tests;

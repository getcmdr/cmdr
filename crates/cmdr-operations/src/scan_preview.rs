//! Scan preview subsystem for the Copy dialog.
//!
//! Provides background scanning that feeds live stats to the frontend before
//! the actual copy starts. Results are cached so the copy can skip a redundant
//! scan.
//!
//! ## What a worker owes its preview
//!
//! Each worker ends by publishing a terminal OUTCOME through `settle_preview`
//! — complete with its result, errored with the typed failure a waiting
//! operation reports (`settle_failed_preview`), or cancelled — in the
//! same write that retires the in-flight state. An operation waiting on the preview may not
//! spawn for minutes behind a busy lane, so "look it up and find nothing" is
//! the common case rather than the rare one, and "nothing" would be ambiguous
//! four ways: complete-and-consumed, errored, cancelled, and never-existed.
//!
//! ⚠️ The `Cancelled` outcome comes from the worker's own cancel flag at its
//! exit, ❌ never from which event fired. A genuinely cancelled walk returns an
//! error (the local walk's `on_cancelled` string, the volume path's
//! `VolumeError::Cancelled`), so classifying on the event would reach the
//! operation as a FAILURE whose message happens to say "cancelled", and
//! recovering the truth from that message would be string-matching on the
//! control path.
//!
//! ## The progress bridge
//!
//! When an operation has claimed a preview, each progress tick is ALSO
//! republished under that operation's id as a scanning-phase `write-progress`
//! (`super::scan_bridge`). Both events keep firing: a pre-confirm dialog may
//! still be watching the same preview by `previewId`, and it has no operation
//! to watch instead.

//!
//! ## Layout
//!
//! This file holds the lifecycle API the IPC commands call (start, totals,
//! cancel) and the one settle both workers share on failure. The workers build
//! their own tallies and share nothing else: `local` walks the local filesystem
//! (with the compress-estimate sampler), and `volume` scans through a `Volume`
//! with the fresh-listing oracle in front.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::Operations;
use super::event_sinks::ScanPreviewEventSink;
use super::scan_cache::{ScanOutcome, ScanPreviews};
use super::scan_watchdog::{SCAN_INACTIVITY_LIMIT, ScanTarget, ScanWatchdog};
use super::state::ScanPreviewState;
use super::types::{
    ScanPreviewErrorEvent, ScanPreviewPurpose, ScanPreviewRefusal, ScanPreviewStartResult, WriteOperationError,
};
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::deadline::{DeadlineError, timeout_detached_typed};
use cmdr_fs::volume::{Volume, VolumeId};

/// How long the routed pick may take before the preview reads the parent volume instead.
const ROUTED_PICK_LIMIT: Duration = Duration::from_secs(15);

#[cfg(not(target_family = "wasm"))]
mod local;
mod name_tally;
mod volume;

#[cfg(not(target_family = "wasm"))]
pub(super) use local::run_scan_preview;
#[cfg(test)]
pub(super) use volume::count_selected_links_as_links;
pub(super) use volume::entry_in_parent_listing;
#[cfg(test)]
pub(super) use volume::run_oracle_aware_batch_scan;
pub(super) use volume::run_volume_scan_preview;

impl Operations {
    /// Starts a scan preview for the Copy dialog, reporting through `events`.
    /// Returns the preview_id, which the operation names to consume the walk.
    ///
    /// `preview_id` is the CALLER's: the dialog mints it before it asks, so its
    /// Cancel can free the preview by id while this call is still on its way
    /// (`cancel_scan_preview`). A cancel that lands first leaves a tombstone, and
    /// this start then walks nothing (`ScanPreviews::register_preview`).
    ///
    /// `source_volume_id` identifies the volume the sources live on, and the engine picks
    /// what reads them (`scan_source_volume`): a source a route serves (inside a `.zip`, or
    /// inside a repo's `.git` trees) scans through that read-only volume; the local disk's id
    /// takes the `std::fs` walk; any other id scans through the `Volume` the host holds for
    /// it, enabling MTP and other non-local volumes to produce scan previews. The id is also
    /// what the fresh-listing oracle (`Listings::authoritative_listing`) uses to short-circuit
    /// re-reading directories that an open pane is already keeping in sync. Pass `"root"` for
    /// local-FS scans.
    /// `purpose` says which dialog the walk serves. A transfer's walk also builds
    /// the operation's live tree (`super::transfer_tree`), carried to the
    /// operation in the cached result. A compress's LOCAL walk samples a
    /// compressed-size estimate (`compress_estimate`); a volume walk never samples.
    /// A DELETE preview over the person's own home folder, or a folder holding
    /// it, refuses before anything walks (`home_folder.rs`).
    /// `leaves_out` is what the transfer will leave out: OS junk (`cmdr_fs::os_junk_files`)
    /// and, for a copy, what "Only some files" doesn't take (`cmdr_fs::copy_filter`). The walk
    /// leaves the same files out, and the dialog starts a new preview when the person changes
    /// either. A delete passes `Include`.
    #[allow(
        clippy::too_many_arguments,
        reason = "the IPC command's arguments, one each: which preview, what to walk, where, how often to report, and what for"
    )]
    pub async fn start_scan_preview(
        &self,
        events: Arc<dyn ScanPreviewEventSink>,
        preview_id: String,
        sources: Vec<AppPathBuf>,
        source_volume_id: VolumeId,
        progress_interval_ms: u64,
        purpose: ScanPreviewPurpose,
        leaves_out: impl Into<cmdr_fs::volume::LeftOutFiles>,
    ) -> Result<ScanPreviewStartResult, ScanPreviewRefusal> {
        // A path the list names twice is one item, as the operation it previews
        // reads it (`wire_paths::distinct_sources`), so the totals match.
        let root = self.serving_root(&source_volume_id).await;
        let sources = crate::wire_paths::distinct_sources(root.places(sources));
        // A delete of the person's own home folder, or a folder holding it, is
        // refused at its start (`home_folder.rs`); refusing here too lets the
        // dialog say so up front, without sizing up the whole disk first.
        if purpose == ScanPreviewPurpose::Delete
            && let Some(hit) = self.home_folder_hit(&source_volume_id, &sources)
        {
            return Err(ScanPreviewRefusal::HomeFolder {
                path: hit.path,
                relation: hit.relation,
            });
        }
        let preview_id_clone = preview_id.clone();
        // `None` means "walk the local disk"; a host with no local disk (the browser
        // demo) walks the volume its id names instead.
        let source_volume = self.scan_source_volume(&source_volume_id, sources.first()).await?;

        let state = Arc::new(ScanPreviewState {
            cancelled: AtomicBool::new(false),
            progress_interval: Duration::from_millis(progress_interval_ms),
            leaves_out: leaves_out.into(),
        });

        if !self
            .stores()
            .previews()
            .register_preview(preview_id.clone(), Arc::clone(&state))
        {
            // Cancelled before it got here (the dialog closed while this call was
            // in flight): there's nobody to walk for.
            log::debug!(
                target: "cmdr_operations",
                "scan preview {preview_id} was cancelled before it started; walking nothing"
            );
            return Ok(ScanPreviewStartResult { preview_id });
        }

        // Bounds the walk by INACTIVITY and narrates it in the log. Started here,
        // before either worker spawns, so a walk that wedges on its very first
        // syscall is still bounded — the workers only feed it.
        let watchdog = ScanWatchdog::start(
            self,
            preview_id.clone(),
            ScanTarget::of_app(&sources, &source_volume_id),
            SCAN_INACTIVITY_LIMIT,
            Arc::clone(&state),
            Arc::clone(&events),
        );

        // Spawn background task. The walk holds the engine until it settles.
        // A volume scan is async, so it runs on the engine's runtime; a local
        // scan walks `std::fs` on a thread of its own (no runtime needed).
        let engine = self.clone();
        if let Some(volume) = source_volume {
            self.host().runtime().spawn(async move {
                run_volume_scan_preview(
                    engine,
                    events,
                    preview_id_clone,
                    sources,
                    volume,
                    source_volume_id,
                    state,
                    purpose,
                    watchdog,
                )
                .await;
            });
        } else {
            #[cfg(target_family = "wasm")]
            {
                // No local disk here and no volume under the id: nothing to walk.
                if watchdog.claim_outcome() {
                    let path = sources.first().map(|p| p.wire().into_owned()).unwrap_or_default();
                    let error = WriteOperationError::SourceNoLongerConnected { path };
                    settle_failed_preview(self.stores().previews(), &*events, &watchdog, preview_id.clone(), error);
                }
            }
            #[cfg(not(target_family = "wasm"))]
            {
                // The local walk speaks `std::path`: the sources cross once, as every local
                // start's do (`wire_paths::start_native`), and one with no native spelling
                // settles the preview failed, as the start would refuse it.
                let engine_sources = match crate::wire_paths::start_natives(&sources) {
                    Ok(engine_sources) => engine_sources,
                    Err(error) => {
                        if watchdog.claim_outcome() {
                            settle_failed_preview(
                                self.stores().previews(),
                                &*events,
                                &watchdog,
                                preview_id.clone(),
                                error,
                            );
                        }
                        return Ok(ScanPreviewStartResult { preview_id });
                    }
                };
                // The same panic a bare `thread::spawn` raises when the OS refuses a
                // thread; the name is what's new.
                std::thread::Builder::new()
                    .name("cmdr-scan-preview".to_string())
                    .spawn(move || {
                        run_scan_preview(
                            &engine,
                            events,
                            preview_id_clone,
                            engine_sources,
                            state,
                            purpose,
                            watchdog,
                        );
                    })
                    .expect("the OS starts the scan preview's thread");
            }
        }

        Ok(ScanPreviewStartResult { preview_id })
    }

    /// The volume a scan preview reads, ahead of the walk. `None` means "scan the local
    /// disk directly" (the `std::fs` fast path); `Some` means scan through the `Volume`
    /// trait.
    ///
    /// Routes a source a ROUTE serves, inside a `.zip` or inside a repo's virtual `.git`
    /// trees, to that read-only volume, so the preview reads the entries the copy will
    /// actually read. Without it such a source (whose display volume id is the local parent
    /// drive) takes the local walk, finds 0 files because those paths have no inode, caches a
    /// 0-file preview, and the copy reuses it: the extract-out "cancelled after 0 files"
    /// stall, and the copy-out-of-a-snapshot dialog stuck forever on "Verifying before
    /// copy". The first source decides, as a selection lives in one folder. The `.zip` file
    /// itself is scanned as a plain file (one entry), never its contents, which is why the
    /// gate asks about a path INSIDE a route. `routes_over_its_parent` is pure string work,
    /// so ordinary local and remote scans pay nothing.
    ///
    /// A non-local id no volume answers for is refused: ❌ never fall back to `std::fs` for
    /// it, which walks an `adb://…` path on the Mac and fails behind a Retry that can't help.
    async fn scan_source_volume(
        &self,
        volume_id: &VolumeId,
        first_source: Option<&AppPathBuf>,
    ) -> Result<Option<Arc<dyn Volume>>, ScanPreviewRefusal> {
        let volumes = self.host().volumes();
        let routed_path = first_source
            .filter(|first| volumes.routes_over_its_parent(first))
            .cloned();
        let routed = match routed_path {
            Some(path) => {
                // Bounded, because confirming a REMOTE archive boundary is real network I/O
                // and this runs BEFORE the preview exists, so the scan watchdog, which
                // bounds everything after, can't cover it: a wedged share would hold the
                // dialog on its spinner with no preview to give up on. A deadline here
                // degrades to the parent volume below, which reaches a terminal outcome the
                // ordinary way.
                let (volumes, owned_id) = (self.host().volumes_arc(), volume_id.clone());
                let resolved = timeout_detached_typed(
                    ROUTED_PICK_LIMIT,
                    || DeadlineError::TimedOut,
                    |detail| DeadlineError::Unexpected { detail },
                    async move { Ok::<_, DeadlineError>(volumes.resolve(&owned_id, &path).await) },
                )
                .await;
                // The route gates whether we actually got the routed volume: a mislabeled
                // `.zip`, a `.git` that isn't a repository, or a switched-off portal all
                // fall through to the parent, which the branches below handle.
                resolved.ok().and_then(|r| r.is_routed().then_some(r.volume).flatten())
            }
            None => None,
        };
        if routed.is_some() {
            return Ok(routed);
        }
        if volumes.local_disk(volume_id).is_some() {
            return Ok(None);
        }
        volumes
            .get(volume_id)
            .map(Some)
            .ok_or_else(|| ScanPreviewRefusal::SourceNotConnected {
                volume_id: volume_id.clone(),
            })
    }

    /// Returns the cached totals from a completed scan preview, or `None` if the
    /// scan is still running, was cancelled, or errored. Test-only: the dialog
    /// mints its preview id before the start, so its listeners never miss an
    /// event and need no recovery read.
    #[cfg(any(test, feature = "testing"))]
    pub fn get_scan_preview_totals(&self, preview_id: &str) -> Option<super::types::ScanPreviewTotals> {
        self.stores().previews().cached_scan_totals(preview_id)
    }

    /// Cancels a running scan preview AND frees any cached result.
    ///
    /// Cancelling sets the in-flight cancel flag (a still-running scan exits
    /// promptly). Freeing the cached result covers the dialog-dismissed-after-scan-
    /// completed case: the FE calls this on every dialog teardown, regardless of
    /// whether the scan was still running, so a completed-but-unconsumed
    /// `CachedScanResult` (tens of thousands of `FileInfo`) doesn't linger until
    /// quit. Consuming the result for a started op goes through
    /// `take_cached_scan_result` instead, which already removes it.
    ///
    /// ⚠️ A preview an OPERATION has claimed is left alone. Its owner decides when
    /// it ends (`cancel_operation` reaches it through the operation's own cancel
    /// token), and freeing it from a dialog teardown would pull the result out from
    /// under a transfer that is waiting on it.
    pub fn cancel_scan_preview(&self, preview_id: &str) {
        let previews = self.stores().previews();
        if let Some(owner) = previews.claimed_operation(preview_id) {
            log::debug!(
                target: "cmdr_operations",
                "scan preview {preview_id} is owned by operation {owner}; leaving it to its operation"
            );
            return;
        }
        // Nothing registered yet: the start is still on its way (the dialog mints
        // the id before it asks). Leave a tombstone so it walks nothing.
        if previews.cancel_unregistered(preview_id) {
            return;
        }
        if let Some(state) = previews.in_flight_state(preview_id) {
            state.cancelled.store(true, Ordering::Relaxed);
        }
        previews.release_preview(preview_id);
    }

    /// The cost facts of a settled preview, without consuming it. See
    /// [`ScanPreviews::cached_cost_facts`].
    pub fn cached_cost_facts(&self, preview_id: &str) -> Option<super::ScanCostFacts> {
        self.stores().previews().cached_cost_facts(preview_id)
    }
}

/// Publishes a walk that stopped on an error: the typed failure for a waiting
/// operation, and the dialog's notice. The dialog reads only `timed_out` off its
/// event, so the message there is the failure's technical form, for the log.
fn settle_failed_preview(
    previews: &ScanPreviews,
    events: &dyn ScanPreviewEventSink,
    watchdog: &ScanWatchdog,
    preview_id: String,
    error: WriteOperationError,
) {
    watchdog.note_settled("stopped");
    let message = format!("{error:?}");
    previews.settle_preview(&preview_id, ScanOutcome::Error(error), None);
    events.emit_error(ScanPreviewErrorEvent {
        preview_id,
        message,
        timed_out: false,
    });
}

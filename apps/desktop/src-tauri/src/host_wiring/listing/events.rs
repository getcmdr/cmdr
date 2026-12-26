//! The listing engine's events, as this app's frontend hears them.
//!
//! The engine reports facts through `ListingEvents` (`cmdr_listing::host`);
//! [`TauriListingEvents`] is this app's answer, and the only place those facts
//! become wire events. It owns every policy on them: the typed `listing-error`
//! classification (with the damaged-archive, password, and cloud-provider
//! readings), the TCC restricted-empty-root hint, the PII-free analytics
//! category, and the bookkeeping around a listing's end (the MCP recent-errors
//! ring, the TCC-restricted set, the stale-mount check). The wire structs below
//! keep their names and derives, so the generated bindings don't move.
//!
//! Split in two so a test drives the whole policy without an `AppHandle`: the
//! payloads go out through a [`ListingWire`] (`AppHandle` in the app, a collector
//! in tests), the bookkeeping through [`ListingEndEffects`].

use cmdr_fs::app_path::{AppPath, AppPathBuf};

use serde::{Deserialize, Serialize};
use tauri_specta::Event;

use cmdr_fs::cloud_files::{CloudDownload, OnlineOnlyFile};
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::volume::friendly_error::{
    ListingError, archive_needs_password_listing_error, archive_unreadable_listing_error, enrich_with_provider_at,
    listing_error_at, listing_error_for_restricted_empty_root_at,
};
use cmdr_fs::volume::{ListingPhase, ListingProgress, VolumeError, VolumeId};
use cmdr_listing::host::{ListingEnd, ListingEvents};
use cmdr_listing::{DirectoryDiffBatch, ListingId, SortColumn, StalledOn};

use crate::network::share_list_volume::ShareListAccount;
use crate::network::smb_share_parent::ShareParent;
use crate::network::top_folder_parent::TopFolderParent;

// ============================================================================
// Wire payloads
// ============================================================================

/// Progress event payload
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
#[tauri_specta(event_name = "listing-progress")]
pub struct ListingProgressEvent {
    pub listing_id: String,
    pub loaded_count: usize,
    /// What the listing is doing before its first entry, when it has its own
    /// measure (a backup's index load); `None` while it only enumerates. Typed,
    /// so the frontend words it.
    pub phase: Option<ListingPhase>,
}

/// Completion event payload
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
#[tauri_specta(event_name = "listing-complete")]
pub struct ListingCompleteEvent {
    pub listing_id: String,
    pub total_count: usize,
    /// How many hidden items revealing hidden files would add, counted only when
    /// `total_count` is zero: what the pane's empty state says. Zero otherwise.
    pub hidden_count: usize,
    /// How many files the volume holds that no listing of it shows: an archive's, whose names
    /// aren't safe to show or whose place another entry takes. The pane says so in one line, in
    /// every folder of the archive. Zero everywhere else.
    pub unlisted_count: usize,
    /// Root path of the volume this listing belongs to
    pub volume_root: String,
    /// The directory in its volume's own spelling, when that differs from the
    /// path the listing was asked for: a foreign path (typed, restored, carried
    /// over from the kernel mount) that a byte-exact volume stores under another
    /// spelling (`foreign_path.rs`). The pane adopts it, so its tab, history, and
    /// every child path carry the stored bytes. `None` for a path that listed as
    /// given, which is nearly every listing.
    pub stored_path: Option<String>,
    /// The column the rows are ordered by: the requested one, or Modified when
    /// it's a date this volume doesn't record. The pane keeps its requested
    /// column; this only says which date its rows follow.
    pub effective_sort_by: SortColumn,
    /// Where `..` leads out of an SMB share, on a listing of the share's top folder
    /// (#1238); `None` for every other listing. It rides the listing so the pane knows
    /// whether its top folder has a `..` row in the frame its rows land, and so every
    /// top-folder listing refreshes the answer: one asked before the share's mount was
    /// up never sticks (`network/smb_share_parent.rs`).
    pub share_parent: Option<ShareParent>,
    /// Whether the listed folder is its volume's root (`listed_path == volume_root`, in the
    /// backend's own spelling): the pane's `..` question, ❌ never a string compare of the
    /// pane's path with `volume_root`, whose spellings drift (`s3://k@h:443` beside
    /// `s3://k@h:443/`).
    pub at_volume_top: bool,
    /// Where `..` leads when it isn't the folder above: out of a server's top folder (a share
    /// list, a share, a place, a bucket; `network/top_folder_parent.rs`). `None` elsewhere.
    pub top_folder_parent: Option<TopFolderParent>,
    /// Who a server's share list (`smb://<server>` on the `network` volume) signed in as,
    /// for the pane's "as `<account>`"; `None` for every other listing, and for a share list
    /// answered from the cache, which doesn't say. Memory only, read on the way out.
    pub share_list_account: Option<ShareListAccount>,
}

/// Error event payload
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
#[tauri_specta(event_name = "listing-error")]
pub struct ListingErrorEvent {
    pub listing_id: String,
    /// Raw message kept for the FE's non-display logic (MTP fallback, deleted-path
    /// detection); the user-facing copy is rendered from `error`.
    pub message: String,
    /// Typed, word-free classification when available. `None` for internal errors
    /// (task panics). The FE renders all copy from this.
    pub error: Option<ListingError>,
    /// Where `..` leads from the folder that failed, when it's a server's top folder
    /// (`network/top_folder_parent.rs`): the error screen's way up, with no listing to carry it.
    pub top_folder_parent: Option<TopFolderParent>,
}

/// Cancelled event payload
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
#[tauri_specta(event_name = "listing-cancelled")]
pub struct ListingCancelledEvent {
    pub listing_id: String,
}

/// Read-complete event payload (emitted when read_dir finishes, before sorting/caching)
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
#[tauri_specta(event_name = "listing-read-complete")]
pub struct ListingReadCompleteEvent {
    pub listing_id: String,
    pub total_count: usize,
}

/// Opening event payload (emitted just before read_dir starts - the slow part for network folders)
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
#[tauri_specta(event_name = "listing-opening")]
pub struct ListingOpeningEvent {
    pub listing_id: String,
}

/// Stalled event payload: the read has gone `StallPolicy::stall_after` without
/// a new entry. The listing keeps waiting and retrying (`stall.rs`); a later
/// progress, complete, error, or cancelled event for the same id supersedes it.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
#[tauri_specta(event_name = "listing-stalled")]
pub struct ListingStalledEvent {
    pub listing_id: String,
    /// What the folder lives on, which picks the screen's wording (`stalled_on.rs`).
    pub stalled_on: StalledOn,
    /// The cloud-only file the listing waits on while its provider downloads it (an
    /// archive's own file), which the screen says instead: nothing is stuck
    /// (getcmdr/cmdr#1934). `None` for every other stall.
    pub cloud_download: Option<CloudDownload>,
}

/// The wire's `listing-stalled` for the engine's report, the cloud-only file's provider named
/// off the folder it sits in under `home` (no I/O).
pub(crate) fn stalled_event(
    listing_id: &ListingId,
    stalled_on: StalledOn,
    cloud_file: Option<&OnlineOnlyFile>,
    home: Option<&std::path::Path>,
) -> ListingStalledEvent {
    ListingStalledEvent {
        listing_id: listing_id.to_string(),
        stalled_on,
        cloud_download: cloud_file.map(|file| CloudDownload::of(file, home)),
    }
}

/// `directory-diff` event sent to the frontend.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryDiff {
    pub listing_id: String,
    pub batches: Vec<DirectoryDiffBatch>,
}

/// `listing-respelled`: an open listing now shows its directory under another
/// spelling of the same path, which the pane adopts as its own.
///
/// Sent after a backend swap re-reads a listing (`foreign_path.rs`'s
/// `respell_listings_on_volume`); a listing that lands on a stored spelling when
/// it's first opened says so in `listing-complete` instead.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
#[tauri_specta(event_name = "listing-respelled")]
pub struct ListingRespelledEvent {
    pub listing_id: String,
    /// The directory in its volume's own spelling.
    pub path: String,
}

// ============================================================================
// Where the payloads go
// ============================================================================

/// Sends the listing wire events. Production: the `AppHandle`. Tests: a
/// collector that keeps them for assertion.
pub(crate) trait ListingWire: Send + Sync {
    fn emit_opening(&self, listing_id: &ListingId);
    fn emit_stalled(&self, event: ListingStalledEvent);
    fn emit_progress(&self, listing_id: &ListingId, loaded_count: usize, phase: Option<ListingPhase>);
    fn emit_read_complete(&self, listing_id: &ListingId, total_count: usize);
    fn emit_complete(&self, event: ListingCompleteEvent);
    fn emit_error(&self, event: ListingErrorEvent);
    fn emit_cancelled(&self, listing_id: &ListingId);
    fn emit_diff(&self, listing_id: &ListingId, batches: Vec<DirectoryDiffBatch>);
    fn emit_respelled(&self, listing_id: &ListingId, path: &AppPath);
}

impl ListingWire for tauri::AppHandle {
    fn emit_opening(&self, listing_id: &ListingId) {
        let _ = ListingOpeningEvent {
            listing_id: listing_id.to_string(),
        }
        .emit(self);
    }

    fn emit_stalled(&self, event: ListingStalledEvent) {
        let _ = event.emit(self);
    }

    fn emit_progress(&self, listing_id: &ListingId, loaded_count: usize, phase: Option<ListingPhase>) {
        let _ = ListingProgressEvent {
            listing_id: listing_id.to_string(),
            loaded_count,
            phase,
        }
        .emit(self);
    }

    fn emit_read_complete(&self, listing_id: &ListingId, total_count: usize) {
        let _ = ListingReadCompleteEvent {
            listing_id: listing_id.to_string(),
            total_count,
        }
        .emit(self);
    }

    fn emit_complete(&self, event: ListingCompleteEvent) {
        let _ = event.emit(self);
    }

    fn emit_error(&self, event: ListingErrorEvent) {
        // PII-free analytics: a listing failed with a categorized error. Only the
        // category enum crosses; never the path, message, or any provider detail.
        if let Some(category) = error_analytics_category(event.error.as_ref()) {
            crate::analytics::events::capture("error_encountered", serde_json::json!({ "category": category }));
        }
        let _ = event.emit(self);
    }

    fn emit_cancelled(&self, listing_id: &ListingId) {
        let _ = ListingCancelledEvent {
            listing_id: listing_id.to_string(),
        }
        .emit(self);
    }

    fn emit_diff(&self, listing_id: &ListingId, batches: Vec<DirectoryDiffBatch>) {
        let diff = DirectoryDiff {
            listing_id: listing_id.to_string(),
            batches,
        };
        if let Err(e) = diff.emit(self) {
            // allowed-log-private: Tauri's emit error, which names no path
            log::warn!("diff_emitter: couldn't emit batched event: {}", e);
        }
    }

    fn emit_respelled(&self, listing_id: &ListingId, path: &AppPath) {
        let event = ListingRespelledEvent {
            listing_id: listing_id.to_string(),
            path: path.wire().into_owned(),
        };
        if let Err(e) = event.emit(self) {
            // allowed-log-private: Tauri's emit error, which names no path
            log::warn!("respell_listing: couldn't emit listing-respelled: {e}");
        }
    }
}

/// The analytics category a `listing-error` reports: the classification's
/// category enum as its wire string, and nothing else (no path, message, or
/// provider). `None` for an unclassified error, which reports nothing.
pub(crate) fn error_analytics_category(error: Option<&ListingError>) -> Option<String> {
    let error = error?;
    serde_json::to_value(error.category)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
}

// ============================================================================
// The bookkeeping around a listing's end
// ============================================================================

/// What a streaming listing's end does outside its own events. Production
/// answers with [`AppListingEndEffects`]; a test records the calls.
pub(crate) trait ListingEndEffects: Send + Sync {
    /// Records a failed listing into the MCP recent-errors ring.
    fn record_recent_error(
        &self,
        listing_id: &ListingId,
        volume_id: &VolumeId,
        path: &AppPath,
        message: &str,
        error: &ListingError,
    );
    /// Records a `PermissionDenied` path as possibly TCC-restricted.
    fn record_denial(&self, path: &AppPath);
    /// Drops `path` from the TCC-restricted set.
    fn clear_restricted(&self, path: &AppPath);
    /// Hands a listing's error to the volume's stale-mount check.
    fn note_root_failure(&self, volume_id: &VolumeId, error: &VolumeError);
    /// Where `..` leads out of the SMB share behind `volume_id`, for a listing of its
    /// top folder. ❗ Memory and the cached mount table only: it runs on the listing's
    /// way out.
    fn share_parent(&self, volume_id: &VolumeId) -> Option<ShareParent>;
    /// Where `..` leads from `path` on `volume_id` when it isn't the folder above
    /// (`network::top_folder_parent::top_folder_parent_of`), `share` being what
    /// [`Self::share_parent`] said. ❗ Memory, the stores, and the mount table only.
    fn top_folder_parent(
        &self,
        volume_id: &VolumeId,
        path: &AppPath,
        at_volume_top: bool,
        share: Option<&ShareParent>,
    ) -> Option<TopFolderParent>;
    /// The root of the volume `volume_id`, for a failed listing that carries none. Memory only.
    fn volume_root(&self, volume_id: &VolumeId) -> Option<AppPathBuf>;
    /// The account the share list at `path` on `volume_id` signed in as, or `None` when
    /// it's no share list. ❗ Memory only: it runs on every listing's way out.
    fn share_list_account(&self, volume_id: &VolumeId, path: &AppPath) -> Option<ShareListAccount>;
}

/// The app's answers to [`ListingEndEffects`].
pub(crate) struct AppListingEndEffects;

impl ListingEndEffects for AppListingEndEffects {
    fn record_recent_error(
        &self,
        listing_id: &ListingId,
        volume_id: &VolumeId,
        path: &AppPath,
        message: &str,
        error: &ListingError,
    ) {
        cmdr_ui_state::listing_errors::record(listing_id, volume_id, &path.wire(), message, Some(error));
    }

    // The TCC-restricted set is the OS's, keyed by native paths: a path with no
    // native spelling (a server URL) is never TCC-gated, so it has nothing to
    // record or clear.
    fn record_denial(&self, path: &AppPath) {
        if let Ok(native) = path.to_native() {
            crate::restricted_paths::record_denial(native);
        }
    }

    fn clear_restricted(&self, path: &AppPath) {
        if let Ok(native) = path.to_native() {
            crate::restricted_paths::clear_path(native);
        }
    }

    fn note_root_failure(&self, volume_id: &VolumeId, error: &VolumeError) {
        crate::file_system::volume::note_root_failure(volume_id.as_str(), error);
    }

    fn share_parent(&self, volume_id: &VolumeId) -> Option<ShareParent> {
        crate::network::smb_share_parent::share_parent_of(
            crate::network_host::network().live.registry,
            volume_id.as_str(),
        )
    }

    fn top_folder_parent(
        &self,
        volume_id: &VolumeId,
        path: &AppPath,
        at_volume_top: bool,
        share: Option<&ShareParent>,
    ) -> Option<TopFolderParent> {
        crate::network::top_folder_parent::top_folder_parent_of(
            crate::network_host::network().live.registry,
            volume_id.as_str(),
            &path.wire(),
            at_volume_top,
            share,
        )
    }

    fn volume_root(&self, volume_id: &VolumeId) -> Option<AppPathBuf> {
        let volume = crate::volume_registry::get_volume_manager().get(volume_id)?;
        Some(volume.root().to_owned())
    }

    fn share_list_account(&self, volume_id: &VolumeId, path: &AppPath) -> Option<ShareListAccount> {
        crate::network::share_list_volume::listed_account(
            crate::network_host::network().live.registry,
            volume_id.as_str(),
            path,
        )
    }
}

// ============================================================================
// The adapter
// ============================================================================

/// This app's `ListingEvents`: the engine's facts, turned into wire events and
/// the bookkeeping around them.
pub(crate) struct TauriListingEvents<W = tauri::AppHandle, E = AppListingEndEffects> {
    wire: W,
    effects: E,
}

impl TauriListingEvents {
    /// The app's wiring: events to the frontend, bookkeeping into the app.
    pub(crate) fn new(app: tauri::AppHandle) -> Self {
        Self::with(app, AppListingEndEffects)
    }
}

impl<W: ListingWire, E: ListingEndEffects> TauriListingEvents<W, E> {
    /// The same policy over another wire and other bookkeeping (tests).
    pub(crate) fn with(wire: W, effects: E) -> Self {
        Self { wire, effects }
    }

    /// A listing that landed in the cache: `listing-complete`, or the
    /// restricted-empty-root hint in its place.
    fn complete(&self, listing_id: &ListingId, end: Completed<'_>) {
        // Restricted-empty hint: if the listing succeeded but the read found nothing AT
        // the volume root (a root holding only hidden items doesn't count: the read saw
        // it, so the pane says how many it hides), and the volume is one we know is commonly hidden by macOS TCC
        // (e.g. iCloud Drive without Full Disk Access), surface a friendly hint instead
        // of a blank pane. Real "I have zero files at the volume root" is rare enough
        // that this hint is acceptable noise, and the FE shows a "Try again" button.
        if end.empty_at_volume_root
            && let Some(listing_error) = listing_error_for_restricted_empty_root_at(end.volume_id, end.listed_path)
        {
            let message = listing_error.raw_detail.clone();
            self.effects
                .record_recent_error(listing_id, end.volume_id, end.listed_path, &message, &listing_error);
            let top_folder_parent = self
                .effects
                .top_folder_parent(end.volume_id, end.listed_path, true, None);
            self.wire.emit_error(ListingErrorEvent {
                listing_id: listing_id.to_string(),
                message,
                error: Some(listing_error),
                top_folder_parent,
            });
            return;
        }
        // The engine's, ❌ never `listed_path == volume_root`: at an archive's root that compare
        // is true, and the share's `..` would take the person out of the archive to the
        // server's share list (cmdr-reports#130). Asked only for the top folder: that's the
        // one folder whose `..` it decides.
        let at_volume_top = end.at_volume_top;
        let share_parent = at_volume_top
            .then(|| self.effects.share_parent(end.volume_id))
            .flatten();
        let top_folder_parent =
            self.effects
                .top_folder_parent(end.volume_id, end.listed_path, at_volume_top, share_parent.as_ref());
        self.wire.emit_complete(ListingCompleteEvent {
            listing_id: listing_id.to_string(),
            total_count: end.total_count,
            hidden_count: end.hidden_count,
            unlisted_count: end.unlisted_count,
            volume_root: end.volume_root.wire().into_owned(),
            stored_path: end.stored_path.map(|path| path.wire().into_owned()),
            effective_sort_by: end.effective_sort_by,
            share_parent,
            at_volume_top,
            top_folder_parent,
            share_list_account: self.effects.share_list_account(end.volume_id, end.listed_path),
        });
    }

    /// A failed read: classified into a `listing-error`, with the app bookkeeping
    /// around it.
    fn failed(&self, listing_id: &ListingId, volume_id: &VolumeId, path: &AppPath, e: VolumeError) {
        // A failed `.zip` browse gets the dedicated "this archive can't be
        // opened" copy only when the archive itself is the problem
        // ([`reads_as_unreadable_archive`]). A faulted read (a timeout, a cloud
        // provider that didn't deliver) takes the generic path, with its errno's
        // Retry and the provider's name (getcmdr/cmdr#1934). A valid archive with
        // a missing inner path stays `NotFound` (not an integrity fault).
        let listing_error = if let VolumeError::NeedsPassword {
            container,
            wrong_attempt,
        } = e
        {
            // A HEADER-encrypted archive or a locked repo needs its password to
            // even list; the FE renders a password prompt, not an error pane.
            // Skip provider enrichment (no cloud suggestion on a password prompt).
            archive_needs_password_listing_error(container, wrong_attempt)
        } else if reads_as_unreadable_archive(&e, || targets_archive_file(path)) {
            archive_unreadable_listing_error()
        } else if e.is_archive_verdict() {
            // The archive itself: no cloud provider's advice (sync, sign in)
            // makes it smaller, less nested, or whole, so it keeps its own
            // suggestion. A read that failed on the way in isn't one, and does
            // get the provider's.
            listing_error_at(&e, path)
        } else {
            let mut generic = listing_error_at(&e, path);
            enrich_with_provider_at(&mut generic, path);
            generic
        };
        if matches!(&e, VolumeError::PermissionDenied { .. }) {
            self.effects.record_denial(path);
        }
        // A stale-mount errno here is the only evidence we ever get that
        // the volume's active mount died: probing for it would block on
        // the wedged mount itself. If the same filesystem is reachable
        // through another mount, this moves the volume there.
        self.effects.note_root_failure(volume_id, &e);
        let message = e.to_string();
        // Record into the MCP recent-errors ring buffer so `cmdr://state`
        // surfaces what just failed, without callers grepping the log file.
        self.effects
            .record_recent_error(listing_id, volume_id, path, &message, &listing_error);
        // One line per failed listing, carrying the TYPED reason, so a log
        // answers "why did this listing fail" without reading code.
        log::debug!(
            "listing {listing_id} on volume {volume_id} ended in error: {:?} ({:?}){}",
            // allowed-log-private: a `ListingErrorReason`, a closed enum of our own
            listing_error.reason,
            listing_error.category,
            e.errno_field(),
        );
        // The error screen's way up: a failed server top folder has no listing to carry it.
        let at_volume_top = self.effects.volume_root(volume_id).is_some_and(|root| *root == *path);
        let share_parent = at_volume_top.then(|| self.effects.share_parent(volume_id)).flatten();
        let top_folder_parent = self
            .effects
            .top_folder_parent(volume_id, path, at_volume_top, share_parent.as_ref());
        self.wire.emit_error(ListingErrorEvent {
            listing_id: listing_id.to_string(),
            message,
            error: Some(listing_error),
            top_folder_parent,
        });
    }
}

/// Whether a failed listing gets the "this archive can't be opened" pane, which
/// offers no Retry and names no cloud provider, because reading again reads the
/// same bytes. `targets_archive` (a stat) is asked only when the error could be one.
///
/// - `ArchiveDamaged`: bytes that don't decode.
/// - `NotSupported` at an archive file: a format or feature Cmdr can't read.
/// - `ENOTDIR` at an archive file: the sniff found its first bytes aren't an
///   archive, so the path wasn't routed and the parent listed a file as a folder.
///
/// ❌ Never any other `IoError`: a read that failed (a timeout, a cloud stub its
/// provider didn't deliver) is a fault to retry, and the archive may be fine
/// (getcmdr/cmdr#1934, where a OneDrive zip read as damaged on its first open).
fn reads_as_unreadable_archive(e: &VolumeError, targets_archive: impl FnOnce() -> bool) -> bool {
    match e {
        VolumeError::ArchiveDamaged(_) => true,
        VolumeError::NotSupported => targets_archive(),
        VolumeError::IoError { .. } => e.os_class() == Some(OsErrorClass::NotADirectory) && targets_archive(),
        _ => false,
    }
}

/// Whether a failed listing's `path` crosses into an archive FILE (the part
/// before the boundary exists and is a regular file), as
/// `cmdr_archive::path_targets_archive_file` answers it: the split by the app
/// path's own text, then one stat of the archive's native file. A server URL has
/// no native file, so it answers no, as the stat of its text did.
fn targets_archive_file(path: &AppPath) -> bool {
    let Some((archive, _inner)) = cmdr_fs::archive_format::archive_boundary_candidate_at(path) else {
        return false;
    };
    archive
        .to_native()
        .is_ok_and(|native| std::fs::metadata(native).is_ok_and(|meta| meta.is_file()))
}

/// The parts of a [`ListingEnd::Complete`] the wire needs.
struct Completed<'a> {
    volume_id: &'a VolumeId,
    /// The directory as listed: the stored spelling when there was one.
    listed_path: &'a AppPath,
    total_count: usize,
    hidden_count: usize,
    unlisted_count: usize,
    volume_root: &'a AppPath,
    /// The engine's answer: the PANE's volume's top, which a routed container's root never is.
    at_volume_top: bool,
    stored_path: Option<AppPathBuf>,
    empty_at_volume_root: bool,
    effective_sort_by: SortColumn,
}

impl<W: ListingWire, E: ListingEndEffects> ListingEvents for TauriListingEvents<W, E> {
    fn opening(&self, id: &ListingId) {
        self.wire.emit_opening(id);
    }

    fn stalled(&self, id: &ListingId, on: StalledOn, cloud_file: Option<&OnlineOnlyFile>) {
        let home = cloud_file.and_then(|_| dirs::home_dir());
        self.wire
            .emit_stalled(stalled_event(id, on, cloud_file, home.as_deref()));
    }

    fn progress(&self, id: &ListingId, progress: ListingProgress) {
        self.wire.emit_progress(id, progress.entries(), progress.phase);
    }

    fn read_complete(&self, id: &ListingId, total: usize) {
        self.wire.emit_read_complete(id, total);
    }

    fn finished(&self, id: &ListingId, end: ListingEnd) {
        match end {
            ListingEnd::Complete {
                volume_id,
                path,
                total_count,
                hidden_count,
                unlisted_count,
                volume_root,
                at_volume_top,
                stored_path,
                empty_at_volume_root,
                effective_sort_by,
            } => {
                let listed_path = stored_path.as_deref().unwrap_or(&path).to_owned();
                self.complete(
                    id,
                    Completed {
                        volume_id: &volume_id,
                        listed_path: &listed_path,
                        total_count,
                        hidden_count,
                        unlisted_count,
                        volume_root: &volume_root,
                        at_volume_top,
                        stored_path,
                        empty_at_volume_root,
                        effective_sort_by,
                    },
                );
                // Success: if this path was previously recorded as TCC-restricted,
                // drop it: the user must have granted access (per-folder TCC popup
                // or FDA toggle). The restricted-empty root lands here too.
                self.effects.clear_restricted(&path);
            }
            ListingEnd::Cancelled { path, .. } => {
                self.wire.emit_cancelled(id);
                // A cancel clears the path from the restricted set exactly as a
                // success does.
                self.effects.clear_restricted(&path);
            }
            ListingEnd::Failed { volume_id, path, error } => self.failed(id, &volume_id, &path, error),
        }
    }

    fn diff(&self, id: &ListingId, batches: Vec<DirectoryDiffBatch>) {
        self.wire.emit_diff(id, batches);
    }

    fn respelled(&self, id: &ListingId, path: &AppPath) {
        self.wire.emit_respelled(id, path);
    }
}

/// Keeps every wire event for assertion: the frontend's view of a listing,
/// without an `AppHandle`.
#[cfg(test)]
// DEFAULT-OK: a collector that has seen no event yet holds empty lists.
#[derive(Default)]
pub(crate) struct WireCollector {
    pub errors: std::sync::Mutex<Vec<(String, String)>>,
    /// Per error, the typed classification it carried.
    pub classified: std::sync::Mutex<Vec<(String, Option<ListingError>)>>,
    /// Per progress event, its loaded count and phase.
    pub progress: std::sync::Mutex<Vec<(usize, Option<ListingPhase>)>>,
    /// Every `listing-complete`, whole.
    pub completes: std::sync::Mutex<Vec<ListingCompleteEvent>>,
    /// Per error, the way up it carried.
    pub error_parents: std::sync::Mutex<Vec<Option<TopFolderParent>>>,
    /// Every `listing-stalled`, whole.
    pub stalls: std::sync::Mutex<Vec<ListingStalledEvent>>,
    /// Every event's kind (`"opening"`, `"error"`, …), in emit order.
    pub sequence: std::sync::Mutex<Vec<&'static str>>,
}

#[cfg(test)]
impl WireCollector {
    /// The kinds of every event so far, in emit order.
    pub(crate) fn sequence(&self) -> Vec<&'static str> {
        use cmdr_fs::ignore_poison::IgnorePoison;
        self.sequence.lock_ignore_poison().clone()
    }

    fn note(&self, kind: &'static str) {
        use cmdr_fs::ignore_poison::IgnorePoison;
        self.sequence.lock_ignore_poison().push(kind);
    }
}

#[cfg(test)]
impl ListingWire for std::sync::Arc<WireCollector> {
    fn emit_opening(&self, _listing_id: &ListingId) {
        self.note("opening");
    }
    fn emit_stalled(&self, event: ListingStalledEvent) {
        use cmdr_fs::ignore_poison::IgnorePoison;
        self.note("stalled");
        self.stalls.lock_ignore_poison().push(event);
    }
    fn emit_progress(&self, _listing_id: &ListingId, loaded_count: usize, phase: Option<ListingPhase>) {
        use cmdr_fs::ignore_poison::IgnorePoison;
        self.note("progress");
        self.progress.lock_ignore_poison().push((loaded_count, phase));
    }
    fn emit_read_complete(&self, _listing_id: &ListingId, _total_count: usize) {
        self.note("read_complete");
    }
    fn emit_complete(&self, event: ListingCompleteEvent) {
        use cmdr_fs::ignore_poison::IgnorePoison;
        self.note("complete");
        self.completes.lock_ignore_poison().push(event);
    }
    fn emit_error(&self, event: ListingErrorEvent) {
        use cmdr_fs::ignore_poison::IgnorePoison;
        self.note("error");
        self.errors
            .lock_ignore_poison()
            .push((event.listing_id.clone(), event.message));
        self.classified
            .lock_ignore_poison()
            .push((event.listing_id.clone(), event.error));
        self.error_parents.lock_ignore_poison().push(event.top_folder_parent);
    }
    fn emit_cancelled(&self, _listing_id: &ListingId) {
        self.note("cancelled");
    }
    fn emit_diff(&self, _listing_id: &ListingId, _batches: Vec<DirectoryDiffBatch>) {
        self.note("diff");
    }
    fn emit_respelled(&self, _listing_id: &ListingId, _path: &AppPath) {
        self.note("respelled");
    }
}

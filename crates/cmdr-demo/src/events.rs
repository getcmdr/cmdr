//! The engine's events as the frontend hears them: the same event names and
//! payloads `apps/desktop/src-tauri/src/host_wiring/listing/events.rs` emits.
//!
//! The wire structs mirror that file's (they live in the app crate, which can't
//! build for the browser). Kept in sync by `events_test.rs`, which pins each
//! payload's keys against the generated `bindings.ts`.
//!
//! What the desktop does around a listing's end and this doesn't: the archive
//! readings (no archives here), the MCP error ring, the TCC-restricted set, the
//! stale-mount check, and analytics. None has a browser counterpart.

use cmdr_fs::app_path::AppPath;
use std::sync::Arc;

use cmdr_fs::volume::friendly_error::{
    ListingError, enrich_with_provider_at, listing_error_at, listing_error_for_restricted_empty_root_at,
};
use cmdr_fs::volume::{ListingPhase, ListingProgress, VolumeError};
use cmdr_listing::host::{ListingEnd, ListingEvents};
use cmdr_listing::{DirectoryDiffBatch, ListingId, SortColumn, StalledOn};
use serde::Serialize;

/// Where events go: the page's callback in the browser, a collector in tests.
pub trait EventSink: Send + Sync {
    /// One event: its Tauri name (`"listing-complete"`) and its JSON payload.
    fn emit(&self, event: &str, payload: serde_json::Value);

    /// One event for one window only, as Tauri's `emit_to(label)` sends it (the viewer's
    /// `viewer-media-load`). A sink with no windows hears it as any other event.
    fn emit_to(&self, window_label: &str, event: &str, payload: serde_json::Value) {
        let _ = window_label;
        self.emit(event, payload);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListingIdEvent<'a> {
    pub(crate) listing_id: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListingProgressEvent<'a> {
    pub(crate) listing_id: &'a str,
    pub(crate) loaded_count: usize,
    pub(crate) phase: Option<ListingPhase>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListingStalledEvent<'a> {
    pub(crate) listing_id: &'a str,
    pub(crate) stalled_on: StalledOn,
    /// The app's wire field, always `None` here: the browser has no cloud-only files.
    pub(crate) cloud_download: Option<cmdr_fs::cloud_files::CloudDownload>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListingReadCompleteEvent<'a> {
    pub(crate) listing_id: &'a str,
    pub(crate) total_count: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListingCompleteEvent<'a> {
    pub(crate) listing_id: &'a str,
    pub(crate) total_count: usize,
    pub(crate) hidden_count: usize,
    pub(crate) unlisted_count: usize,
    pub(crate) volume_root: String,
    pub(crate) stored_path: Option<String>,
    pub(crate) effective_sort_by: SortColumn,
    /// Where `..` leads out of an SMB share's top folder: always `null` here, since the
    /// page's one volume is no share. `()` stands for the desktop's `ShareParent`, which
    /// is app-only, and serializes as the same `null`.
    pub(crate) share_parent: Option<()>,
    /// Whether the listed folder is the volume's root, as the desktop's event says it.
    pub(crate) at_volume_top: bool,
    /// Where `..` leads out of a server's top folder: always `null` here, since the page's
    /// one volume is no server. `()` stands for the desktop's `TopFolderParent`.
    pub(crate) top_folder_parent: Option<()>,
    /// The account a server's share list was listed as: always `null` here, since the page
    /// lists no server. `()` stands for the desktop's `ShareListAccount`, which is app-only.
    pub(crate) share_list_account: Option<()>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListingErrorEvent<'a> {
    pub(crate) listing_id: &'a str,
    pub(crate) message: String,
    pub(crate) error: Option<ListingError>,
    /// The desktop's `TopFolderParent` on a failed listing: always `null` here.
    pub(crate) top_folder_parent: Option<()>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DirectoryDiff<'a> {
    pub(crate) listing_id: &'a str,
    pub(crate) batches: Vec<DirectoryDiffBatch>,
}

/// `listing-respelled` and `directory-deleted` share this shape.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ListingPathEvent<'a> {
    pub(crate) listing_id: &'a str,
    pub(crate) path: String,
}

/// The browser's `ListingEvents`: facts in, wire events out.
pub(crate) struct DemoEvents {
    sink: Arc<dyn EventSink>,
}

impl DemoEvents {
    pub(crate) fn new(sink: Arc<dyn EventSink>) -> Self {
        Self { sink }
    }

    pub(crate) fn send(&self, event: &str, payload: impl Serialize) {
        match serde_json::to_value(payload) {
            Ok(payload) => self.sink.emit(event, payload),
            Err(e) => log::warn!(target: "listing", "couldn't serialize `{event}`: {e}"),
        }
    }

    fn failed(&self, id: &ListingId, path: &AppPath, error: &VolumeError) {
        let mut listing_error = listing_error_at(error, path);
        enrich_with_provider_at(&mut listing_error, path);
        self.send(
            "listing-error",
            ListingErrorEvent {
                listing_id: id.as_str(),
                message: error.to_string(),
                error: Some(listing_error),
                top_folder_parent: None,
            },
        );
    }
}

impl ListingEvents for DemoEvents {
    fn opening(&self, id: &ListingId) {
        self.send(
            "listing-opening",
            ListingIdEvent {
                listing_id: id.as_str(),
            },
        );
    }

    fn stalled(&self, id: &ListingId, on: StalledOn, _cloud_file: Option<&cmdr_fs::cloud_files::OnlineOnlyFile>) {
        let listing_id = id.as_str();
        self.send(
            "listing-stalled",
            ListingStalledEvent {
                listing_id,
                stalled_on: on,
                cloud_download: None,
            },
        );
    }

    fn progress(&self, id: &ListingId, progress: ListingProgress) {
        self.send(
            "listing-progress",
            ListingProgressEvent {
                listing_id: id.as_str(),
                loaded_count: progress.entries(),
                phase: progress.phase,
            },
        );
    }

    fn read_complete(&self, id: &ListingId, total: usize) {
        let listing_id = id.as_str();
        self.send(
            "listing-read-complete",
            ListingReadCompleteEvent {
                listing_id,
                total_count: total,
            },
        );
    }

    fn finished(&self, id: &ListingId, end: ListingEnd) {
        let listing_id = id.as_str();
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
                let listed_path = stored_path.as_deref().unwrap_or(&path);
                if empty_at_volume_root
                    && let Some(listing_error) = listing_error_for_restricted_empty_root_at(&volume_id, listed_path)
                {
                    let message = listing_error.raw_detail.clone();
                    let error = Some(listing_error);
                    self.send(
                        "listing-error",
                        ListingErrorEvent {
                            listing_id,
                            message,
                            error,
                            top_folder_parent: None,
                        },
                    );
                    return;
                }
                self.send(
                    "listing-complete",
                    ListingCompleteEvent {
                        listing_id,
                        total_count,
                        hidden_count,
                        unlisted_count,
                        volume_root: volume_root.wire().into_owned(),
                        stored_path: stored_path.map(|path| path.wire().into_owned()),
                        effective_sort_by,
                        share_parent: None,
                        at_volume_top,
                        top_folder_parent: None,
                        share_list_account: None,
                    },
                );
            }
            ListingEnd::Cancelled { .. } => self.send("listing-cancelled", ListingIdEvent { listing_id }),
            ListingEnd::Failed { path, error, .. } => self.failed(id, &path, &error),
        }
    }

    fn diff(&self, id: &ListingId, batches: Vec<DirectoryDiffBatch>) {
        self.send(
            "directory-diff",
            DirectoryDiff {
                listing_id: id.as_str(),
                batches,
            },
        );
    }

    fn respelled(&self, id: &ListingId, path: &AppPath) {
        let path = path.wire().into_owned();
        self.send(
            "listing-respelled",
            ListingPathEvent {
                listing_id: id.as_str(),
                path,
            },
        );
    }
}

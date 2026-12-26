//! The terminal-reaction matrix of one streaming listing: for every way a pane's
//! read can end, which events it emits in which order, and which app bookkeeping
//! runs around it (the MCP recent-errors ring, the analytics category, the
//! TCC-restricted set's record and clear, and the stale-mount check).
//!
//! Each cell builds an engine of its own that reports to the app's real
//! `TauriListingEvents` policy minus the `AppHandle`, with the wire events
//! collected and a recording [`ListingEndEffects`], and drives exactly what a
//! `start` read's task does (`read_as_task`). These cells are the proof that the
//! policy behind the `ListingEvents` seam kept every reaction.

use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::host_wiring::listing::events::{
    ListingEndEffects, TauriListingEvents, WireCollector, error_analytics_category,
};
use crate::test_support::{TestDir, wait_until_async};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::unique_test_id;
#[cfg(unix)]
use cmdr_fs::volume::friendly_error::Provider;
use cmdr_fs::volume::friendly_error::{ListingError, ListingErrorReason};
use cmdr_fs::volume::{
    InMemoryVolume, ListingPhase, ListingProgress, LockedContainer, RoutedKind, Volume, VolumeError, VolumeId,
};
use cmdr_listing::host::{ListingEnd, ListingEvents, ListingOverlay};
use cmdr_listing::testing::{
    SpelledVolume, StreamingListingState, TestEngine, TestEngineBuilder, TestListingGuard, request, test_listing_id,
    unique_listing_id,
};
use cmdr_listing::{DirectoryDiffBatch, ListingId, StalledOn};
use cmdr_network::share_list_volume::ShareListAccount;
use cmdr_network::smb_share_parent::ShareParent;
use cmdr_network::top_folder_parent::{ParentRowSwitch, TopFolderParent};
use cmdr_network::{HostSource, NetworkHost};

/// One bookkeeping call, as the app's reaction made it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Effect {
    /// The MCP ring got an entry, with this typed reason.
    RecentError(String),
    RecordDenial(AppPathBuf),
    ClearRestricted(AppPathBuf),
    NoteRootFailure(String),
}

#[derive(Default)]
struct RecordingEffects {
    calls: std::sync::Mutex<Vec<Effect>>,
    /// What `share_parent` answers, and the volume ids it was asked about.
    share_parent: Option<ShareParent>,
    share_parent_asks: std::sync::Mutex<Vec<String>>,
    /// What `share_list_account` answers, and the listings it was asked about.
    share_list_account: Option<ShareListAccount>,
    share_list_account_asks: std::sync::Mutex<Vec<(String, AppPathBuf)>>,
    /// What `top_folder_parent` answers, and what it was asked: the path and whether it's the top.
    top_folder_parent: Option<TopFolderParent>,
    top_folder_parent_asks: std::sync::Mutex<Vec<(AppPathBuf, bool)>>,
    /// What `volume_root` answers, for a failed listing.
    volume_root: Option<AppPathBuf>,
}

impl RecordingEffects {
    fn calls(&self) -> Vec<Effect> {
        self.calls.lock_ignore_poison().clone()
    }
}

impl ListingEndEffects for Arc<RecordingEffects> {
    fn record_recent_error(
        &self,
        _listing_id: &ListingId,
        _volume_id: &VolumeId,
        _path: &AppPath,
        _message: &str,
        error: &ListingError,
    ) {
        self.calls
            .lock_ignore_poison()
            .push(Effect::RecentError(format!("{:?}", error.reason)));
    }

    fn record_denial(&self, path: &AppPath) {
        self.calls
            .lock_ignore_poison()
            .push(Effect::RecordDenial(path.to_owned()));
    }

    fn clear_restricted(&self, path: &AppPath) {
        self.calls
            .lock_ignore_poison()
            .push(Effect::ClearRestricted(path.to_owned()));
    }

    fn note_root_failure(&self, volume_id: &VolumeId, _error: &VolumeError) {
        self.calls
            .lock_ignore_poison()
            .push(Effect::NoteRootFailure(volume_id.to_string()));
    }

    fn share_parent(&self, volume_id: &VolumeId) -> Option<ShareParent> {
        self.share_parent_asks.lock_ignore_poison().push(volume_id.to_string());
        self.share_parent.clone()
    }

    fn top_folder_parent(
        &self,
        _volume_id: &VolumeId,
        path: &AppPath,
        at_volume_top: bool,
        _share: Option<&ShareParent>,
    ) -> Option<TopFolderParent> {
        self.top_folder_parent_asks
            .lock_ignore_poison()
            .push((path.to_owned(), at_volume_top));
        self.top_folder_parent.clone()
    }

    fn volume_root(&self, _volume_id: &VolumeId) -> Option<AppPathBuf> {
        self.volume_root.clone()
    }

    fn share_list_account(&self, volume_id: &VolumeId, path: &AppPath) -> Option<ShareListAccount> {
        self.share_list_account_asks
            .lock_ignore_poison()
            .push((volume_id.to_string(), path.to_owned()));
        self.share_list_account.clone()
    }
}

/// What one listing did, end to end.
struct Ended {
    events: Vec<&'static str>,
    effects: Vec<Effect>,
    /// The typed classification of each `listing-error`, in order.
    errors: Vec<Option<ListingError>>,
    /// The analytics category each `listing-error` reports.
    analytics: Vec<Option<String>>,
    listing: TestListingGuard,
}

/// One cell's engine, reporting through the app's reaction policy over a
/// collected wire and recorded bookkeeping.
struct App {
    engine: TestEngine,
    wire: Arc<WireCollector>,
    effects: Arc<RecordingEffects>,
}

impl App {
    /// An engine serving `volume`.
    fn serving(volume: &Registered) -> Self {
        Self::build(volume, None, |reaction| reaction)
    }

    /// An engine serving `volume`, whose share `..` leads out of as `parent` says.
    fn serving_share(volume: &Registered, parent: ShareParent) -> Self {
        Self::with_effects(
            volume,
            RecordingEffects {
                share_parent: Some(parent),
                ..RecordingEffects::default()
            },
        )
    }

    /// An engine serving `volume`, its bookkeeping answering as `effects` says.
    fn with_effects(volume: &Registered, effects: RecordingEffects) -> Self {
        Self::with_effects_and(volume, effects, |builder| builder)
    }

    /// As [`Self::with_effects`], the engine's builder passed through `more` first.
    fn with_effects_and(
        volume: &Registered,
        effects: RecordingEffects,
        more: impl FnOnce(TestEngineBuilder) -> TestEngineBuilder,
    ) -> Self {
        let wire = Arc::new(WireCollector::default());
        let effects = Arc::new(effects);
        let reaction: Arc<dyn ListingEvents> =
            Arc::new(TauriListingEvents::with(Arc::clone(&wire), Arc::clone(&effects)));
        Self {
            engine: more(TestEngine::builder().volume(&volume.0, Arc::clone(&volume.1)))
                .events(reaction)
                .build(),
            wire,
            effects,
        }
    }

    /// An engine serving `volume`, with `overlay` folded into its reads and
    /// `wrap` in front of the app's reaction.
    fn build(
        volume: &Registered,
        overlay: Option<Arc<dyn ListingOverlay>>,
        wrap: impl FnOnce(Arc<dyn ListingEvents>) -> Arc<dyn ListingEvents>,
    ) -> Self {
        let wire = Arc::new(WireCollector::default());
        let effects = Arc::new(RecordingEffects::default());
        let reaction: Arc<dyn ListingEvents> =
            Arc::new(TauriListingEvents::with(Arc::clone(&wire), Arc::clone(&effects)));
        let mut builder = TestEngine::builder()
            .volume(&volume.0, Arc::clone(&volume.1))
            .events(wrap(reaction));
        if let Some(overlay) = overlay {
            builder = builder.overlay(overlay);
        }
        Self {
            engine: builder.build(),
            wire,
            effects,
        }
    }

    /// A fresh read's state on this engine.
    fn state(&self) -> Arc<StreamingListingState> {
        self.engine.streaming_state()
    }

    /// Runs one streaming listing of `path` on `volume_id` through the spawned
    /// task's two steps, given the read's state.
    async fn run(&self, volume_id: &str, path: &AppPath, state: Arc<StreamingListingState>) -> Ended {
        let listing = TestListingGuard::adopt(&self.engine, unique_listing_id("reaction"));
        self.engine
            .read_as_task(&state, &request(listing.id(), volume_id, &path.wire()))
            .await;
        let errors: Vec<Option<ListingError>> = self
            .wire
            .classified
            .lock_ignore_poison()
            .iter()
            .map(|(_, e)| e.clone())
            .collect();
        let analytics = errors.iter().map(|e| error_analytics_category(e.as_ref())).collect();
        Ended {
            events: self.wire.sequence(),
            effects: self.effects.calls(),
            errors,
            analytics,
            listing,
        }
    }
}

/// Runs one listing of `path` on `volume` through a fresh app engine, given a
/// way to set up the read's state.
async fn run_listing(volume: &Registered, path: &AppPath, setup: impl FnOnce(&StreamingListingState)) -> Ended {
    let app = App::serving(volume);
    let state = app.state();
    setup(&state);
    app.run(&volume.0, path, state).await
}

/// A read with nothing done to its state first.
fn as_is(_: &StreamingListingState) {}

fn entry(name: &str) -> FileEntry {
    FileEntry::test_row(name, format!("/{name}"), false, false)
}

/// A volume under a fresh id, for a cell's engine to serve.
struct Registered(String, Arc<dyn Volume>);

impl Registered {
    fn new(tag: &str, volume: Arc<dyn Volume>) -> Self {
        Self(unique_test_id(tag), volume)
    }
}

fn refused_with(tag: &str, error: VolumeError) -> Registered {
    Registered::new(
        tag,
        Arc::new(SpelledVolume::new(InMemoryVolume::new("Refusing")).listings_refused_with(error)),
    )
}

/// A path inside a Dropbox folder, which provider detection reads lexically.
fn cloud_path(name: &str) -> AppPathBuf {
    crate::test_support::native_app_path(
        dirs::home_dir()
            .expect("a test runner has a home directory")
            .join("Library/CloudStorage/Dropbox-seam-pins")
            .join(name),
    )
}

fn reason_of(ended: &Ended) -> String {
    let [Some(error)] = ended.errors.as_slice() else {
        panic!("expected one classified error, got {:?}", ended.errors);
    };
    format!("{:?}", error.reason)
}

// ============================================================================
// Success
// ============================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listing_that_lands_completes_and_clears_its_path_from_the_restricted_set() {
    let volume = Registered::new(
        "reaction-ok",
        Arc::new(InMemoryVolume::with_entries("Ok", vec![entry("a.txt")])),
    );
    let ended = run_listing(&volume, app_path!("/"), as_is).await;

    assert_eq!(ended.events, ["opening", "read_complete", "complete"]);
    assert_eq!(ended.effects, [Effect::ClearRestricted(app_path!("/").to_owned())]);
    assert!(ended.analytics.is_empty(), "no error, no analytics");
    assert!(ended.listing.is_cached());
}

fn testnas_media() -> ShareParent {
    ShareParent {
        host: NetworkHost {
            id: "testnas".to_string(),
            name: "Testnas".to_string(),
            hostname: Some("testnas.local".to_string()),
            ip_address: Some("198.51.100.7".to_string()),
            port: 445,
            source: HostSource::Discovered,
        },
        server_label: "Testnas".to_string(),
        share_name: "media".to_string(),
        show_parent_row: None,
    }
}

fn share_with_a_folder(tag: &str) -> Registered {
    let folder = FileEntry::test_row("photos", "/photos", true, false);
    let inside = FileEntry::test_row("b.jpg", "/photos/b.jpg", false, false);
    Registered::new(
        tag,
        Arc::new(InMemoryVolume::with_entries(
            "Media",
            vec![entry("a.txt"), folder, inside],
        )),
    )
}

/// Regression anchor (#1238): a share's top folder showed no `..` when the pane asked
/// before the share's mount was up and that `null` stuck. Every listing of the top
/// folder now carries the answer itself, so the next one after the mount brings it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listing_of_a_shares_top_folder_carries_where_dot_dot_leads() {
    let volume = share_with_a_folder("reaction-share-top");
    let app = App::serving_share(&volume, testnas_media());
    let ended = app.run(&volume.0, app_path!("/"), app.state()).await;

    assert_eq!(ended.events, ["opening", "read_complete", "complete"]);
    let completes = app.wire.completes.lock_ignore_poison();
    let carried = completes[0]
        .share_parent
        .as_ref()
        .expect("the top folder carries its `..`");
    assert_eq!(carried.share_name, "media");
    assert_eq!(carried.host.id, "testnas");
    assert_eq!(
        *app.effects.share_parent_asks.lock_ignore_poison(),
        std::slice::from_ref(&volume.0)
    );
}

/// Below the top folder, `..` is an ordinary parent: nothing is asked, nothing carried.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listing_below_a_shares_top_folder_carries_no_share_parent() {
    let volume = share_with_a_folder("reaction-share-sub");
    let app = App::serving_share(&volume, testnas_media());
    app.run(&volume.0, app_path!("/photos"), app.state()).await;

    let completes = app.wire.completes.lock_ignore_poison();
    assert_eq!(completes.len(), 1);
    assert!(completes[0].share_parent.is_none());
    assert!(app.effects.share_parent_asks.lock_ignore_poison().is_empty());
}

/// Regression anchor (getcmdr/cmdr-reports#130): a `.zip` opened as a folder in a share's
/// subfolder. The archive's root is its ROUTED volume's root, never the share's top, so its
/// `..` is the folder holding the `.zip`. When the listing called it the volume's top, the
/// share's `..` rode along and took the person to the server's share list instead. Direct
/// and OS-mounted shares alike: `share_parent` answers by volume id, whichever backend
/// serves it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_root_on_a_share_is_not_the_shares_top_folder() {
    let volume = share_with_a_folder("reaction-share-archive");
    let boundary = app_path!("/photos/a.zip");
    let inner = FileEntry::test_row("x.txt", "/photos/a.zip/x.txt", false, false);
    let archive: Arc<dyn Volume> =
        Arc::new(InMemoryVolume::with_entries("a.zip", vec![inner]).with_root("/photos/a.zip"));
    let app = App::with_effects_and(
        &volume,
        RecordingEffects {
            share_parent: Some(testnas_media()),
            top_folder_parent: Some(servers_list_on("smb://testnas")),
            ..RecordingEffects::default()
        },
        |builder| builder.routed(&volume.0, boundary, archive, RoutedKind::Archive),
    );
    let ended = app.run(&volume.0, boundary, app.state()).await;

    assert_eq!(ended.events, ["opening", "read_complete", "complete"]);
    let completes = app.wire.completes.lock_ignore_poison();
    assert_eq!(
        completes[0].volume_root, "/photos/a.zip",
        "the breadcrumb still roots at the archive"
    );
    assert!(!completes[0].at_volume_top);
    assert!(completes[0].share_parent.is_none());
    assert!(app.effects.share_parent_asks.lock_ignore_poison().is_empty());
    assert_eq!(
        *app.effects.top_folder_parent_asks.lock_ignore_poison(),
        [(boundary.to_owned(), false)]
    );
}

fn servers_list_on(row: &str) -> TopFolderParent {
    TopFolderParent {
        volume_id: "network".to_string(),
        path: "smb://".to_string(),
        select_path: Some(row.to_string()),
        switch: ParentRowSwitch::Server,
    }
}

/// The pane's `..` reads Rust's own "this is the volume's top", ❌ never a compare of its
/// path with `volume_root`: `s3://k@h:443` and `s3://k@h:443/` are one root.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listing_says_whether_it_is_its_volumes_top_and_where_dot_dot_leads_from_there() {
    let volume = share_with_a_folder("reaction-place-top");
    let app = App::with_effects(
        &volume,
        RecordingEffects {
            top_folder_parent: Some(servers_list_on("sftp://test_user_1@testnas.local:22/")),
            ..RecordingEffects::default()
        },
    );
    app.run(&volume.0, app_path!("/"), app.state()).await;
    app.run(&volume.0, app_path!("/photos"), app.state()).await;

    let completes = app.wire.completes.lock_ignore_poison();
    assert!(completes[0].at_volume_top);
    assert_eq!(
        completes[0].top_folder_parent,
        Some(servers_list_on("sftp://test_user_1@testnas.local:22/"))
    );
    assert!(!completes[1].at_volume_top);
    assert_eq!(
        *app.effects.top_folder_parent_asks.lock_ignore_poison(),
        [
            (app_path!("/").to_owned(), true),
            (app_path!("/photos").to_owned(), false)
        ]
    );
}

/// A refused top folder (a bucket the key may not list) has no listing to carry its `..`,
/// so its error does: the error screen's way up (David's QA, 2026-11-26).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_listing_of_a_servers_top_folder_carries_its_way_up() {
    let volume = refused_with(
        "reaction-refused-top",
        VolumeError::PermissionDenied {
            path: "/".to_string(),
            raw_os_error: Some(13), // EACCES; `libc` isn't a Windows dependency
        },
    );
    let app = App::with_effects(
        &volume,
        RecordingEffects {
            top_folder_parent: Some(servers_list_on("s3://test_key_1@s3.example.com:443/")),
            volume_root: Some(app_path!("/").to_owned()),
            ..RecordingEffects::default()
        },
    );
    let ended = app.run(&volume.0, app_path!("/"), app.state()).await;

    assert_eq!(ended.events, ["opening", "error"]);
    assert_eq!(
        *app.wire.error_parents.lock_ignore_poison(),
        [Some(servers_list_on("s3://test_key_1@s3.example.com:443/"))]
    );
    assert_eq!(
        *app.effects.top_folder_parent_asks.lock_ignore_poison(),
        [(app_path!("/").to_owned(), true)]
    );
}

/// A share list's listing carries the account it signed in as (the pane's "as
/// <account>"), asked of the listed volume and path.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listing_carries_the_account_its_share_list_signed_in_as() {
    let volume = share_with_a_folder("reaction-share-list-account");
    let testuser = ShareListAccount::User {
        username: "testuser".to_string(),
    };
    let app = App::with_effects(
        &volume,
        RecordingEffects {
            share_list_account: Some(testuser.clone()),
            ..RecordingEffects::default()
        },
    );
    app.run(&volume.0, app_path!("/photos"), app.state()).await;

    let completes = app.wire.completes.lock_ignore_poison();
    assert_eq!(completes[0].share_list_account, Some(testuser));
    assert_eq!(
        *app.effects.share_list_account_asks.lock_ignore_poison(),
        vec![(volume.0.clone(), app_path!("/photos").to_owned())]
    );
}

// ============================================================================
// Cancel, at each of its four points
// ============================================================================

/// Every cancel ends `Ok`, so the task clears the path from the restricted set
/// exactly as a success does, and nothing reaches the error bookkeeping.
fn assert_cancelled(ended: &Ended, events: &[&str], path: &AppPath) {
    assert_eq!(ended.events, events);
    assert_eq!(ended.effects, [Effect::ClearRestricted(path.to_owned())]);
    assert!(ended.analytics.is_empty());
    assert!(!ended.listing.is_cached(), "a cancelled read never lands in the cache");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_before_the_read_ends_the_listing_unread() {
    let volume = Registered::new(
        "reaction-cancel-before",
        Arc::new(InMemoryVolume::with_entries("Before", vec![entry("a.txt")])),
    );
    let ended = run_listing(&volume, app_path!("/"), |state| state.cancel.cancel()).await;

    assert_cancelled(&ended, &["opening", "cancelled"], app_path!("/"));
}

/// A volume whose read waits until the listing is cancelled, and says when it
/// started.
struct WaitsForCancel {
    root: &'static AppPath,
    started: Arc<AtomicBool>,
}

impl Volume for WaitsForCancel {
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, backend_kind, links_land_last, listings_end_early, node_identity,
        reached_node, supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files,
        create_directory_errors_on_existing_dir, flush_writes, unknown_length_files,
    );
    fn name(&self) -> &str {
        "Waits for cancel"
    }

    fn root(&self) -> &AppPath {
        self.root
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_directory<'a>(
        &'a self,
        _path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::NotSupported) })
    }

    fn list_directory_with_cancel<'a>(
        &'a self,
        _path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
        cancel: Option<&'a CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        let cancel = cancel.cloned().expect("a pane listing hands its read the cancel token");
        let started = Arc::clone(&self.started);
        Box::pin(async move {
            started.store(true, Ordering::SeqCst);
            // Bounded, so a lost cancel fails the test instead of hanging the suite.
            let _ = tokio::time::timeout(Duration::from_secs(30), cancel.cancelled()).await;
            Ok(Vec::new())
        })
    }

    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async move { Err(VolumeError::NotFound(path.wire().into_owned())) })
    }

    fn exists<'a>(&'a self, _path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async { true })
    }

    fn is_directory<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        Box::pin(async { Ok(true) })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_during_the_read_ends_the_listing_without_waiting_for_it() {
    let started = Arc::new(AtomicBool::new(false));
    let volume = Registered::new(
        "reaction-cancel-during",
        Arc::new(WaitsForCancel {
            root: app_path!("/"),
            started: Arc::clone(&started),
        }),
    );
    let app = Arc::new(App::serving(&volume));
    let state = app.state();

    let run = {
        let app = Arc::clone(&app);
        let volume_id = volume.0.clone();
        let state = Arc::clone(&state);
        tokio::spawn(async move { app.run(&volume_id, app_path!("/"), state).await })
    };
    wait_until_async(Duration::from_secs(10), "the read to start", || {
        started.load(Ordering::SeqCst)
    })
    .await;
    state.cancel.cancel();
    let ended = run.await.expect("the listing task doesn't panic");

    assert_cancelled(&ended, &["opening", "cancelled"], app_path!("/"));
}

/// Cancels the listing the moment the read reports complete: after the read,
/// before the after-read check. Delegates every report to the app's reaction.
struct CancelOnReadComplete {
    inner: Arc<dyn ListingEvents>,
    /// The read's token, set once the engine handed out the read's state.
    cancel: Arc<OnceLock<CancellationToken>>,
}

impl ListingEvents for CancelOnReadComplete {
    fn opening(&self, id: &ListingId) {
        self.inner.opening(id);
    }
    fn stalled(&self, id: &ListingId, on: StalledOn, cloud_file: Option<&cmdr_fs::cloud_files::OnlineOnlyFile>) {
        self.inner.stalled(id, on, cloud_file);
    }
    fn progress(&self, id: &ListingId, progress: ListingProgress) {
        self.inner.progress(id, progress);
    }
    fn read_complete(&self, id: &ListingId, total: usize) {
        self.inner.read_complete(id, total);
        if let Some(cancel) = self.cancel.get() {
            cancel.cancel();
        }
    }
    fn finished(&self, id: &ListingId, end: ListingEnd) {
        self.inner.finished(id, end);
    }
    fn diff(&self, id: &ListingId, batches: Vec<DirectoryDiffBatch>) {
        self.inner.diff(id, batches);
    }
    fn respelled(&self, id: &ListingId, path: &AppPath) {
        self.inner.respelled(id, path);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_after_the_read_ends_the_listing_before_it_is_cached() {
    let volume = Registered::new(
        "reaction-cancel-after",
        Arc::new(InMemoryVolume::with_entries("After", vec![entry("a.txt")])),
    );
    let cancel = Arc::new(OnceLock::new());
    let app = App::build(&volume, None, |reaction| {
        Arc::new(CancelOnReadComplete {
            inner: reaction,
            cancel: Arc::clone(&cancel),
        })
    });
    let state = app.state();
    let _ = cancel.set(state.cancel.clone());

    let ended = app.run(&volume.0, app_path!("/"), state).await;
    let (collector, effects, listing) = (&app.wire, &app.effects, &ended.listing);

    assert_eq!(collector.sequence(), ["opening", "read_complete", "cancelled"]);
    assert_eq!(effects.calls(), [Effect::ClearRestricted(app_path!("/").to_owned())]);
    assert!(!listing.is_cached(), "a cancelled read never lands in the cache");
}

/// Cancels the read of the volume named `volume_name` the moment the pipeline
/// reaches the overlays: after the after-read cancel check, before the insert.
struct CancelAtDecorate {
    volume_name: String,
    cancel: Arc<OnceLock<CancellationToken>>,
}

impl ListingOverlay for CancelAtDecorate {
    fn id(&self) -> &'static str {
        "cancel-at-decorate"
    }

    fn applies_to(&self, volume: &dyn Volume, _path: &AppPath, _entries: &[FileEntry]) -> bool {
        if volume.name() == self.volume_name
            && let Some(cancel) = self.cancel.get()
        {
            cancel.cancel();
        }
        false
    }

    fn extra_entries(&self, _volume_id: &VolumeId, _volume: &dyn Volume, _path: &AppPath) -> Vec<FileEntry> {
        Vec::new()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_at_the_cache_insert_leaves_nothing_cached() {
    let volume_name = unique_test_id("reaction-cancel-insert-volume");
    let volume = Registered::new(
        "reaction-cancel-insert",
        Arc::new(InMemoryVolume::with_entries(volume_name.as_str(), vec![entry("a.txt")])),
    );
    // Fires at the overlay step: past the after-read check, before the insert.
    let cancel = Arc::new(OnceLock::new());
    let app = App::build(
        &volume,
        Some(Arc::new(CancelAtDecorate {
            volume_name: volume_name.clone(),
            cancel: Arc::clone(&cancel),
        })),
        |reaction| reaction,
    );
    let state = app.state();
    let _ = cancel.set(state.cancel.clone());

    let ended = app.run(&volume.0, app_path!("/"), state).await;

    assert_cancelled(&ended, &["opening", "read_complete", "cancelled"], app_path!("/"));
}

// ============================================================================
// Refusals and errors
// ============================================================================

#[cfg(unix)] // A `libc` errno, which the host's error table reads in its own numbering.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_permission_denied_listing_records_the_denial() {
    let path = app_path!("/denied");
    let volume = refused_with(
        "reaction-denied",
        VolumeError::PermissionDenied {
            path: "/denied".to_string(),
            raw_os_error: Some(13), // EACCES; `libc` isn't a Windows dependency
        },
    );

    let ended = run_listing(&volume, path, as_is).await;

    assert_eq!(ended.events, ["opening", "error"]);
    let reason = reason_of(&ended);
    assert_eq!(
        ended.effects,
        [
            Effect::RecordDenial(path.to_owned()),
            Effect::NoteRootFailure(volume.0.clone()),
            Effect::RecentError(reason),
        ]
    );
    assert_eq!(ended.analytics, [Some("needs_action".to_string())]);
}

/// Under a cloud provider's folder on purpose: a password prompt names no
/// provider, where a generic error there would.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listing_that_needs_a_password_asks_for_it() {
    let path = cloud_path("locked.zip");
    let volume = refused_with(
        "reaction-password",
        VolumeError::NeedsPassword {
            container: LockedContainer::Archive,
            wrong_attempt: false,
        },
    );

    let ended = run_listing(&volume, &path, as_is).await;

    assert_eq!(ended.events, ["opening", "error"]);
    assert!(
        matches!(
            ended.errors.as_slice(),
            [Some(ListingError {
                reason: ListingErrorReason::ArchiveNeedsPassword {
                    container: LockedContainer::Archive,
                    wrong_attempt: false,
                },
                provider: None,
                ..
            })]
        ),
        "{:?}",
        ended.errors
    );
    assert_eq!(
        ended.effects,
        [
            Effect::NoteRootFailure(volume.0.clone()),
            Effect::RecentError(reason_of(&ended)),
        ]
    );
    assert_eq!(ended.analytics, [Some("needs_action".to_string())]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_damaged_archive_reads_as_unreadable() {
    let scratch = TestDir::new("reaction-damaged-archive");
    let archive = scratch.join("broken.zip");
    std::fs::write(&archive, b"not a zip at all").expect("scratch dir is writable");
    let volume = refused_with("reaction-damaged", VolumeError::NotSupported);

    let ended = run_listing(&volume, &crate::test_support::native_app_path(&archive), as_is).await;

    assert_eq!(ended.events, ["opening", "error"]);
    assert!(
        matches!(
            ended.errors.as_slice(),
            [Some(ListingError {
                reason: ListingErrorReason::ArchiveUnreadable,
                provider: None,
                ..
            })]
        ),
        "{:?}",
        ended.errors
    );
    assert_eq!(
        ended.effects,
        [
            Effect::NoteRootFailure(volume.0.clone()),
            Effect::RecentError(reason_of(&ended)),
        ]
    );
    assert_eq!(ended.analytics, [Some("serious".to_string())]);
}

/// Every verdict on an archive itself keeps its own way out in a cloud folder: the provider's
/// advice (sync, sign in) can't make it smaller, less nested, or whole (#1934, #2239).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_error_about_the_archive_itself_blames_no_cloud_provider() {
    type Expected = fn(&ListingErrorReason) -> bool;
    let path = cloud_path("backup.zip/inner.zip");
    let cases: [(&str, VolumeError, Expected); 5] = [
        (
            "too-large",
            VolumeError::ArchiveTooLarge("its paths exceed the limit".into()),
            |reason| matches!(reason, ListingErrorReason::ArchiveTooLarge),
        ),
        (
            "nested-too-large",
            VolumeError::NestedArchiveTooLarge {
                path: "inner.zip".into(),
                size: 9,
                cap: 2,
            },
            |reason| matches!(reason, ListingErrorReason::NestedArchiveTooLarge { .. }),
        ),
        ("nested", VolumeError::NestedArchive("inner.zip".into()), |reason| {
            matches!(reason, ListingErrorReason::NestedArchive { .. })
        }),
        (
            "missing-part",
            VolumeError::MissingArchivePart("backup.part2.rar".into()),
            |reason| matches!(reason, ListingErrorReason::MissingArchivePart { .. }),
        ),
        ("damaged", VolumeError::ArchiveDamaged("bad crc".into()), |reason| {
            matches!(reason, ListingErrorReason::ArchiveUnreadable)
        }),
    ];
    for (name, error, expected) in cases {
        let volume = refused_with(&format!("reaction-archive-verdict-{name}"), error);

        let ended = run_listing(&volume, &path, as_is).await;

        let [Some(error)] = ended.errors.as_slice() else {
            panic!("{name}: one listing error: {:?}", ended.errors);
        };
        assert!(expected(&error.reason) && error.provider.is_none(), "{name}: {error:?}");
    }
}

/// The other half: a read the provider didn't deliver is the provider's, archive or not.
#[cfg(unix)] // A `libc` errno, which the host's error table reads in its own numbering.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_the_provider_didnt_deliver_from_an_archive_keeps_the_providers_advice() {
    let path = cloud_path("backup.zip/inner.zip");
    let volume = refused_with(
        "reaction-archive-provider-fault",
        VolumeError::IoError {
            message: "Operation timed out".into(),
            raw_os_error: Some(libc::ETIMEDOUT),
        },
    );

    let ended = run_listing(&volume, &path, as_is).await;

    let [Some(error)] = ended.errors.as_slice() else {
        panic!("one listing error: {:?}", ended.errors);
    };
    assert!(error.provider.is_some(), "{error:?}");
}

/// getcmdr/cmdr#1934: a zip whose read FAILED (a OneDrive stub's first read) read as
/// "this archive can't be opened", with no Retry. A read fault on a real archive
/// file takes the generic path now, where its errno decides.
#[cfg(unix)] // A `libc` errno, which the host's error table reads in its own numbering.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_fault_on_an_archive_is_not_an_unreadable_archive() {
    let scratch = TestDir::new("reaction-archive-read-fault");
    let archive = scratch.join("photos.zip");
    std::fs::write(&archive, b"PK\x03\x04").expect("scratch dir is writable");
    let volume = refused_with(
        "reaction-archive-read-fault",
        VolumeError::IoError {
            message: "Operation timed out".into(),
            raw_os_error: Some(libc::ETIMEDOUT),
        },
    );

    let ended = run_listing(&volume, &crate::test_support::native_app_path(&archive), as_is).await;

    assert_eq!(ended.events, ["opening", "error"]);
    let [Some(error)] = ended.errors.as_slice() else {
        panic!("one listing error: {:?}", ended.errors);
    };
    assert!(
        !matches!(error.reason, ListingErrorReason::ArchiveUnreadable),
        "a read fault read as a damaged archive: {error:?}"
    );
    assert_eq!(ended.analytics, [Some("transient".to_string())]);
}

/// The other half: an archive extension on a file whose first bytes aren't an
/// archive isn't routed, the parent lists it as a folder, and `ENOTDIR` comes back.
/// That one IS "this archive can't be opened", as damaged bytes are.
#[cfg(unix)] // A `libc` errno, which the host's error table reads in its own numbering.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mislabeled_or_damaged_archive_still_reads_as_unreadable() {
    let scratch = TestDir::new("reaction-archive-mislabeled");
    let archive = scratch.join("notes.zip");
    std::fs::write(&archive, b"just some text").expect("scratch dir is writable");
    for (id, error) in [
        (
            "reaction-archive-enotdir",
            VolumeError::IoError {
                message: "Not a directory".into(),
                raw_os_error: Some(libc::ENOTDIR),
            },
        ),
        (
            "reaction-archive-damaged",
            VolumeError::ArchiveDamaged("bad crc".into()),
        ),
    ] {
        let volume = refused_with(id, error);

        let ended = run_listing(&volume, &crate::test_support::native_app_path(&archive), as_is).await;

        assert!(
            matches!(
                ended.errors.as_slice(),
                [Some(ListingError {
                    reason: ListingErrorReason::ArchiveUnreadable,
                    provider: None,
                    ..
                })]
            ),
            "{id}: {:?}",
            ended.errors
        );
    }
}

#[cfg(unix)] // A `libc` errno, which the host's error table reads in its own numbering.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_generic_error_names_the_cloud_provider_behind_the_path() {
    let path = cloud_path("folder");
    let volume = refused_with(
        "reaction-provider",
        VolumeError::IoError {
            message: "Operation timed out".into(),
            raw_os_error: Some(libc::ETIMEDOUT),
        },
    );

    let ended = run_listing(&volume, &path, as_is).await;

    assert_eq!(ended.events, ["opening", "error"]);
    assert!(
        matches!(
            ended.errors.as_slice(),
            [Some(ListingError {
                provider: Some(Provider::Dropbox),
                ..
            })]
        ),
        "{:?}",
        ended.errors
    );
    assert_eq!(
        ended.effects,
        [
            Effect::NoteRootFailure(volume.0.clone()),
            Effect::RecentError(reason_of(&ended)),
        ]
    );
    assert_eq!(ended.analytics, [Some("transient".to_string())]);
}

// ============================================================================
// The restricted-empty root
// ============================================================================

/// iCloud Drive without Full Disk Access lists as an empty root. The read lands
/// it as complete, and the app's reaction turns that into a `listing-error`,
/// records it in the MCP ring, and ALSO clears the path from the restricted set,
/// the same as a success.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_icloud_root_reads_as_restricted_yet_clears_the_path() {
    // The literal id `listing_error_for_restricted_empty_root` matches.
    let volume = Registered(
        "cloud-icloud".to_string(),
        Arc::new(InMemoryVolume::new("iCloud Drive")),
    );

    let ended = run_listing(&volume, app_path!("/"), as_is).await;

    assert_eq!(ended.events, ["opening", "read_complete", "error"]);
    assert!(
        matches!(
            ended.errors.as_slice(),
            [Some(ListingError {
                reason: ListingErrorReason::EmptyRootICloud,
                ..
            })]
        ),
        "{:?}",
        ended.errors
    );
    assert_eq!(
        ended.effects,
        [
            Effect::RecentError(reason_of(&ended)),
            Effect::ClearRestricted(app_path!("/").to_owned()),
        ],
        "the restricted root goes into the MCP ring once, before the path clears"
    );
    assert_eq!(ended.analytics, [Some("needs_action".to_string())]);
    assert!(ended.listing.is_cached(), "the empty listing still lands");
}

/// A tick's phase reaches the wire beside the entry count, so the pane can word
/// a backup's index load; a plain tick carries none.
#[test]
fn a_progress_tick_carries_its_phase_to_the_wire() {
    let wire = Arc::new(WireCollector::default());
    let reaction = TauriListingEvents::with(Arc::clone(&wire), Arc::new(RecordingEffects::default()));
    let id = test_listing_id("phase-tick");
    let loading = ListingPhase::LoadingIndex {
        done_bytes: 48,
        total_bytes: 312,
        done_files: 3,
        total_files: 20,
    };

    reaction.progress(&id, ListingProgress::in_phase(loading));
    reaction.progress(
        &id,
        ListingProgress {
            files: 4,
            dirs: 1,
            ..ListingProgress::default()
        },
    );

    assert_eq!(
        *wire.progress.lock_ignore_poison(),
        [(0, Some(loading)), (5, None)],
        "each tick's loaded count and phase, as the frontend hears them"
    );
}

/// getcmdr/cmdr#1934: a listing inside a cloud-only archive tells the pane which file
/// downloads, from whom, and how big it is, so it says "Downloading backup.zip from OneDrive"
/// rather than that a drive isn't answering. Any other stall carries no download.
#[cfg(target_os = "macos")] // Only macOS knows its cloud folders, so only it names a provider.
#[test]
fn a_stall_on_a_cloud_only_archive_names_the_download_for_the_pane() {
    use crate::host_wiring::listing::events::stalled_event;
    use cmdr_fs::cloud_files::{CloudDownload, OnlineOnlyFile};
    use std::path::{Path, PathBuf};

    let home = Path::new("/Users/test_user_1");
    let zip = OnlineOnlyFile {
        path: PathBuf::from("/Users/test_user_1/Library/CloudStorage/OneDrive-Personal/backup.zip"),
        bytes: 3_000_000_000,
    };

    let event = stalled_event(&test_listing_id("pane-1"), StalledOn::Drive, Some(&zip), Some(home));

    assert_eq!(
        event.cloud_download,
        Some(CloudDownload {
            file_name: "backup.zip".to_string(),
            provider: Some("OneDrive".to_string()),
            bytes: 3_000_000_000,
        })
    );
    assert_eq!(
        stalled_event(&test_listing_id("pane-1"), StalledOn::Server, None, Some(home)).cloud_download,
        None
    );
}

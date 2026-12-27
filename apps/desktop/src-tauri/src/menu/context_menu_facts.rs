//! The file context menu's SLOW facts (macOS): everything the menu asks the disk, a
//! provider, or LaunchServices about the right-clicked rows, gathered off the main thread.
//!
//! The menu used to ask all of it on the main thread before it popped, and on a network
//! share every answer is a round trip: a sample of the running app on an SMB share
//! (2026-09-23, five right-clicks) spent 3.4 s in the Google Drive xattr read, 2.1 s in the
//! Share enumeration, and 1.0 s in the Finder-tag reads, so each menu took about 1.3 s to
//! appear, and once 10 s. Now each fact is a job on a bounded pool of 8 MB-stack threads
//! ([`crate::file_system::framework_pool`]), the menu waits at most [`GRACE`] for them, and
//! builds with whatever answered. Every later answer goes to the menu while it's open
//! (`context_menu_live.rs`), and one that lands after it closed is dropped.
//!
//! The core is `cmdr_about::gather` ([`start_with`], [`Gathering::collect`]), shared with
//! "Tell me about this". It knows nothing about AppKit or the pool, so the grace-then-late
//! routing is unit-tested with plain threads, here and in the engine.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Duration;

pub use cmdr_about::gather::CancelGathering;
use cmdr_about::gather::{self, Job, start_with};

use crate::file_system::file_provider_actions::ProviderOffer;
use crate::file_system::framework_pool::{Pool, PoolConfig};
use crate::file_system::google_drive::DriveItemLinks;
use crate::file_system::open_with::OpenWithMenu;
use crate::file_system::share::{ShareOffer, ShareService};
use crate::file_system::sync_status::SyncStatus;

/// How long a right-click waits for the slow facts before the menu goes up with whatever
/// answered. On a local disk every fact answers well inside it, so the menu is complete on
/// its first frame; on a slow mount the rest fill in while the menu is open.
pub const GRACE: Duration = Duration::from_millis(100);

/// How long the iCloud sync-status read may take. The menu no longer waits on it, so this
/// only bounds how long a stuck provider holds a pool worker.
const SYNC_STATUS_BUDGET: Duration = Duration::from_millis(500);

/// How long File Provider may take to name the rows' actions. Same story: the menu shows the
/// group whenever it arrives, so this bounds the worker, not the menu.
const FILE_PROVIDER_ACTIONS_BUDGET: Duration = Duration::from_secs(1);

/// The menu's own pool, separate from sync status's so a provider wedging one can't starve
/// the other. Up to six jobs per right-click run at once; the ceiling bounds the threads a
/// mount that stops answering can hold for the process's life.
const POOL: PoolConfig = PoolConfig {
    name: "menu_facts",
    target_workers: 6,
    max_workers: 24,
    wedged_after: Duration::from_secs(10),
    spare_after: None,
};

static FACT_POOL: LazyLock<Pool> = LazyLock::new(|| Pool::new(POOL));

/// Which fact an answer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FactKind {
    SyncStatus,
    DriveLinks,
    ProviderOffer,
    OpenWith,
    Share,
    Tags,
}

/// One slow fact's answer.
pub enum Fact {
    /// The primary row's iCloud sync status, which picks the eviction item.
    SyncStatus(SyncStatus),
    /// The primary row's Google Drive links, `None` when it isn't a Drive item.
    DriveLinks(Option<DriveItemLinks>),
    /// The rows' File Provider actions, `None` when their provider offers none.
    ProviderOffer(Option<ProviderOffer>),
    /// The apps that can open every row, and the remembered "Send to" apps.
    OpenWith(OpenWithMenu),
    /// What macOS offers to share the rows with, `None` when no row makes a file URL.
    Share(Option<ShareOffer>),
    /// Which of the seven Finder tag colors every row carries, indexed by color.
    Tags([bool; 8]),
}

impl Fact {
    pub fn kind(&self) -> FactKind {
        match self {
            Fact::SyncStatus(_) => FactKind::SyncStatus,
            Fact::DriveLinks(_) => FactKind::DriveLinks,
            Fact::ProviderOffer(_) => FactKind::ProviderOffer,
            Fact::OpenWith(_) => FactKind::OpenWith,
            Fact::Share(_) => FactKind::Share,
            Fact::Tags(_) => FactKind::Tags,
        }
    }
}

/// What the right-click asks about. Which facts it needs follows from it
/// ([`FactsRequest::kinds`]), so a fact the menu can't show is never asked.
pub struct FactsRequest {
    /// The right-clicked row, which drives the single-row facts (sync status, Drive).
    pub primary: PathBuf,
    /// Every row the menu acts on.
    pub paths: Vec<PathBuf>,
    /// The names of the rows that open through a working copy of a server's file, which has no path
    /// here to ask about apps. Empty for any other pane.
    pub server_file_names: Vec<String>,
    pub is_directory: bool,
    /// Whether a row only a route serves (an archive's insides, a `.git` snapshot, a backup) is a
    /// folder, any row, not only the right-clicked one (`open_with::routed_rows_hold_a_folder`).
    pub routed_rows_hold_a_folder: bool,
    /// iCloud Drive only: the eviction pair is the one thing sync status picks between.
    pub is_icloud_drive: bool,
    /// Whether the rows are real OS paths a share service can take.
    pub can_share: bool,
    /// Whether the menu shows the tag colors, so their applied state is worth reading.
    pub can_tag: bool,
    /// The pane's listing, whose volume stores the rows' tags. `None` for a search hit.
    pub listing_id: Option<cmdr_listing::ListingId>,
}

impl FactsRequest {
    /// The facts this menu can use. "Open with" needs a row an app can be handed (`Share` and
    /// the tag colors need OS paths), and sync status matters only in iCloud Drive.
    ///
    /// On sync status: the probe is provider-agnostic and answers correctly for third-party
    /// providers too (a streamed Google Drive file carries `SF_DATALESS` like any other stub,
    /// verified 2026-09-07 with `stat -f %Sf`). It's skipped off iCloud because the only
    /// thing it picks between is the eviction pair, which is iCloud-only; widening the menu,
    /// not this call, is what a third-party provider would need.
    pub fn kinds(&self) -> BTreeSet<FactKind> {
        let mut kinds = BTreeSet::from([FactKind::DriveLinks, FactKind::ProviderOffer]);
        if self.can_tag {
            kinds.insert(FactKind::Tags);
        }
        if self.is_icloud_drive {
            kinds.insert(FactKind::SyncStatus);
        }
        if self.offers_open_with() {
            kinds.insert(FactKind::OpenWith);
        }
        if self.can_share {
            kinds.insert(FactKind::Share);
        }
        kinds
    }
}

impl FactsRequest {
    /// Whether the menu offers "Open with": for files and folders alike, except when a row is a
    /// folder only a route serves (inside an archive), which no other app could read and which a
    /// copy can't stand in for (`launch_with` copies files only).
    pub fn offers_open_with(&self) -> bool {
        !self.routed_rows_hold_a_folder
    }
}

/// A job: work that answers one fact.
type FactJob = Job<Fact>;

/// Facts in flight for one right-click, on the shared grace-then-late engine
/// (`cmdr_about::gather`, the same one "Tell me about this" runs on), so a fix to its
/// grace, cancel, or late routing lands for both.
pub type Gathering = gather::Gathering<FactKind, Fact>;

/// Starts every job `request` needs on the menu's pool.
pub fn start(request: FactsRequest) -> Gathering {
    start_with(jobs_for(request), |job| FACT_POOL.submit(job))
}

/// A fact the menu asked off the main thread: answered in time,
/// or still out when the menu went up, in which case its part of the menu is built to be
/// filled in while open (`context_menu_live.rs`).
#[derive(Debug, Clone)]
pub enum Slow<T> {
    Ready(T),
    Pending,
}

impl<T> Slow<T> {
    /// The answer, when there is one yet.
    pub fn ready(&self) -> Option<&T> {
        match self {
            Slow::Ready(value) => Some(value),
            Slow::Pending => None,
        }
    }

    pub fn is_pending(&self) -> bool {
        matches!(self, Slow::Pending)
    }
}

/// Answered, with the empty answer, which is what a fact the menu never asked about is.
impl<T: Default> Default for Slow<T> {
    fn default() -> Self {
        Slow::Ready(T::default())
    }
}

/// Per-file information needed to build a fully-populated context menu.
///
/// Every field but `is_icloud_drive` is a slow fact ([`Slow`]), asked off the main thread
/// and possibly still out when the menu goes up. Off macOS it is an empty stub in
/// `file_context_menu.rs`.
#[derive(Default)]
pub struct FileContextInfo {
    /// The primary row's iCloud sync status, which picks between "Make available offline"
    /// and "Remove download". Asked only in iCloud Drive.
    pub sync_status: Slow<SyncStatus>,
    /// Whether this path is in iCloud Drive specifically. Gates the cloud action menu
    /// items. Eviction / download work via `FileManager` ubiquity APIs, which only
    /// support iCloud (not third-party File Providers). See `cloud_actions.rs` for why.
    /// A path check, so never pending.
    pub is_icloud_drive: bool,
    /// The Google Drive web URLs for this item, when it resolves to one. `Some`
    /// gates the Drive menu group, which is self-validating: no ID, no item; its
    /// `gemini_url` gates `Ask Gemini` alone, since folders have none. See
    /// `crates/cmdr-file-tools/src/google_drive/` for why this isn't a path-prefix check (Drive's
    /// mirror mode puts real files outside `~/Library/CloudStorage`).
    pub google_drive_links: Slow<Option<DriveItemLinks>>,
    /// The right-clicked rows' File Provider actions, when their provider offers any. Drawn
    /// as one flat group below the cloud items, and kept in `MenuContext` so a click can run
    /// one. `crates/cmdr-file-tools/src/file_provider_actions/`.
    pub file_provider_offer: Slow<Option<ProviderOffer>>,
    /// Whether the menu has "Open with" at all ([`FactsRequest::offers_open_with`]). A request
    /// check, so never pending.
    pub offers_open_with: bool,
    pub open_with: Slow<OpenWithMenu>,
    /// The services macOS offers for this selection, in its own order, one `Share`
    /// submenu item each. EMPTY means macOS offers none and the whole item is left
    /// out: an empty share sheet holding only `Edit Extensions…` is the symptom the
    /// submenu replaced. From `file_system::share::enumerate_offer`.
    pub share_services: Slow<Vec<ShareService>>,
    /// Which of the seven Finder color tags (index 1..=7) the selection already carries.
    /// "Applied" = EVERY selected path has a tag of that color, so the menu shows a
    /// checked (checkmark-composited) circle and the click toggles it off. Index 0 is
    /// unused (colorless). Pending shows no checks until the reads answer.
    pub applied_tag_colors: Slow<[bool; 8]>,
}

/// The facts the menu knows without asking anything slow: answered from the request itself.
#[derive(Clone, Copy, Debug, Default)]
pub struct QuickFacts {
    pub is_icloud_drive: bool,
    pub offers_open_with: bool,
}

/// What the menu builds from: every answered fact in place, every pending one marked
/// [`Slow::Pending`], and every fact nobody asked for at its empty answer. Also hands back
/// the `Share` offer when it answered, for the caller to arm on the main thread.
pub fn file_context_info(
    quick: QuickFacts,
    ready: Vec<(FactKind, Fact)>,
    pending: &BTreeSet<FactKind>,
) -> (FileContextInfo, Option<ShareOffer>) {
    let mut info = FileContextInfo {
        is_icloud_drive: quick.is_icloud_drive,
        offers_open_with: quick.offers_open_with,
        ..FileContextInfo::default()
    };
    for kind in pending {
        match kind {
            FactKind::SyncStatus => info.sync_status = Slow::Pending,
            FactKind::DriveLinks => info.google_drive_links = Slow::Pending,
            FactKind::ProviderOffer => info.file_provider_offer = Slow::Pending,
            FactKind::OpenWith => info.open_with = Slow::Pending,
            FactKind::Share => info.share_services = Slow::Pending,
            FactKind::Tags => info.applied_tag_colors = Slow::Pending,
        }
    }
    let mut share_offer = None;
    for (_, fact) in ready {
        match fact {
            Fact::SyncStatus(status) => info.sync_status = Slow::Ready(status),
            Fact::DriveLinks(links) => info.google_drive_links = Slow::Ready(links),
            Fact::ProviderOffer(offer) => info.file_provider_offer = Slow::Ready(offer),
            Fact::OpenWith(choices) => info.open_with = Slow::Ready(choices),
            Fact::Share(offer) => {
                let services = offer
                    .as_ref()
                    .map(|offer| offer.services().to_vec())
                    .unwrap_or_default();
                info.share_services = Slow::Ready(services);
                share_offer = offer;
            }
            Fact::Tags(applied) => info.applied_tag_colors = Slow::Ready(applied),
        }
    }
    (info, share_offer)
}

/// What a click in the file context menu resolves through beyond the listed "Open with" apps
/// (`MenuContext.open_with_apps`, shared with Windows): set as the menu is built, and again as
/// each late fact lands, until the next right-click clears it.
#[derive(Clone, Default)]
pub struct ClickTargets {
    /// The File Provider actions the menu offered, which an `fp-action:<index>` click indexes
    /// into.
    pub file_provider_offer: Option<ProviderOffer>,
    /// The "Send to" items' apps, which an `open-with-send-to:<index>` click indexes into.
    pub send_to_apps: Vec<PathBuf>,
    /// Whether a row is a folder: a listed "Open with" app picked now joins "Send to", and
    /// "Other…"'s panel says "items". The primary row's answer until "Open with" lands.
    pub rows_hold_a_folder: bool,
}

/// The paths to ask LaunchServices about for these rows' apps. A file inside an archive, or on a
/// server, has nothing at its path to type, so a stand-in with the same extension is asked about.
pub(crate) fn paths_to_ask_about(native: &[PathBuf], server_file_names: &[String]) -> Vec<PathBuf> {
    use crate::file_viewer::open_with_extract::listing_path;
    let on_servers = server_file_names.iter().map(|name| {
        // allowed-native-text: only the extension is read, for a stand-in; nothing opens it
        listing_path(std::path::Path::new(name), false)
    });
    native
        .iter()
        .map(|path| listing_path(path, true))
        .chain(on_servers)
        .collect()
}

/// The production jobs for `request`, one per fact it needs.
fn jobs_for(request: FactsRequest) -> Vec<(FactKind, FactJob)> {
    let FactsRequest {
        primary,
        paths,
        server_file_names,
        is_directory,
        listing_id,
        ..
    } = &request;
    let kinds = request.kinds();
    let mut jobs: Vec<(FactKind, FactJob)> = Vec::new();
    for kind in kinds {
        let primary = primary.clone();
        let paths = paths.clone();
        let server_file_names = server_file_names.clone();
        let listing_id = listing_id.clone();
        let is_directory = *is_directory;
        let job: FactJob = match kind {
            FactKind::SyncStatus => Box::new(move || {
                Fact::SyncStatus(crate::file_system::sync_status::status_within_blocking(
                    &primary.to_string_lossy(),
                    SYNC_STATUS_BUDGET,
                ))
            }),
            FactKind::DriveLinks => {
                Box::new(move || Fact::DriveLinks(crate::file_system::google_drive::item_links(&primary, is_directory)))
            }
            FactKind::ProviderOffer => Box::new(move || {
                Fact::ProviderOffer(crate::file_system::file_provider_actions::offer_for(
                    &paths,
                    FILE_PROVIDER_ACTIONS_BUDGET,
                ))
            }),
            FactKind::OpenWith => Box::new(move || {
                let listing_paths = paths_to_ask_about(&paths, &server_file_names);
                let mut menu = crate::file_system::open_with::compute_open_with_menu(listing_paths);
                // A rule opens files by extension; a folder in the rows has none to give it.
                if !menu.rows_hold_a_folder {
                    menu.always = crate::file_system::open_rules::platform::always::offer_for(&paths);
                }
                Fact::OpenWith(menu.with_send_to())
            }),
            FactKind::Share => Box::new(move || Fact::Share(crate::file_system::share::enumerate_offer(&paths))),
            FactKind::Tags => Box::new(move || {
                // Which colors the WHOLE selection carries: each path's tags read once, and a
                // color counts only when every path has it.
                let paths = paths.iter().map(|path| path.to_string_lossy().into_owned()).collect();
                Fact::Tags(crate::file_system::tags_io::applied_colors_blocking(listing_id, paths))
            }),
        };
        jobs.push((kind, job));
    }
    jobs
}

#[cfg(test)]
mod tests {
    use super::*;
    use cmdr_about::gather::Task;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::time::Instant;

    const LONG: Duration = Duration::from_secs(5);

    /// Runs each job on a thread of its own, like the pool does.
    fn on_threads(job: Task) {
        std::thread::spawn(job);
    }

    fn quick(kind: FactKind) -> (FactKind, FactJob) {
        (kind, Box::new(move || fact_of(kind)))
    }

    /// A job that answers only once `release` fires, and says on `started` when it's running.
    fn held(kind: FactKind) -> ((FactKind, FactJob), mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (release, wait) = mpsc::channel::<()>();
        let (running, started) = mpsc::channel::<()>();
        let job: FactJob = Box::new(move || {
            let _ = running.send(());
            let _ = wait.recv();
            fact_of(kind)
        });
        ((kind, job), started, release)
    }

    fn fact_of(kind: FactKind) -> Fact {
        match kind {
            FactKind::SyncStatus => Fact::SyncStatus(SyncStatus::Synced),
            FactKind::DriveLinks => Fact::DriveLinks(None),
            FactKind::ProviderOffer => Fact::ProviderOffer(None),
            FactKind::OpenWith => Fact::OpenWith(OpenWithMenu::default()),
            FactKind::Share => Fact::Share(None),
            FactKind::Tags => Fact::Tags([false; 8]),
        }
    }

    /// The kinds that answered, checked against each answer's own kind so a job keyed
    /// wrongly can't hide.
    fn kinds(facts: &[(FactKind, Fact)]) -> BTreeSet<FactKind> {
        facts
            .iter()
            .map(|(kind, fact)| {
                assert_eq!(*kind, fact.kind(), "a job answers the fact it's keyed by");
                *kind
            })
            .collect()
    }

    #[test]
    fn when_every_fact_answers_in_time_the_menu_gets_them_all_and_nothing_is_late() {
        let gathering = start_with(vec![quick(FactKind::Tags), quick(FactKind::DriveLinks)], on_threads);
        let (late_tx, late_rx) = mpsc::channel();
        let collected = gathering.collect(Instant::now() + LONG, move |_, fact: Fact| {
            let _ = late_tx.send(fact.kind());
        });
        assert_eq!(
            kinds(&collected.ready),
            BTreeSet::from([FactKind::Tags, FactKind::DriveLinks])
        );
        assert!(collected.pending.is_empty());
        assert!(
            late_rx.try_recv().is_err(),
            "a fact that answered in time must not also arrive late"
        );
    }

    /// The menu stops waiting at the deadline, builds with what answered, and the slow
    /// fact reaches the late route when it finally answers.
    #[test]
    fn a_slow_fact_misses_the_deadline_and_then_arrives_through_the_late_route() {
        let (slow, _started, release) = held(FactKind::Share);
        let gathering = start_with(vec![quick(FactKind::Tags), slow], on_threads);
        let (late_tx, late_rx) = mpsc::channel();
        let started = Instant::now();
        let collected = gathering.collect(started + Duration::from_millis(50), move |_, fact: Fact| {
            let _ = late_tx.send(fact.kind());
        });
        assert!(
            started.elapsed() < LONG,
            "the wait must end at the deadline, not when the slow fact answers"
        );
        assert_eq!(kinds(&collected.ready), BTreeSet::from([FactKind::Tags]));
        assert_eq!(collected.pending, BTreeSet::from([FactKind::Share]));
        release.send(()).expect("the held job is waiting");
        assert_eq!(late_rx.recv_timeout(LONG), Ok(FactKind::Share));
    }

    /// Once the menu closed, a late answer goes nowhere, and a job that hadn't started yet
    /// doesn't do its work at all.
    #[test]
    fn a_cancelled_gathering_drops_late_answers_and_skips_queued_work() {
        let (slow, started, release) = held(FactKind::ProviderOffer);
        let gathering = start_with(vec![slow], on_threads);
        let (late_tx, late_rx) = mpsc::channel();
        let collected = gathering.collect(Instant::now(), move |_, fact: Fact| {
            let _ = late_tx.send(fact.kind());
        });
        // Cancel only once the job is RUNNING: its thread may start after the cancel, and then
        // it rightly skips its work (the second half below) and drops the receiver `release`
        // sends to.
        started.recv_timeout(LONG).expect("the held job starts");
        collected.cancel.cancel();
        release.send(()).expect("the held job is waiting");
        // The late route is the last owner of `late_tx`: once the job has answered and the
        // gathering is gone, the channel closes, so "nothing arrived" needs no wait.
        drop(collected);
        assert_eq!(
            late_rx.recv_timeout(LONG),
            Err(mpsc::RecvTimeoutError::Disconnected),
            "a late answer for a closed menu must go nowhere"
        );

        // A job that only starts after the cancel never runs.
        let ran = Arc::new(AtomicBool::new(false));
        let ran_in_job = Arc::clone(&ran);
        let (queued, run_queued) = mpsc::channel::<Task>();
        let gathering = start_with(
            vec![(
                FactKind::Tags,
                Box::new(move || {
                    ran_in_job.store(true, Ordering::SeqCst);
                    Fact::Tags([false; 8])
                }),
            )],
            |job| queued.send(job).expect("the queue is open"),
        );
        let collected = gathering.collect(Instant::now(), |_, _| {});
        collected.cancel.cancel();
        (run_queued.recv().expect("one job was queued"))();
        assert!(!ran.load(Ordering::SeqCst), "work for a closed menu must be skipped");
    }

    /// The menu builds a pending fact's part to be filled in later, an answered one in place,
    /// and one nobody asked about at its empty answer.
    #[test]
    fn the_info_marks_pending_facts_fills_answered_ones_and_leaves_the_rest_empty() {
        let mut applied = [false; 8];
        applied[3] = true;
        let (info, share_offer) = file_context_info(
            QuickFacts {
                is_icloud_drive: true,
                offers_open_with: true,
            },
            vec![
                (FactKind::Tags, Fact::Tags(applied)),
                (FactKind::SyncStatus, Fact::SyncStatus(SyncStatus::OnlineOnly)),
            ],
            &BTreeSet::from([FactKind::Share, FactKind::ProviderOffer]),
        );
        assert!(info.is_icloud_drive);
        assert_eq!(info.applied_tag_colors.ready(), Some(&applied));
        assert_eq!(info.sync_status.ready(), Some(&SyncStatus::OnlineOnly));
        assert!(info.share_services.is_pending());
        assert!(info.file_provider_offer.is_pending());
        assert!(share_offer.is_none(), "a pending Share has no offer to arm yet");
        // Never asked: answered, and empty.
        assert!(
            info.open_with
                .ready()
                .is_some_and(|menu| menu.choices.candidates.is_empty() && menu.send_to.is_empty())
        );
        assert!(info.offers_open_with);
        assert_eq!(info.google_drive_links.ready(), Some(&None));
    }

    #[test]
    fn a_right_click_asks_only_for_the_facts_its_menu_can_show() {
        let request = |is_directory: bool, is_icloud_drive, rows_are_os_paths: bool| FactsRequest {
            primary: PathBuf::from("/x"),
            paths: vec![PathBuf::from("/x")],
            server_file_names: Vec::new(),
            is_directory,
            routed_rows_hold_a_folder: is_directory && !rows_are_os_paths,
            is_icloud_drive,
            can_share: rows_are_os_paths,
            can_tag: rows_are_os_paths,
            listing_id: None,
        };
        // A folder inside an archive: no Open with, no Share, no tag colors, no eviction pair.
        assert_eq!(
            request(true, false, false).kinds(),
            BTreeSet::from([FactKind::DriveLinks, FactKind::ProviderOffer])
        );
        // A folder on this Mac: Open with, for the apps that open folders (#772).
        assert_eq!(
            request(true, false, true).kinds(),
            BTreeSet::from([
                FactKind::DriveLinks,
                FactKind::ProviderOffer,
                FactKind::OpenWith,
                FactKind::Share,
                FactKind::Tags,
            ])
        );
        // A file inside an archive still gets Open with: the app is handed a copy.
        assert!(request(false, false, false).kinds().contains(&FactKind::OpenWith));
        // A file in iCloud Drive: everything.
        assert_eq!(
            request(false, true, true).kinds(),
            BTreeSet::from([
                FactKind::SyncStatus,
                FactKind::DriveLinks,
                FactKind::ProviderOffer,
                FactKind::OpenWith,
                FactKind::Share,
                FactKind::Tags,
            ])
        );
    }
}

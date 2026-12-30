//! Fakes for the seams a test reads back, so a test can build an engine of its
//! own and assert on what the engine reported. `testing::TestOperations` is an
//! engine over one of each.
//!
//! - [`RecordingEngineEvents`]: every engine-wide fact, in order.
//! - [`FakeVolumes`]: a registry the test fills, answering the engine's volume
//!   questions from it alone.
//! - [`RecordingOwnWrites`]: every path the engine announced before writing it.
//! - [`SettablePacing`]: a rollback pace the test sets on its engine alone.
//! - [`pane_order_host`]: a volume host for a backend a test builds, with no
//!   panes but the panes' name order.
//! - [`PaneListings`]: panes a test opens, over a listing engine of its own,
//!   for the cells that seed the fresh-listing oracle.

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use cmdr_collation::NameCollator;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::app_paths::RootMove;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::host::listings::ListingHost;
use cmdr_fs::volume::{
    DirectoryChange, ResolvedVolume, RoutedKind, SupportedDates, Volume, VolumeId, root_volume_id_ref,
};
use cmdr_listing::testing::TestEngine;
use cmdr_listing::{DirectorySortMode, EffectiveSort, SortColumn, SortOrder, TagReads, sort_entries};
use cmdr_operation_log::rollback::VolumeLookup;

use super::super::types::{
    LeftoversKeptEvent, LinkDoubt, OperationsChanged, RenamedItemBack, WriteConflictCompareProgressEvent,
    WriteConflictComparedEvent, WriteProgressEvent,
};
use super::{
    EngineEvents, InstantMutationFact, OperationErrorReport, OperationVolumes, OwnWrites, Pacing, UnregisteredVolume,
    VolumeAnswer,
};
use cmdr_operation_log::rollback::RollbackReport;
use cmdr_operation_log::types::Initiator;

/// Records every engine-wide fact it hears.
// DEFAULT-OK: a recorder that has heard nothing yet is exactly empty lists.
#[derive(Default)]
#[allow(
    missing_docs,
    reason = "a test recorder: each field holds the facts of the `EngineEvents` method it's named after, in order"
)]
pub struct RecordingEngineEvents {
    pub operations_changed: Mutex<Vec<OperationsChanged>>,
    pub volumes_busy_changed: Mutex<Vec<Vec<VolumeId>>>,
    pub transfers_started: Mutex<Vec<Vec<VolumeId>>>,
    pub transfers_finished: Mutex<Vec<Vec<VolumeId>>>,
    pub leftovers_kept: Mutex<Vec<LeftoversKeptEvent>>,
    pub renamed_items_back: Mutex<Vec<RenamedItemBack>>,
    pub items_left: Mutex<Vec<AppPathBuf>>,
    pub instant_mutations: Mutex<Vec<InstantMutationFact>>,
    /// `(initiator, narrowed, report)` per reversal that ran.
    pub rollbacks: Mutex<Vec<(Initiator, bool, RollbackReport)>>,
    pub error_reports: Mutex<Vec<OperationErrorReport>>,
    pub scan_wait_progress: Mutex<Vec<WriteProgressEvent>>,
    pub conflict_compare_progress: Mutex<Vec<WriteConflictCompareProgressEvent>>,
    pub conflicts_compared: Mutex<Vec<WriteConflictComparedEvent>>,
}

impl EngineEvents for RecordingEngineEvents {
    fn operations_changed(&self, snapshot: OperationsChanged) {
        self.operations_changed.lock_ignore_poison().push(snapshot);
    }
    fn volumes_busy_changed(&self, volume_ids: Vec<VolumeId>) {
        self.volumes_busy_changed.lock_ignore_poison().push(volume_ids);
    }
    fn transfer_started(&self, volume_ids: &[VolumeId]) {
        self.transfers_started.lock_ignore_poison().push(volume_ids.to_vec());
    }
    fn transfer_finished(&self, volume_ids: &[VolumeId]) {
        self.transfers_finished.lock_ignore_poison().push(volume_ids.to_vec());
    }
    fn leftovers_kept(&self, notice: LeftoversKeptEvent) {
        self.leftovers_kept.lock_ignore_poison().push(notice);
    }
    fn renamed_item_back(&self, notice: RenamedItemBack) {
        self.renamed_items_back.lock_ignore_poison().push(notice);
    }
    fn item_left(&self, place: &AppPath) {
        self.items_left.lock_ignore_poison().push(place.to_owned());
    }
    fn instant_mutation_settled(&self, fact: InstantMutationFact) {
        self.instant_mutations.lock_ignore_poison().push(fact);
    }
    fn rollback_settled(&self, initiator: Initiator, narrowed: bool, report: &RollbackReport) {
        self.rollbacks
            .lock_ignore_poison()
            .push((initiator, narrowed, report.clone()));
    }
    fn error_report(&self, report: OperationErrorReport) {
        self.error_reports.lock_ignore_poison().push(report);
    }
    fn scan_wait_progress(&self, event: WriteProgressEvent) {
        self.scan_wait_progress.lock_ignore_poison().push(event);
    }
    fn conflict_compare_progress(&self, event: WriteConflictCompareProgressEvent) {
        self.conflict_compare_progress.lock_ignore_poison().push(event);
    }
    fn conflict_compared(&self, event: WriteConflictComparedEvent) {
        self.conflicts_compared.lock_ignore_poison().push(event);
    }
}

/// What [`FakeVolumes`] calls with each id it registers.
type ArrivalListener = Arc<dyn Fn(&VolumeId) + Send + Sync>;
/// One `on_folder_listed` listener.
type FolderListener = Arc<dyn Fn(&VolumeId, &AppPath) + Send + Sync>;

/// A volume registry the test fills: nothing is an archive, nothing routes but
/// what [`FakeVolumes::route`] adds, and an id it doesn't hold is gone. A
/// registration, and a registered volume's reconnect, announce the id to every
/// arrival listener, inside the call, as the app's registry does.
// DEFAULT-OK: a registry the test hasn't filled holds no volume, which is what it says.
#[derive(Default)]
pub struct FakeVolumes {
    volumes: Mutex<HashMap<VolumeId, Arc<dyn Volume>>>,
    arrival_listeners: Mutex<Vec<ArrivalListener>>,
    folder_listeners: Mutex<Vec<FolderListener>>,
    routes: Mutex<Vec<FakeRoute>>,
    /// Set by [`Self::undecided_route`]: paths a route couldn't decide on (reads go to the drive).
    undecided: Mutex<Vec<(AppPathBuf, RoutedKind)>>,
    /// Set by [`Self::without_local_disk`]: the browser demo's shape, where no id
    /// is the local disk. `false` (the desktop's `"root"`) by default.
    no_local_disk: AtomicBool,
    /// Set by [`Self::move_root`]: where each volume's recorded paths move now.
    root_moves: Mutex<HashMap<VolumeId, RootMove>>,
    /// Set by [`Self::reach_share_at`]: a share's active root and its others.
    share_roots: Mutex<HashMap<VolumeId, RootMove>>,
    /// Set by [`Self::set_ejecting`]: the volumes an eject is taking down.
    ejecting: Mutex<Vec<VolumeId>>,
    /// Set by [`Self::answer_ejects_with`].
    eject_answer: Mutex<Option<EjectAnswer>>,
    /// Told when [`Self::set_ejecting`] ends an eject.
    eject_listeners: Mutex<Vec<Arc<dyn Fn() + Send + Sync>>>,
    /// Set by [`Self::appears_when_asked`].
    unnoticed: Mutex<HashMap<VolumeId, Arc<dyn Volume>>>,
    /// Set by [`Self::play_share`].
    shares: Mutex<Vec<FakeShare>>,
    /// Set by [`Self::play_reopening`].
    reopening: Mutex<Option<Reopening>>,
}

/// Answers [`OperationVolumes::is_ejecting`] in place of the set, asked each time.
type EjectAnswer = Arc<dyn Fn(&VolumeId) -> bool + Send + Sync>;

/// What [`FakeVolumes`] answers when a share is to be opened again: whether that's up to the person.
type Reopening = Arc<dyn Fn() -> VolumeAnswer<'static, bool> + Send + Sync>;

/// A mounted share [`FakeVolumes`] knows, and what asking for its direct connection answers.
struct FakeShare {
    volume_id: VolumeId,
    root: AppPathBuf,
    direct: Result<Arc<dyn Volume>, LinkDoubt>,
    times_asked: usize,
    /// How often it was connected for picked files and links alone.
    times_connected_soon: usize,
    /// Set by [`FakeVolumes::only_mounted`].
    only_mounted_as: Option<String>,
}

/// A path prefix [`FakeVolumes`] serves through a route rather than its drive.
struct FakeRoute {
    under: AppPathBuf,
    kind: RoutedKind,
    volume: Arc<dyn Volume>,
}

impl FakeVolumes {
    /// From now on, asking for a share to be opened again runs `answer`.
    pub fn play_reopening(&self, answer: impl Fn() -> VolumeAnswer<'static, bool> + Send + Sync + 'static) {
        *self.reopening.lock_ignore_poison() = Some(Arc::new(answer));
    }

    /// From now on, `volume_id`'s recorded paths move as `root_move` says, as the app's
    /// saved-roots rebase answers for a drive back on another letter.
    pub fn move_root(&self, volume_id: &VolumeId, root_move: RootMove) {
        self.root_moves
            .lock_ignore_poison()
            .insert(volume_id.clone(), root_move);
    }

    /// From now on, the share `volume_id` is reached at every root in `roots`, as the app answers
    /// for a Windows share at its drive letter and its UNC root.
    pub fn reach_share_at(&self, volume_id: &VolumeId, roots: RootMove) {
        self.share_roots.lock_ignore_poison().insert(volume_id.clone(), roots);
    }

    /// From now on, `volume_id` is (or, with `false`, isn't) being ejected. An
    /// eject ending tells every listener, as the app's landing does.
    pub fn set_ejecting(&self, volume_id: &VolumeId, ejecting: bool) {
        {
            let mut set = self.ejecting.lock_ignore_poison();
            set.retain(|id| id != volume_id);
            if ejecting {
                set.push(volume_id.clone());
            }
        }
        if !ejecting {
            // Outside the lock: a listener runs an admission pass that asks again.
            let listeners = self.eject_listeners.lock_ignore_poison().clone();
            for listener in listeners {
                listener();
            }
        }
    }

    /// From now on, `answer` says whether a volume is being ejected, so a test can begin an
    /// eject right between two of the engine's questions.
    pub fn answer_ejects_with(&self, answer: impl Fn(&VolumeId) -> bool + Send + Sync + 'static) {
        *self.eject_answer.lock_ignore_poison() = Some(Arc::new(answer));
    }

    /// From now on, no volume id is the local disk (the browser demo's host),
    /// so `"root"` is a volume like any other.
    pub fn without_local_disk(&self) {
        self.no_local_disk.store(true, Ordering::Relaxed);
    }

    /// From now on, the volume registered under `volume_id` is a share mounted at `root`: asking
    /// for its direct connection registers `direct` in its place, or answers why there is none.
    /// Playing it again changes the answer.
    pub fn play_share(&self, volume_id: &VolumeId, root: &AppPath, direct: Result<Arc<dyn Volume>, LinkDoubt>) {
        let mut shares = self.shares.lock_ignore_poison();
        shares.retain(|share| share.volume_id != *volume_id);
        shares.push(FakeShare {
            volume_id: volume_id.clone(),
            root: root.to_owned(),
            direct,
            times_asked: 0,
            times_connected_soon: 0,
            only_mounted_as: None,
        });
    }

    /// From now on, the share played under `volume_id` is only mounted: no volume serves it, and
    /// only the mount table names it, as `label`.
    pub fn only_mounted(&self, volume_id: &VolumeId, label: &str) {
        let mut shares = self.shares.lock_ignore_poison();
        if let Some(share) = shares.iter_mut().find(|share| share.volume_id == *volume_id) {
            share.only_mounted_as = Some(label.to_string());
        }
        drop(shares);
        self.unregister(volume_id);
    }

    /// How often the share was put on its direct connection for picked files and links alone.
    pub fn times_share_was_connected_soon(&self, volume_id: &VolumeId) -> usize {
        let shares = self.shares.lock_ignore_poison();
        shares
            .iter()
            .find(|share| share.volume_id == *volume_id)
            .map_or(0, |share| share.times_connected_soon)
    }

    /// How often the share's direct connection was asked for.
    pub fn times_share_was_asked(&self, volume_id: &VolumeId) -> usize {
        let shares = self.shares.lock_ignore_poison();
        shares
            .iter()
            .find(|share| share.volume_id == *volume_id)
            .map_or(0, |share| share.times_asked)
    }

    /// Serves every path strictly under `under` (on any volume id) through
    /// `volume` as a `kind` route, the way the app routes a `.zip`'s inside or a
    /// repo's `.git/<category>/` trees. A route already at `under` gives way to
    /// it, as the app mints a fresh archive volume once an edit forgets the old
    /// one's index.
    pub fn route(&self, under: &AppPath, kind: RoutedKind, volume: Arc<dyn Volume>) {
        let mut routes = self.routes.lock_ignore_poison();
        routes.retain(|route| *route.under != *under);
        routes.push(FakeRoute {
            under: under.to_owned(),
            kind,
            volume,
        });
    }

    /// Paths under `under` where a `kind` route couldn't decide (a restic repo whose listing
    /// failed or outran its deadline): they resolve to the drive with
    /// [`ResolvedVolume::unconfirmed`] set, so a write must refuse.
    pub fn undecided_route(&self, under: &AppPath, kind: RoutedKind) {
        self.undecided.lock_ignore_poison().push((under.to_owned(), kind));
    }

    /// The route serving `path`: one it lies strictly under, or, when `at_root`,
    /// one rooted at it too. The app's `resolve` routes an archive's own path
    /// (a destination there is the archive's root folder), while its lexical
    /// gate keeps the `.zip` a file for every other question.
    fn route_for(&self, path: &AppPath, at_root: bool) -> Option<(RoutedKind, Arc<dyn Volume>)> {
        self.routes
            .lock_ignore_poison()
            .iter()
            .find(|route| (at_root || *path != *route.under) && path.starts_with(&route.under))
            .map(|route| (route.kind, Arc::clone(&route.volume)))
    }

    /// Registers `volume` under `volume_id`, then tells every arrival listener.
    pub fn register(&self, volume_id: &VolumeId, volume: Arc<dyn Volume>) {
        self.volumes.lock_ignore_poison().insert(volume_id.clone(), volume);
        self.announce(volume_id);
    }

    /// From now on, `volume` is there but nothing has registered it, as a cloud drive set up while
    /// the app runs: the host registers it once it's asked ([`OperationVolumes::adopt_unregistered`]).
    pub fn appears_when_asked(&self, volume_id: &VolumeId, volume: Arc<dyn Volume>) {
        self.unnoticed.lock_ignore_poison().insert(volume_id.clone(), volume);
    }

    /// The volume registered under `volume_id` left, as an ejected drive does.
    pub fn unregister(&self, volume_id: &VolumeId) {
        self.volumes.lock_ignore_poison().remove(volume_id);
    }

    /// The volume registered under `volume_id` reconnected in place: tells
    /// every arrival listener, as the app's registry does on a `Connected`
    /// transition. Silent for an id it doesn't hold.
    pub fn reconnected(&self, volume_id: &VolumeId) {
        if self.get(volume_id).is_some() {
            self.announce(volume_id);
        }
    }

    /// A pane started listing `folder` on `volume_id`: tells every listener,
    /// as the app's listing command does.
    pub fn listed(&self, volume_id: &VolumeId, folder: &AppPath) {
        // Outside the lock, so a listener may ask this registry back.
        let listeners = self.folder_listeners.lock_ignore_poison().clone();
        for listener in listeners {
            listener(volume_id, folder);
        }
    }

    fn announce(&self, volume_id: &VolumeId) {
        // Outside both locks, so a listener may ask this registry back.
        let listeners = self.arrival_listeners.lock_ignore_poison().clone();
        for listener in listeners {
            listener(volume_id);
        }
    }
}

impl VolumeLookup for FakeVolumes {
    fn get(&self, volume_id: &VolumeId) -> Option<Arc<dyn Volume>> {
        self.volumes.lock_ignore_poison().get(volume_id).cloned()
    }

    fn root_move(&self, volume_id: &VolumeId) -> Option<RootMove> {
        self.root_moves.lock_ignore_poison().get(volume_id).cloned()
    }

    fn serving<'a>(&'a self, volume_id: &'a VolumeId, path: &'a AppPath) -> VolumeAnswer<'a, Option<Arc<dyn Volume>>> {
        Box::pin(async move { OperationVolumes::resolve(self, volume_id, path).await.volume })
    }
}

impl OperationVolumes for FakeVolumes {
    fn share_root_move(&self, volume_id: &VolumeId) -> Option<RootMove> {
        self.share_roots.lock_ignore_poison().get(volume_id).cloned()
    }

    fn resolve<'a>(&'a self, volume_id: &'a VolumeId, path: &'a AppPath) -> VolumeAnswer<'a, ResolvedVolume> {
        let resolved = match self.route_for(path, true) {
            Some((kind, volume)) => ResolvedVolume {
                volume: Some(volume),
                path: path.to_owned(),
                routed: Some(kind),
                unconfirmed: None,
            },
            None => {
                let undecided = self
                    .undecided
                    .lock_ignore_poison()
                    .iter()
                    .find(|(under, _)| path.starts_with(under))
                    .map(|(_, kind)| *kind);
                match undecided {
                    Some(kind) => ResolvedVolume::undecided(self.get(volume_id), path, kind),
                    None => ResolvedVolume::passthrough_at(self.get(volume_id), path),
                }
            }
        };
        Box::pin(async move { resolved })
    }
    fn routes_over_its_parent(&self, path: &AppPath) -> bool {
        let undecided = |(under, _): &(AppPathBuf, RoutedKind)| *path != **under && path.starts_with(under);
        self.route_for(path, false).is_some() || self.undecided.lock_ignore_poison().iter().any(undecided)
    }
    fn path_is_inside_archive<'a>(&'a self, _volume_id: &'a VolumeId, path: &'a AppPath) -> VolumeAnswer<'a, bool> {
        Box::pin(async move { matches!(self.route_for(path, false), Some((RoutedKind::Archive, _))) })
    }
    fn path_crosses_archive_boundary<'a>(
        &'a self,
        _volume_id: &'a VolumeId,
        path: &'a AppPath,
    ) -> VolumeAnswer<'a, bool> {
        Box::pin(async move { matches!(self.route_for(path, true), Some((RoutedKind::Archive, _))) })
    }
    fn find_by_root(&self, root: &AppPath) -> Option<(VolumeId, Arc<dyn Volume>)> {
        self.volumes
            .lock_ignore_poison()
            .iter()
            .find(|(_, volume)| volume.root() == root)
            .map(|(id, volume)| (id.clone(), Arc::clone(volume)))
    }
    /// As the app's registry does, or a zip that kept its size and its second would be read by the
    /// directory it had before the edit.
    fn forget_archive_index(&self, archive_path: &AppPath) {
        for route in self.routes.lock_ignore_poison().iter() {
            if *route.under == *archive_path
                && let Some(archive) = route.volume.as_any().downcast_ref::<cmdr_archive::ArchiveVolume>()
            {
                archive.forget_parsed_index();
            }
        }
    }
    fn on_volume_arrival(&self, listener: Box<dyn Fn(&VolumeId) + Send + Sync>) {
        self.arrival_listeners.lock_ignore_poison().push(Arc::from(listener));
    }
    fn on_folder_listed(&self, listener: Box<dyn Fn(&VolumeId, &AppPath) + Send + Sync>) {
        self.folder_listeners.lock_ignore_poison().push(Arc::from(listener));
    }
    fn unregistered<'a>(&'a self, _volume_id: &'a VolumeId) -> VolumeAnswer<'a, UnregisteredVolume> {
        Box::pin(async { UnregisteredVolume::Gone })
    }
    fn adopt_unregistered<'a>(&'a self, volume_id: &'a VolumeId) -> VolumeAnswer<'a, ()> {
        let found = self.unnoticed.lock_ignore_poison().remove(volume_id);
        if let Some(volume) = found {
            self.register(volume_id, volume);
        }
        Box::pin(async {})
    }

    fn reopen_share<'a>(&'a self, _volume: &'a Arc<dyn Volume>) -> VolumeAnswer<'a, bool> {
        let play = self.reopening.lock_ignore_poison().clone();
        match play {
            Some(answer) => answer(),
            None => Box::pin(async { false }),
        }
    }

    fn local_disk_id(&self) -> Option<&VolumeId> {
        (!self.no_local_disk.load(Ordering::Relaxed)).then_some(root_volume_id_ref())
    }

    fn share_at(&self, _volume_id: &VolumeId, path: &AppPath) -> Option<VolumeId> {
        let shares = self.shares.lock_ignore_poison();
        shares
            .iter()
            .find(|share| path.starts_with(&share.root) && share.only_mounted_as.is_none())
            .map(|share| share.volume_id.clone())
    }

    fn mounted_share_at(&self, path: &AppPath) -> Option<(VolumeId, String)> {
        let shares = self.shares.lock_ignore_poison();
        shares.iter().find_map(|share| {
            let label = share.only_mounted_as.clone()?;
            path.starts_with(&share.root).then(|| (share.volume_id.clone(), label))
        })
    }

    fn connect_share<'a>(&'a self, volume_id: &'a VolumeId) -> VolumeAnswer<'a, Result<(), LinkDoubt>> {
        Box::pin(async move {
            let direct = {
                let mut shares = self.shares.lock_ignore_poison();
                let share = shares
                    .iter_mut()
                    .find(|share| share.volume_id == *volume_id && share.only_mounted_as.is_none())
                    .ok_or(LinkDoubt::NotReachable)?;
                share.times_asked += 1;
                share.direct.clone()?
            };
            self.register(volume_id, direct);
            Ok(())
        })
    }

    fn connect_share_soon<'a>(&'a self, volume_id: &'a VolumeId) -> VolumeAnswer<'a, ()> {
        Box::pin(async move {
            let direct = {
                let mut shares = self.shares.lock_ignore_poison();
                let Some(share) = shares.iter_mut().find(|share| share.volume_id == *volume_id) else {
                    return;
                };
                share.times_connected_soon += 1;
                share.direct.clone()
            };
            if let Ok(direct) = direct {
                self.register(volume_id, direct);
            }
        })
    }

    fn is_ejecting(&self, volume_id: &VolumeId) -> bool {
        let answer = self.eject_answer.lock_ignore_poison().clone();
        if let Some(answer) = answer {
            return answer(volume_id);
        }
        self.ejecting
            .lock_ignore_poison()
            .iter()
            .any(|id| id.as_str() == volume_id.as_str())
    }

    fn on_eject_ended(&self, listener: Box<dyn Fn() + Send + Sync>) {
        self.eject_listeners.lock_ignore_poison().push(Arc::from(listener));
    }
}

/// Records every path the engine announced, in order, with whether anything
/// (file, folder, or symlink) sat there at that moment: an announce that came
/// after its syscall shows as a creation that already existed.
// DEFAULT-OK: a recorder that has heard no announce yet is exactly an empty list.
#[derive(Default)]
pub struct RecordingOwnWrites {
    /// Each announced path, and whether anything sat there when it was announced.
    pub announced: Mutex<Vec<(PathBuf, bool)>>,
}

impl RecordingOwnWrites {
    /// Every announce under `root`, its path relative to `root`, in call order.
    pub fn announced_under(&self, root: &Path) -> Vec<(PathBuf, bool)> {
        self.announced
            .lock_ignore_poison()
            .iter()
            .filter_map(|(path, existed)| Some((path.strip_prefix(root).ok()?.to_path_buf(), *existed)))
            .collect()
    }
}

impl OwnWrites for RecordingOwnWrites {
    fn announce(&self, path: &Path) {
        let existed = cmdr_fs::disk::symlink_metadata(path).is_ok();
        self.announced.lock_ignore_poison().push((path.to_path_buf(), existed));
    }
}

/// Paces each rollback item by what the test set, and nothing else: one
/// engine's pace, where the app's (`test_mode`'s throttle) is the process's.
// DEFAULT-OK: a pace nobody set is no pause, which is every real build's answer.
#[derive(Default)]
pub struct SettablePacing {
    rollback_millis: AtomicU64,
}

impl SettablePacing {
    /// Paces each rollback item by `pace` from now on; `None` stops pacing.
    pub fn set_rollback_pace(&self, pace: Option<Duration>) {
        let millis = pace.map_or(0, |pace| u64::try_from(pace.as_millis()).unwrap_or(u64::MAX));
        self.rollback_millis.store(millis, Ordering::SeqCst);
    }
}

impl Pacing for SettablePacing {
    fn copy_throttle(&self) -> Option<Duration> {
        None
    }

    fn copy_throttle_for(&self, _source: &Path) -> Option<Duration> {
        None
    }

    fn scan_preview_delay(&self) -> Option<Duration> {
        None
    }

    fn rollback_pace(&self) -> Option<Duration> {
        match self.rollback_millis.load(Ordering::SeqCst) {
            0 => None,
            millis => Some(Duration::from_millis(millis)),
        }
    }
}

/// A volume host for a backend a test builds (a `LocalVolume`, an archive
/// volume): no panes, so every change goes nowhere and every oracle question
/// misses, but a local listing comes back in the panes' name order, as under
/// the app's host. The engine's walkers take a listing's order as is, so a
/// scenario keeps running in the order it was written against.
pub fn pane_order_host() -> VolumeHost {
    VolumeHost::builder()
        .listings(Arc::new(PaneOrderListings::new()))
        .build()
}

/// The local disk as a test's `root` volume: a `LocalVolume` at the filesystem root
/// holding the test scratch space (`cmdr_fs::testing::scratch_root`): `/` on macOS and
/// Linux, its drive on Windows, where a bare `/` is drive-relative and refuses every
/// `C:/…` path a journal row reads back as. So a fixture's absolute paths resolve as
/// they do on the app's `root`.
pub fn scratch_disk_root() -> Arc<dyn Volume> {
    let scratch = cmdr_fs::testing::scratch_root();
    let root = scratch.ancestors().last().unwrap_or(&scratch).to_path_buf();
    Arc::new(cmdr_local::LocalVolume::local_folder(
        "Test root",
        root,
        pane_order_host(),
    ))
}

/// [`pane_order_host`]'s listings, for a walk a test hands listings directly
/// (`WalkContext::listings`).
pub static PANE_ORDER_LISTINGS: PaneOrderListings = PaneOrderListings::new();

/// [`pane_order_host`]'s listings: the app's `sort_listing` over English
/// collation (what `EnglishNameOrder` gives a host with no panes), and nothing
/// else.
pub struct PaneOrderListings {
    collator: OnceLock<Arc<NameCollator>>,
}

impl PaneOrderListings {
    /// No panes; the collator is built on first use.
    pub(crate) const fn new() -> Self {
        Self {
            collator: OnceLock::new(),
        }
    }
}

impl ListingHost for PaneOrderListings {
    fn directory_changed(&self, _volume_id: &VolumeId, _parent_path: &AppPath, _change: DirectoryChange) {}

    fn authoritative_listing(&self, _volume_id: &VolumeId, _path: &AppPath) -> Option<Vec<FileEntry>> {
        None
    }

    fn volumes_with_open_listings(&self, _volume_id_prefix: &str) -> Vec<VolumeId> {
        Vec::new()
    }

    fn refresh_archive_listings<'a>(
        &'a self,
        _volume_id: &'a VolumeId,
        _archive_path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async {})
    }

    fn sort_listing(&self, entries: &mut [FileEntry]) {
        let collator = self.collator.get_or_init(|| Arc::new(NameCollator::new("en")));
        sort_entries(
            collator,
            entries,
            // A name sort reads no date, so no volume's dates change it.
            EffectiveSort::resolve(
                SortColumn::Name,
                SortOrder::Ascending,
                DirectorySortMode::LikeFiles,
                SupportedDates::NONE,
                TagReads::Unreadable,
            ),
        );
    }
}

/// The panes a test shows, answered the way the app answers them
/// (`host_wiring::listing::backends::AppListings`): by a real listing engine, here one
/// of the test's own. The fresh-listing oracle is the engine's, so it answers
/// only for a listing the test inserted ([`Self::panes`] with
/// `TestListing::insert`) on a volume the test showed it ([`Self::show_volume`])
/// whose watch covers every writer.
///
/// What the app's adds and this leaves out: a change also reaching the drive
/// index and the cloud badges, and the FSEvents watch behind a local pane's
/// coverage (no test arms one, so the app answers `None` there too).
pub struct PaneListings {
    panes: TestEngine,
}

impl PaneListings {
    /// No pane open yet.
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            panes: TestEngine::new(),
        })
    }

    /// The listing engine behind the panes: insert a pane's listing here.
    pub fn panes(&self) -> &TestEngine {
        &self.panes
    }

    /// Lets the panes ask `volume` how far its watch reaches, as the app's
    /// registry lets the app's listing engine: the oracle declines for a volume
    /// it can't ask.
    pub fn show_volume(&self, volume_id: &VolumeId, volume: Arc<dyn Volume>) {
        self.panes.volumes.register(volume_id.as_str(), volume);
    }

    /// A volume host over these panes, for a backend or an engine a test builds.
    pub fn host(self: &Arc<Self>) -> VolumeHost {
        VolumeHost::builder()
            .listings(Arc::clone(self) as Arc<dyn ListingHost>)
            .build()
    }
}

impl ListingHost for PaneListings {
    fn directory_changed(&self, volume_id: &VolumeId, parent_path: &AppPath, change: DirectoryChange) {
        self.panes.directory_changed(volume_id, parent_path, change);
    }

    fn authoritative_listing(&self, volume_id: &VolumeId, path: &AppPath) -> Option<Vec<FileEntry>> {
        self.panes.authoritative_listing(volume_id, path)
    }

    fn volumes_with_open_listings(&self, volume_id_prefix: &str) -> Vec<VolumeId> {
        self.panes.volume_ids_with_listings(volume_id_prefix)
    }

    fn refresh_archive_listings<'a>(
        &'a self,
        volume_id: &'a VolumeId,
        archive_path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move { self.panes.refresh_archive_listings(volume_id, archive_path).await })
    }

    fn sort_listing(&self, entries: &mut [FileEntry]) {
        sort_entries(
            &self.panes.collator(),
            entries,
            // A name sort reads no date, so no volume's dates change it.
            EffectiveSort::resolve(
                SortColumn::Name,
                SortOrder::Ascending,
                DirectorySortMode::LikeFiles,
                SupportedDates::NONE,
                TagReads::Unreadable,
            ),
        );
    }
}

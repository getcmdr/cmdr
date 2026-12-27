//! Which facts a card gathers, decided by the item's VOLUME, ❌ never its path.
//!
//! A Finder-mounted SMB share's paths look local (`/Volumes/naspi/…`), so a path
//! prefix would send `MDItem`, `getxattr`, and a 64 KB read at a NAS. Only an item
//! the resolver places on a local volume, whose mount the mount table calls a
//! local disk, gets the local jobs. Everything else is reached [`Way`] by way:
//! through its volume's own calls (`through.rs`), with a plan that goes out
//! before the volume is asked anything, so a dead share still gets its card at
//! once.

use cmdr_fs::app_path::{AppPath, PathArithmetic};
use std::sync::Arc;
use std::time::Duration;

use cmdr_about::actions::{ActionCaps, RemoveBy};
use cmdr_about::card::{AboutFact, OsCaps, PlanInput, VolumeCaps, VolumeLimit, plan};
use cmdr_about::fact::{AboutTarget, FactKind, UnknownWhy};
use cmdr_about::owner::OwnerQuestion;
use cmdr_about::text::ItemText;
use cmdr_agent_tools::place::VolumeKind;
use cmdr_fs::file_extension::is_listed_package;
use cmdr_fs::volume::{RoutedKind, Volume};

use super::event::{AboutRequest, AboutUnavailable};
use super::history::History;
use super::image::ImagePlace;
use super::index::IndexPlace;
use super::jobs::{GATHERED, OsReads, Sources, local_jobs};
use super::model::GateReach;
use super::owner::AppSource;
use super::platform;
use super::probe::{Probe, probe};
use super::session::{Gathered, GatheredFor, ItemReach, PROBE_BUDGET, SubJobs, Watch};
use super::through::{self, ArchiveRecord, Asked, DownloadFrom, STUCK, Through};
use crate::location::Location;
use crate::location::miss::{LocationMissResult, MissToken, volume_not_connected};
use crate::location::resolve::{LocationInput, LocationMiss, ResolvedLocation, VolumeFacts, resolve};
use crate::volume_registry::{app_path_routes_over_its_parent, get_volume_manager};
use cmdr_agent_tools::place::to_store_path;

/// The id a search-results pane gives its rows' volume. Its rows are real files on
/// whatever drive holds them, so the card places the bare path instead (the
/// frontend's `volumeKindOf`, `pane/volume/volume-capabilities.ts`).
pub(crate) const SEARCH_RESULTS_VOLUME: &str = "search-results";

/// How long a volume has to describe one item before the card says it stopped
/// answering. A healthy share's metadata call answers in milliseconds; a dead one
/// would hold it for minutes.
pub(crate) const VOLUME_BUDGET: Duration = Duration::from_secs(2);

/// How the card reaches an item, and so which rows it can have. One row of the
/// table in [`caps_for`] per way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way {
    /// A live local disk: the OS's own files, xattrs, and frameworks answer.
    Local,
    /// A share the OS mounted (Finder's SMB, an NFS or WebDAV mount): its
    /// volume's own metadata and xattr calls, and the index.
    OsMountedShare,
    /// A server Cmdr dials itself (SMB, SFTP, WebDAV, S3, NFS): its volume's
    /// metadata, and the index.
    Server,
    /// A phone (MTP, ADB): the name, size, and dates.
    Device,
    /// An entry inside an archive: the archive's listing, and the archive's own
    /// download record.
    Archive,
    /// A snapshot from a repo's history (`.git/commits/…`): the portal's
    /// metadata, and which part of the history the path names.
    GitHistory,
    /// Anything else a route serves (a backup snapshot): its metadata.
    Snapshot,
    /// A volume that isn't connected: nothing to ask.
    Offline,
}

/// How an item on a volume of `kind` is reached. `os_visible`: the volume's paths
/// are the OS's own (`Volume::paths_are_os_visible`), which is what tells a share
/// macOS mounted from one Cmdr dials.
pub(crate) fn reach(kind: VolumeKind, live: bool, os_visible: bool) -> Way {
    if !live {
        return Way::Offline;
    }
    match kind {
        VolumeKind::Local => Way::Local,
        VolumeKind::Smb | VolumeKind::Network if os_visible => Way::OsMountedShare,
        VolumeKind::Smb | VolumeKind::Sftp | VolumeKind::Webdav | VolumeKind::S3 | VolumeKind::Network => Way::Server,
        VolumeKind::Mtp | VolumeKind::Adb | VolumeKind::Virtual => Way::Device,
    }
}

/// The way a route's view reaches into a file or repo.
fn view_of(routed: RoutedKind) -> Way {
    match routed {
        RoutedKind::Archive | RoutedKind::ArchiveInSnapshot | RoutedKind::NestedArchive => Way::Archive,
        RoutedKind::GitPortal => Way::GitHistory,
        RoutedKind::Restic => Way::Snapshot,
    }
}

/// What the card can ask by `way`: the table every non-local plan reads.
/// `index_covers`: a live drive index holds the volume. `xattrs`: the volume
/// stores extended attributes (`Volume::supports_xattrs`).
pub(crate) fn caps_for(way: Way, name: ItemText, index_covers: bool, xattrs: bool) -> VolumeCaps {
    let none = VolumeCaps::identity_only(name.clone());
    match way {
        Way::Local => VolumeCaps::everything(name),
        // No Spotlight, code signature, or byte read: each would be a slow read over
        // the network, and Spotlight doesn't index a share.
        Way::OsMountedShare => VolumeCaps {
            download_record: xattrs,
            index: index_covers,
            ..none
        },
        Way::Server => VolumeCaps {
            index: index_covers,
            ..none
        },
        // An entry's download row always names its archive.
        Way::Archive => VolumeCaps {
            download_record: true,
            ..none
        },
        Way::Device | Way::GitHistory | Way::Snapshot | Way::Offline => none,
    }
}

/// Who started what the card answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Started {
    /// A person: the card itself, or the agent on a turn the user started.
    ByPerson,
    /// Cmdr on its own (a wake, a follow-up): ❌ nothing asks a network or device
    /// volume, since a background `stat` can wake a sleeping NAS nobody asked
    /// about. Those rows answer `RefusedInBackground`; the databases still answer.
    ByCmdr,
}

/// A card ready to gather, and where its item is.
pub(crate) struct Placed {
    pub(crate) gathered: Gathered,
    /// The resolver's place for the item (tilde expanded, rebased).
    pub(crate) location: Location,
    pub(crate) asking: Asking,
    /// How far the sensitive gate may follow the path before a model reads the card.
    pub(crate) gate_reach: GateReach,
}

/// Whether the card asks the item's volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Asking {
    /// As every card does: through its own calls, under its budgets.
    TheVolume,
    /// Not at all: Cmdr started this and the volume isn't a local disk, so every
    /// row that would ask it answers `RefusedInBackground`.
    RefusedInBackground,
}

/// Why there's no card: the card's reason, and the same miss in a tool's words.
#[derive(Debug)]
pub(crate) struct NoCard {
    pub(crate) why: AboutUnavailable,
    pub(crate) miss: Box<LocationMissResult>,
}

impl NoCard {
    fn unplaced(miss: LocationMiss) -> Self {
        let why = match &miss {
            LocationMiss::UnknownVolume { .. } => AboutUnavailable::UnknownVolume,
            LocationMiss::PathOutsideVolume { .. } => AboutUnavailable::PathOutsideVolume,
            LocationMiss::NoVolumeAtPath { .. } => AboutUnavailable::NoVolumeAtPath,
        };
        Self {
            why,
            miss: Box::new(miss.into()),
        }
    }

    fn not_connected(facts: &VolumeFacts, resolved: &ResolvedLocation) -> Self {
        Self {
            why: AboutUnavailable::NoVolumeAtPath,
            miss: Box::new(volume_not_connected(facts, resolved)),
        }
    }

    /// The item couldn't be described where the resolver placed it.
    fn on(location: &Location, why: AboutUnavailable) -> Self {
        let (token, detail) = match why {
            AboutUnavailable::NotFound => (
                MissToken::NotFound,
                "Nothing is at this path. Check the name with list_dir.",
            ),
            AboutUnavailable::PermissionDenied => (
                MissToken::PermissionDenied,
                "The folder's permissions refuse Cmdr a look at this item. Tell the user.",
            ),
            // An I/O error that isn't permissions leaves a model the same next
            // move as a drive that didn't answer.
            AboutUnavailable::Unreachable | AboutUnavailable::Unreadable => (
                MissToken::Unreachable,
                "The drive didn't describe this item. Tell the user Cmdr couldn't read it just now.",
            ),
            AboutUnavailable::UnknownVolume
            | AboutUnavailable::PathOutsideVolume
            | AboutUnavailable::NoVolumeAtPath => (
                MissToken::NoVolumeAtPath,
                "Nothing is mounted at this path right now. Call list_volumes to see what's connected.",
            ),
        };
        Self {
            why,
            miss: Box::new(LocationMissResult::on(location, token, detail.to_string())),
        }
    }
}

/// Resolves `request` and decides the card's plan and jobs.
pub(crate) async fn gather_for(
    request: &AboutRequest,
    started: Started,
    gathered_for: GatheredFor,
) -> Result<Placed, NoCard> {
    let facts = crate::location::facts::now().await;
    let input = LocationInput {
        // A search result is a real file: place its bare path.
        volume_id: request
            .volume_id
            .clone()
            .filter(|id| id.as_str() != SEARCH_RESULTS_VOLUME),
        path: request.path.clone(),
    };
    let resolved = resolve(&facts, &input).map_err(NoCard::unplaced)?;
    let location = resolved.location.clone();
    let path = location.path.clone();
    // The item as an app path on whatever volume holds it, read once here: every call
    // through a volume takes it. Text that names no place (relative, a `..`) has no item.
    let Ok(item) = crate::app_text::parse_on_volume(&path) else {
        return Err(NoCard::on(&location, AboutUnavailable::NotFound));
    };
    let drive = get_volume_manager().get(&location.volume_id);
    let os_visible = drive.as_ref().is_some_and(|volume| volume.paths_are_os_visible());
    let drive_way = reach(resolved.kind, resolved.live && drive.is_some(), os_visible);
    let Some(drive) = drive.filter(|_| drive_way != Way::Offline) else {
        return Err(NoCard::not_connected(&facts, &resolved));
    };
    let runtime = tokio::runtime::Handle::current();
    let asked_drive = Asked {
        volume: Arc::clone(&drive),
        stuck_id: location.volume_id.clone(),
        runtime,
    };
    // The gate follows links only from a local disk, and ❌ never into a mount that
    // isn't one (`place`): a share's own path answers names only, so a dead share
    // strands no thread, and a share the card already silenced is asked nothing.
    let placed = |gathered: Gathered, asking: Asking| Placed {
        gathered,
        location: location.clone(),
        asking,
        gate_reach: match (asking, drive_way) {
            (Asking::TheVolume, Way::Local) => GateReach::FollowLocalLinks,
            _ => GateReach::NamesOnly,
        },
    };

    let through = |way: Way, is_directory: bool, asked: Asked, drive: Option<Drive<'_>>| {
        through_gathered(way, is_directory, &resolved, &item, asked, drive, gathered_for)
    };

    // Before the route's confirm, which reads the drive.
    if started == Started::ByCmdr && drive_way != Way::Local {
        let is_directory = is_directory(request, &resolved).await;
        let gathered = through(drive_way, is_directory, asked_drive, None)
            .answered_without_the_volume(UnknownWhy::RefusedInBackground);
        return Ok(placed(gathered, Asking::RefusedInBackground));
    }
    // A local path whose parents link into a share, or that is itself a link into one:
    // reading it would reach the share, so a card Cmdr started asks it nothing, the
    // same as a share's own path.
    if started == Started::ByCmdr && drive_way == Way::Local && reaches_a_share_off_the_executor(&path).await {
        log::debug!(target: "about", "a background card's path links into a share; not asking it");
        let is_directory = is_directory(request, &resolved).await;
        let gathered = through(Way::OsMountedShare, is_directory, asked_drive, None)
            .answered_without_the_volume(UnknownWhy::RefusedInBackground);
        return Ok(placed(gathered, Asking::RefusedInBackground));
    }

    // A path into an archive or git's history is a route's view, whatever drive
    // holds it. The lexical gate costs nothing; the route confirms on the pool. Text that's no
    // app path routes nowhere.
    if crate::app_text::parse(&path).is_ok_and(|path| app_path_routes_over_its_parent(&path)) {
        match routed_on_pool(&asked_drive, &item).await {
            Routed::View {
                routed,
                volume,
                archive_on_local_disk,
            } => {
                let view = Asked {
                    volume,
                    ..asked_drive.clone()
                };
                let is_directory = is_directory(request, &resolved).await;
                let gathered = through(
                    view_of(routed),
                    is_directory,
                    view,
                    Some(Drive {
                        way: drive_way,
                        asked: &asked_drive,
                        archive_on_local_disk,
                    }),
                );
                // A backup's repository can live on a server.
                if started == Started::ByCmdr && reads_a_backup(routed) {
                    let gathered = gathered.answered_without_the_volume(UnknownWhy::RefusedInBackground);
                    return Ok(placed(gathered, Asking::RefusedInBackground));
                }
                return Ok(placed(gathered, Asking::TheVolume));
            }
            Routed::Passthrough => {}
            Routed::NoAnswer if drive_way == Way::Local => {
                return Err(NoCard::on(&location, AboutUnavailable::Unreachable));
            }
            Routed::NoAnswer => {
                let is_directory = is_directory(request, &resolved).await;
                let gathered = through(drive_way, is_directory, asked_drive.clone(), None).silenced();
                return Ok(placed(gathered, Asking::TheVolume));
            }
        }
    }

    let actions = action_caps(drive_way, drive.as_ref(), &path, home_folder().as_deref());
    let gathered = match drive_way {
        Way::Local => local_card(&resolved, path, gathered_for)
            .await
            .map_err(|why| NoCard::on(&location, why))?,
        _ => {
            let is_directory = is_directory(request, &resolved).await;
            through(drive_way, is_directory, asked_drive, None)
        }
    };
    // A volume already known not to answer gets no actions: a reveal or a delete
    // dialog there would wait as long as it does.
    let silent = gathered
        .plan
        .volume_note
        .as_ref()
        .is_some_and(|note| note.limit == VolumeLimit::Unreachable);
    let actions = if silent { ActionCaps::none() } else { actions };
    Ok(placed(Gathered { actions, ..gathered }, Asking::TheVolume))
}

/// Whether a route's view reads a backup repository, which may sit on a server.
fn reads_a_backup(routed: RoutedKind) -> bool {
    match routed {
        RoutedKind::Restic | RoutedKind::ArchiveInSnapshot => true,
        RoutedKind::Archive | RoutedKind::NestedArchive | RoutedKind::GitPortal => false,
    }
}

/// Whether an item reached through its volume is a folder, for the plan that goes
/// out before the volume answers: the pane's word when a pane asked, else the
/// drive index's (a folder it holds has stats), from its database only. Unknown
/// to both reads as a file.
async fn is_directory(request: &AboutRequest, resolved: &ResolvedLocation) -> bool {
    if let Some(is_directory) = request.is_directory {
        return is_directory;
    }
    let index_id = resolved.index.volume_id.clone();
    let path = resolved.location.path.clone();
    tokio::task::spawn_blocking(move || {
        crate::index_host::index()
            .dir_stats(&index_id, &path)
            .is_ok_and(|stats| stats.is_some())
    })
    .await
    .unwrap_or(false)
}

/// The person's home folder, which names the Library places the owner row and
/// the app-folder action read. A dev or E2E build may point it at a fixture home
/// (`test_mode::about_fixture_home`), so the QA fixture folder's fake `Library`
/// reads like a real one ❌ without a write into the real one.
fn home_folder() -> Option<String> {
    crate::test_mode::about_fixture_home()
        .or_else(dirs::home_dir)
        .map(|home| home.to_string_lossy().into_owned())
}

/// What the footer's actions can do on an item reached `way`, on `volume`.
///
/// - Show in the file manager: only where the OS sees the path itself (a local
///   disk, a share the OS mounted).
/// - Remove: only on a volume that takes writes; to the Trash where it keeps
///   one, else for good. Both go through the delete dialog, which asks first.
/// - ❌ Neither for a view (an archive's entry, git's history, a backup
///   snapshot) or a volume that isn't there.
/// - The app-data folder: only on a local disk, from the path alone.
pub(crate) fn action_caps(way: Way, volume: &dyn Volume, path: &str, home: Option<&str>) -> ActionCaps {
    let removal = || {
        volume.is_writable().then(|| {
            if volume.has_trash() {
                RemoveBy::Trash
            } else {
                RemoveBy::Delete
            }
        })
    };
    match way {
        Way::Local => ActionCaps {
            file_manager: true,
            removal: removal(),
            app_folder: home.and_then(|home| OwnerQuestion::app_folder_above(path, home)),
            ask_cmdr: false,
        },
        Way::OsMountedShare => ActionCaps {
            file_manager: true,
            removal: removal(),
            app_folder: None,
            ask_cmdr: false,
        },
        Way::Server | Way::Device => ActionCaps {
            removal: removal(),
            ..ActionCaps::none()
        },
        Way::Archive | Way::GitHistory | Way::Snapshot | Way::Offline => ActionCaps::none(),
    }
}

async fn local_card(
    resolved: &ResolvedLocation,
    path: String,
    gathered_for: GatheredFor,
) -> Result<Gathered, AboutUnavailable> {
    let home = home_folder();
    let probed = probe_on_pool(path.clone(), home.clone()).await?;
    let sources = Sources {
        history: History::of_the_app(&resolved.location.volume_id),
        index: Some(index_place(resolved, &path)),
        image: image_place(resolved, &path),
        owner: probed.owner.clone(),
        home,
        apps: AppSource::of_the_os(),
        os: OsReads::of_the_os(),
        gathered_for,
    };
    Ok(local_gathered(
        &path,
        probed,
        ItemText::new(&resolved.name),
        platform::os_caps(),
        sources,
    ))
}

fn index_place(resolved: &ResolvedLocation, path: &str) -> IndexPlace {
    IndexPlace {
        index_id: resolved.index.volume_id.clone(),
        path: path.to_string(),
        importance: to_store_path(path, &resolved.root)
            .map(|store_path| (resolved.location.volume_id.clone(), store_path)),
        data_dir: crate::config::standalone_app_data_dir(),
    }
}

/// Where a picture's image index row may be. `None` without a data dir (a
/// sandboxed test runner).
fn image_place(resolved: &ResolvedLocation, path: &str) -> Option<ImagePlace> {
    Some(ImagePlace::new(
        crate::config::standalone_app_data_dir()?,
        &resolved.location.volume_id,
        &resolved.index.volume_id,
        path,
    ))
}

/// What the route answered for a path its lexical gate let through.
enum Routed {
    /// A view serves it. `archive_on_local_disk`: an archive's own file sits on a
    /// local disk (decided on the pool: the walk `lstat`s its local ancestors).
    View {
        routed: RoutedKind,
        volume: Arc<dyn Volume>,
        archive_on_local_disk: bool,
    },
    /// No route took it: the drive serves it.
    Passthrough,
    /// The route's confirm didn't answer in time (it reads the drive).
    NoAnswer,
}

/// Asks the volume manager which volume serves `path`, on the about pool: a
/// route's confirm can stat the drive, and on a share that stopped answering that
/// waits as long as the share does.
async fn routed_on_pool(drive: &Asked, item: &AppPath) -> Routed {
    let (answer, waiting) = tokio::sync::oneshot::channel();
    let runtime = drive.runtime.clone();
    let volume_id = drive.stuck_id.clone();
    let item = item.to_owned();
    super::pool::submit(Box::new(move || {
        crate::file_system::framework_pool::note_activity("resolve the route", "probe");
        let resolved = runtime.block_on(get_volume_manager().resolve(&volume_id, &item));
        let routed = match (resolved.routed, resolved.volume) {
            (Some(routed), Some(volume)) => Routed::View {
                routed,
                volume,
                archive_on_local_disk: super::place::its_archive_sits_on_a_local_disk(&item.wire()),
            },
            _ => Routed::Passthrough,
        };
        let _ = answer.send(routed);
    }));
    match tokio::time::timeout(PROBE_BUDGET, waiting).await {
        Ok(Ok(routed)) => routed,
        Ok(Err(_)) | Err(_) => Routed::NoAnswer,
    }
}

/// [`super::place::reaches_a_share`] on a blocking thread, at most [`PROBE_BUDGET`]:
/// past it (a local disk that stopped answering) the path reads as unproven, so yes.
async fn reaches_a_share_off_the_executor(path: &str) -> bool {
    let owned = path.to_string();
    let walk = tokio::task::spawn_blocking(move || super::place::reaches_a_share(&owned));
    !matches!(tokio::time::timeout(PROBE_BUDGET, walk).await, Ok(Ok(false)))
}

/// Runs the probe on the about pool and waits for it at most [`PROBE_BUDGET`].
async fn probe_on_pool(path: String, home: Option<String>) -> Result<Probe, AboutUnavailable> {
    let (answer, waiting) = tokio::sync::oneshot::channel();
    super::pool::submit(Box::new(move || {
        crate::file_system::framework_pool::note_activity("lstat", "probe");
        let _ = answer.send(probe(&path, home.as_deref()));
    }));
    match tokio::time::timeout(PROBE_BUDGET, waiting).await {
        Ok(Ok(probed)) => probed,
        // The pool dropped the job (it can't, but a lost answer is no answer).
        Ok(Err(_)) => Err(AboutUnavailable::Unreadable),
        Err(_) => Err(AboutUnavailable::Unreachable),
    }
}

/// The plan and jobs for an item the probe looked at.
///
/// An item whose mount isn't a local disk after all (a symlink in its parent
/// chain leads to a share) answers identity only: nothing reads its bytes,
/// xattrs, or frameworks from here.
///
/// `sources` says where the stores are. One that isn't there (the operation log
/// didn't open, the index has no place for the path) leaves its row out of the
/// plan: a row with no job would never settle.
pub(crate) fn local_gathered(
    path: &str,
    probed: Probe,
    volume_name: ItemText,
    os: OsCaps,
    sources: Sources,
) -> Gathered {
    let caps = if probed.on_local_disk {
        VolumeCaps::everything(volume_name)
    } else {
        VolumeCaps::identity_only(volume_name)
    };
    let mut plan = plan(PlanInput {
        target: probed.target,
        extension: probed.extension.as_deref(),
        is_executable: probed.is_executable,
        contents_local: probed.contents_local,
        caps: &caps,
        os: &os,
        owner: &sources.owner,
        in_a_repo: probed.repo.is_some(),
        git_snapshot: false,
        image_format: image_format(probed.extension.as_deref()),
    });
    plan.retain_kinds(|kind| {
        GATHERED.contains(&kind)
            && match kind {
                FactKind::CmdrOperation => sources.history.is_some(),
                FactKind::RecursiveSize | FactKind::FolderDigest => sources.index.is_some(),
                FactKind::AppData => sources.index.is_some() && sources.home.is_some(),
                FactKind::Importance => sources.index.as_ref().is_some_and(IndexPlace::scores),
                FactKind::ImageContents => sources.image.is_some(),
                _ => true,
            }
    });
    let sub_jobs = SubJobs::default();
    let mut later = Vec::new();
    let jobs = if probed.on_local_disk {
        local_jobs(&plan, path, &probed, &sources, &sub_jobs)
    } else {
        // Reached through a link into a share: nothing reads its bytes, so its Kind
        // row (planned only when the name claims one) is that claim, at once.
        if plan.has(FactKind::RealType) {
            later.push(AboutFact::RealType(cmdr_about::sniff::RealType::by_name(
                probed.extension.as_deref(),
                UnknownWhy::VolumeCantTell,
            )));
        }
        Vec::new()
    };
    let mut ready = vec![AboutFact::Identity(probed.identity)];
    ready.append(&mut later);
    let item = ItemReach {
        node: probed.node,
        bytes_readable: probed.on_local_disk && probed.contents_local && probed.target == AboutTarget::File,
    };
    Gathered {
        plan,
        ready,
        jobs,
        reach: Watch::EachRow,
        actions: ActionCaps::none(),
        item,
        sub_jobs,
    }
}

/// Whether the image index enriches this format, from the index's own list, so
/// the "What it shows" row covers exactly what the index can hold (camera RAWs
/// included).
fn image_format(extension: Option<&str>) -> bool {
    extension.is_some_and(cmdr_index::media_index::predicate::MediaKind::enriches_extension)
}

/// What the item is, from what the pane listed: the plan of an item reached
/// through its volume goes out before the volume answers anything.
pub(crate) fn hinted_target(name: &str, is_directory: bool) -> AboutTarget {
    if !is_directory {
        AboutTarget::File
    } else if !is_listed_package(name) {
        AboutTarget::Folder
    } else if name.to_ascii_lowercase().ends_with(".app") {
        AboutTarget::AppBundle
    } else {
        AboutTarget::Package
    }
}

/// For a view, the drive under it: how it's reached and asked (an archive's own
/// download record lives there).
#[derive(Clone, Copy)]
pub(crate) struct Drive<'a> {
    pub(crate) way: Way,
    pub(crate) asked: &'a Asked,
    /// The archive's own file sits on a local disk, decided where blocking is fine.
    pub(crate) archive_on_local_disk: bool,
}

/// The plan and jobs for an item reached `way`, through `asked`'s own calls.
/// `is_directory`: what the pane (or the index) says the item is.
pub(crate) fn through_gathered(
    way: Way,
    is_directory: bool,
    resolved: &ResolvedLocation,
    item: &AppPath,
    asked: Asked,
    drive: Option<Drive<'_>>,
    gathered_for: GatheredFor,
) -> Gathered {
    let path = resolved.location.path.clone();
    let name = item
        .file_name()
        .map_or_else(|| path.clone(), |name| name.wire().into_owned());
    let index_covers = resolved.index.live && matches!(way, Way::OsMountedShare | Way::Server);
    // The image index covers a local disk and an SMB share the person opted in
    // (`media_index`); a share's picture reads its database, never the share.
    let images = resolved.kind == VolumeKind::Smb && matches!(way, Way::OsMountedShare | Way::Server);
    let download = match way {
        Way::OsMountedShare if asked.volume.supports_xattrs() => Some(DownloadFrom::Volume),
        Way::Archive => archive_download(item, drive),
        _ => None,
    };
    let through = Through {
        asked: asked.clone(),
        path: item.to_owned(),
        download,
        index: index_covers.then(|| index_place(resolved, &path)),
        image: images.then(|| image_place(resolved, &path)).flatten(),
        snapshot: (way == Way::GitHistory).then(|| through::snapshot_of(item)).flatten(),
        gathered_for,
    };
    let caps = VolumeCaps {
        image_index: through.image.is_some(),
        ..caps_for(
            way,
            ItemText::new(&resolved.name),
            index_covers,
            asked.volume.supports_xattrs(),
        )
    };
    through_plan(way, &name, is_directory, &caps, through)
}

/// [`through_gathered`] past resolving: the plan from the hint, then a job per
/// row it keeps. Apart so a test can hand it any volume.
pub(crate) fn through_plan(way: Way, name: &str, is_directory: bool, caps: &VolumeCaps, through: Through) -> Gathered {
    let target = if way == Way::Archive {
        AboutTarget::ArchiveEntry
    } else {
        hinted_target(name, is_directory)
    };
    let extension = (target != AboutTarget::Folder)
        .then(|| through.path.extension().map(|extension| extension.wire().into_owned()))
        .flatten();
    let mut plan = plan(PlanInput {
        target,
        extension: extension.as_deref(),
        is_executable: false,
        contents_local: false,
        caps,
        os: &platform::os_caps(),
        // Nothing reads the OS's owner records or a repo's status through a volume.
        owner: &OwnerQuestion::Nothing,
        in_a_repo: false,
        git_snapshot: through.snapshot.is_some(),
        image_format: image_format(extension.as_deref()),
    });
    plan.retain_kinds(|kind| GATHERED.contains(&kind) && through::answers(&through, kind));
    let is_view = matches!(way, Way::Archive | Way::GitHistory | Way::Snapshot);
    let volume_answers = !STUCK.is_full(&through.asked.stuck_id);
    let sub_jobs = SubJobs::default();
    let jobs = through::jobs(&plan, &through, volume_answers, &sub_jobs);
    let mut gathered = Gathered {
        sub_jobs,
        plan,
        ready: Vec::new(),
        jobs,
        // A view's rows read one file or repo on the drive: one that's slow is
        // slow by itself. A volume's identity is its health check.
        reach: if is_view { Watch::EachRow } else { Watch::TheVolume },
        actions: ActionCaps::none(),
        item: ItemReach::default(),
    };
    if !volume_answers {
        log::debug!(target: "about", "the item's volume is still holding earlier calls; not asking it again");
        gathered = gathered.silenced();
    }
    gathered
}

impl Gathered {
    /// The card for a volume already known not to answer: every row that would
    /// ask it lands `VolumeStoppedAnswering` at once and the note says so; rows
    /// the index answers still run.
    pub(crate) fn silenced(self) -> Self {
        let mut gathered = self.answered_without_the_volume(UnknownWhy::VolumeStoppedAnswering);
        if let Some(note) = &mut gathered.plan.volume_note {
            note.limit = VolumeLimit::Unreachable;
        }
        gathered
    }

    /// Every row that would ask the volume lands `why` at once, ❌ with no call to
    /// it; the rows the index answers still run.
    pub(crate) fn answered_without_the_volume(mut self, why: UnknownWhy) -> Self {
        let unasked: Vec<FactKind> = self
            .plan
            .kinds()
            .into_iter()
            .filter(|kind| through::asks_the_volume(*kind))
            .collect();
        self.jobs.retain(|(kind, _)| !unasked.contains(kind));
        self.ready = unasked.into_iter().map(|kind| AboutFact::unknown(kind, why)).collect();
        self
    }
}

/// An archive entry's download row: the archive's name, and where its own record
/// can be read. ❌ No filesystem call here (it runs on the executor): whether the
/// archive sits on a local disk came from the route's pool job.
fn archive_download(item: &AppPath, drive: Option<Drive<'_>>) -> Option<DownloadFrom> {
    let (archive_path, _inner) = cmdr_fs::archive_format::archive_boundary_candidate_at(item)?;
    let archive = ItemText::new(&archive_path.file_name()?.wire());
    let record = match drive {
        // A symlink in its parents into a share isn't local. The record is the archive
        // file's own xattrs, read where the OS keeps them.
        Some(Drive {
            way: Way::Local,
            archive_on_local_disk: true,
            ..
        }) => match archive_path.to_native_plain().or_else(|_| archive_path.to_native()) {
            Ok(archive_path) => ArchiveRecord::Local { archive_path },
            Err(_) => ArchiveRecord::None,
        },
        Some(Drive {
            way: Way::OsMountedShare,
            asked,
            ..
        }) if asked.volume.supports_xattrs() => ArchiveRecord::Volume {
            volume: asked.clone(),
            archive_path,
        },
        _ => ArchiveRecord::None,
    };
    Some(DownloadFrom::Archive { archive, record })
}

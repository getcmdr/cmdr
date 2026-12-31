//! Finder tags on a volume: the I/O half of `tags.rs`, routed through `Volume`'s xattr
//! methods, so a direct SMB share reads over smb2 and never needs its macOS mount.
//!
//! Every network-bound wait here is bounded from outside the work
//! (`cmdr_fs::deadline`): a reply can give up while the read or write lands behind it,
//! and it's the work that patches the listing. Flow and decisions:
//! `crates/cmdr-file-tools/DETAILS.md` § "Finder tags".
//!
//! macOS only; `tags_io_off_macos.rs` stands in under this name elsewhere.

use super::from_app::{TagsToggled, from_app};
use super::tags_journal::TagWrite;
pub use super::tags_journal::TagWrites;

/// The tag names the tag editor suggests: every tag a pane showed or a write left, plus
/// Finder's own list, read-only.
#[path = "known_tags.rs"]
pub(crate) mod known_tags;
use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_operation_log::OpJournal;
use cmdr_operation_log::types::Initiator;

use super::tags::{
    TAGS_XATTR, TagReadError, TagSkip, TagToggleOutcome, encode_tags_plist, parse_tags_plist, parse_tags_plist_strict,
    system_color_name, toggled_tags,
};
use cmdr_fs::entry::TagRef;
use cmdr_fs::log_error::LogError;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cmdr_fs::deadline::{BlockingBudget, TimedOut, io_budget, timeout_detached_typed};
use cmdr_fs::volume::{Volume, VolumeError, VolumeId, XattrReadMode};
use cmdr_listing::{ListingId, Listings, RowFacts};
use cmdr_volumes::VolumeManager;
use std::time::Duration;

/// What a tag write does to the files' color tags: the pane `tag_in_pane` tool's three actions, which the
/// agent tools' `Tags` seam (`host_wiring/tools/tags/`) writes through too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagVerb {
    /// Make the color tags exactly the colors given (colorless tags stay).
    Set,
    /// Flip each color across the files, by Finder's all-have rule.
    Toggle,
    /// Remove every tag.
    Clear,
}

/// Local-disk tier of the read wait; `io_budget` lifts it on a live session.
pub(crate) const READ_TIMEOUT: Duration = Duration::from_secs(2);
/// The 5 s "write" tier per `commands/CLAUDE.md`, lifted the same way.
pub(crate) const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the right-click menu's tag read holds a worker. The menu shows its circles
/// whenever this answers, so it bounds the worker, not the menu.
const MENU_READ_TIMEOUT: Duration = Duration::from_secs(2);

/// Every tag read in flight, from every caller: the visible range, the sweep's 500-path
/// chunks, and the watcher's re-reads. A chunk that outruns its IPC wait keeps its place
/// here, so a slow share slows the sweep down and can't pile up behind it.
static TAG_READS: BlockingBudget = BlockingBudget::new(4);

/// The volume that stores tags for the rows in one folder: the drive itself. An archive's
/// insides, the `.git` portal, and a restic view hold none, and neither does a backend
/// without xattrs.
///
/// Asked about the row's PARENT because a row can be a boundary itself: `photos.zip` is a
/// file on the drive, and resolving it directly routes to the archive inside it. `resolve`,
/// ❌ never a bare `get`, so a path that crosses one of those boundaries can't reach the
/// drive under a path that doesn't exist there.
///
/// With no pane to ask (`volume_id` is `None` or isn't a real volume: a search hit), the
/// registered volume with the longest root over the path answers.
///
/// Answers the volume's registered id beside it, which a tag write journals so its undo
/// finds the same volume (a passthrough resolve is the volume registered under
/// `volume_id`).
///
/// `app` is the row's app path, which the route and the root match read.
async fn tag_store_for(manager: &VolumeManager, volume_id: Option<&VolumeId>, app: &AppPath) -> Option<TagStore> {
    if let Some(volume_id) = volume_id {
        let resolved = manager.resolve(volume_id, app.parent().unwrap_or(app)).await;
        if resolved.is_routed() || resolved.unconfirmed.is_some() {
            return None;
        }
        if let Some(volume) = resolved.volume {
            return volume.supports_xattrs().then(|| (volume_id.clone(), volume));
        }
    }
    manager
        .list_volumes_with_handles()
        .into_iter()
        .filter(|(_, volume)| app.starts_with(volume.root()))
        .max_by_key(|(_, volume)| volume.root().names().count())
        .filter(|(_, volume)| volume.supports_xattrs())
}

/// A volume that stores tags, with the id it's registered under.
type TagStore = (VolumeId, Arc<dyn Volume>);

/// One volume's share of a batch of paths.
struct VolumeGroup {
    volume_id: VolumeId,
    volume: Arc<dyn Volume>,
    paths: Vec<String>,
    /// Each of `paths` in its app spelling, made once here and handed to every volume call.
    apps: Vec<AppPathBuf>,
}

/// `paths` by the volume that stores their tags, and the ones nothing stores tags for.
/// Each folder resolves once, so a 500-path chunk costs one route.
///
/// Each path is row text (the IPC commands', the menu's, and the agent tool's), read once
/// here as the app path it spells (`app_text::parse_on_volume`), ❌ never through a
/// `std::path` value, which would hand a live escape to the volume as literal text. Text
/// that's no app path (relative, a `..` name) names no row, so nothing stores tags for it.
async fn group_by_store(
    volumes: &VolumeManager,
    volume_id: Option<&VolumeId>,
    paths: Vec<String>,
) -> (Vec<VolumeGroup>, Vec<String>) {
    let mut by_parent: HashMap<Option<AppPathBuf>, Option<TagStore>> = HashMap::new();
    let mut groups: Vec<VolumeGroup> = Vec::new();
    let mut nowhere = Vec::new();
    for path in paths {
        let Ok(app) = cmdr_fs::app_path::app_text::parse_on_volume(&path) else {
            nowhere.push(path);
            continue;
        };
        let parent = app.parent().map(AppPath::to_owned);
        let store = match by_parent.get(&parent) {
            Some(store) => store.clone(),
            None => {
                let store = tag_store_for(volumes, volume_id, &app).await;
                by_parent.insert(parent, store.clone());
                store
            }
        };
        match store {
            None => nowhere.push(path),
            Some((volume_id, volume)) => match groups.iter_mut().find(|group| Arc::ptr_eq(&group.volume, &volume)) {
                Some(group) => {
                    group.paths.push(path);
                    group.apps.push(app);
                }
                None => groups.push(VolumeGroup {
                    volume_id,
                    volume,
                    paths: vec![path],
                    apps: vec![app],
                }),
            },
        }
    }
    (groups, nowhere)
}

/// The volume a listing reads through, `None` for a listing that's gone.
pub(crate) fn volume_of_listing(listings: &Listings, listing_id: &ListingId) -> Option<VolumeId> {
    let location = listings.location(listing_id);
    location.map(|(volume_id, _)| volume_id)
}

/// How long a reply waits on `volume_id`: the local tier, or the live-session floor.
pub(crate) fn wait_on(volumes: &VolumeManager, volume_id: Option<&VolumeId>, local: Duration) -> Duration {
    let state = volume_id
        .and_then(|id| volumes.get(id))
        .and_then(|volume| volume.connection_state());
    io_budget(state, local)
}

/// Reads tags as a pane shows them: `(path, tags)` for every path the store answered.
///
/// ❌ A failed read leaves its path OUT rather than reading as "no tags": the listing
/// replaces unconditionally, so a dropped connection would blank every dot in the pane.
/// A value that doesn't decode does show as none: there's nothing to display.
async fn read_on_group(group: &VolumeGroup, mode: XattrReadMode) -> Vec<(String, Vec<TagRef>)> {
    let answers = group.volume.read_xattr_many(&group.apps, TAGS_XATTR, mode).await;
    let rows: Vec<(String, Vec<TagRef>)> = group
        .paths
        .iter()
        .zip(answers)
        .filter_map(|(path, answer)| match answer {
            Ok(Some(bytes)) => Some((path.clone(), parse_tags_plist(&bytes))),
            Ok(None) => Some((path.clone(), Vec::new())),
            Err(e) => {
                log::debug!(
                    target: "tags",
                    "couldn't read the tags on {path:?}: {e:?}",
                    path = cmdr_fs::log_private::LogPrivate::path(path),
                    e = LogError(&e),
                );
                None
            }
        })
        .collect();
    // Every tag a pane shows becomes a suggestion in the tag editor.
    known_tags::note_rows(&rows);
    rows
}

/// Tags as rows show them. `mode` says what a file that's gone answers: none for a row a listing just
/// named, nothing for any other.
async fn read_for_display(
    volumes: &VolumeManager,
    volume_id: Option<&VolumeId>,
    paths: Vec<String>,
    mode: XattrReadMode,
) -> Vec<(String, Vec<TagRef>)> {
    let (groups, _nowhere) = group_by_store(volumes, volume_id, paths).await;
    let mut out = Vec::new();
    for group in &groups {
        out.extend(read_on_group(group, mode).await);
    }
    out
}

/// Reads tags off `paths` and patches them into `listing_ids`.
async fn read_and_apply(
    volumes: &'static VolumeManager,
    listings: &'static Listings,
    volume_id: Option<VolumeId>,
    paths: Vec<String>,
    listing_ids: Vec<ListingId>,
) {
    let runtime = tokio::runtime::Handle::current();
    let budgeted = TAG_READS.run(move || {
        // On a blocking thread, holding the budget's permit until the read really ends:
        // that's what keeps a dead mount's stragglers counted.
        let updates = runtime.block_on(read_for_display(
            volumes,
            volume_id.as_ref(),
            paths,
            XattrReadMode::AssumePathsExist,
        ));
        if updates.is_empty() {
            return;
        }
        for listing_id in &listing_ids {
            listings.apply_row_facts(listing_id, RowFacts::Tags(updates.clone()));
        }
    });
    if let Err(e) = budgeted.await {
        log::warn!(target: "tags", "a tag read panicked: {e}");
    }
}

/// Whether `volume` stores Finder tags: a volume with extended attributes (a drive, an SMB share).
pub fn holds_tags(volume: &dyn Volume) -> bool {
    volume.supports_xattrs()
}

/// One chunk of a listing's tag sweep (or first-load hold): `(path, tags)` for every path
/// the store answered, read under ONE permit of the budget the visible-range read and the
/// watcher share, so a sweep never starves them (never all four permits for its whole
/// run). A path whose read failed is left out (`read_on_group`).
///
/// `mode` says what a file that's gone answers. A listing's sweep takes `AssumePathsExist` (none).
/// Rows nothing named just now (a search results pane's) take `Verified`: a gone file is left out,
/// ❌ never read as untagged.
pub async fn read_chunk(volume_id: &VolumeId, paths: Vec<String>, mode: XattrReadMode) -> Vec<(String, Vec<TagRef>)> {
    let volumes = (from_app().volumes)();
    let volume_id = volume_id.clone();
    let runtime = tokio::runtime::Handle::current();
    let budgeted = TAG_READS.run(move || runtime.block_on(read_for_display(volumes, Some(&volume_id), paths, mode)));
    match budgeted.await {
        Ok(updates) => updates,
        Err(e) => {
            log::warn!(target: "tags", "a tag read panicked: {e}");
            Vec::new()
        }
    }
}

/// The `enrich_tags` command: reads tags for `paths` and patches them into the listing.
/// The reply gives up after [`wait_on`]; the read runs on and still lands.
pub async fn enrich_listing(listing_id: ListingId, paths: Vec<String>) -> TimedOut<()> {
    let app = from_app();
    let (volumes, listings) = ((app.volumes)(), (app.listings)());
    let volume_id = volume_of_listing(listings, &listing_id);
    let wait = wait_on(volumes, volume_id.as_ref(), READ_TIMEOUT);
    let work = async move {
        read_and_apply(volumes, listings, volume_id, paths, vec![listing_id]).await;
        Ok::<(), ()>(())
    };
    let timed_out = timeout_detached_typed(wait, || (), |_| (), work).await.is_err();
    TimedOut { data: (), timed_out }
}

/// A watcher saw `paths` change on `volume_id` (`ListingHost::row_xattrs_may_have_changed`).
/// Reads them again for the panes showing `parent`, and costs nothing when none does.
///
/// Each path goes on as the text a row carries (`AppPath::to_text`, the exact inverse of the
/// door [`read_and_apply`] reads it back through), ❌ never a lossy spelling, which could name
/// a sibling.
pub fn refresh_rows(volume_id: &VolumeId, parent: &AppPath, paths: Vec<AppPathBuf>) {
    let app = from_app();
    // Before the listings are asked: a search results pane shows rows of no listing.
    (app.tags_may_have_changed)(paths.iter().map(|path| path.to_text().into_owned()).collect());
    // Only panes that want tags: no tag I/O otherwise.
    let listings = (app.listings)();
    let showing = listings.wanting_tags(listings.listings_for_path_on_volume(volume_id, parent));
    if showing.is_empty() {
        return;
    }
    let volume_id = volume_id.clone();
    // A batch names one file per event, and one stream write is several events.
    let paths: std::collections::BTreeSet<String> = paths.iter().map(|path| path.to_text().into_owned()).collect();
    let paths = paths.into_iter().collect();
    let work = read_and_apply((app.volumes)(), listings, Some(volume_id), paths, showing);
    (app.runtime)().spawn(work);
}

/// Which colors every one of `paths` carries, for the right-click menu's circles. Called
/// from a worker thread, so it blocks; a store that doesn't answer in time reads as none.
pub fn applied_colors_blocking(listing_id: Option<ListingId>, paths: Vec<String>) -> [bool; 8] {
    let app = from_app();
    let (volumes, listings) = ((app.volumes)(), (app.listings)());
    (app.runtime)().block_on(async move {
        let work = async move {
            let volume_id = listing_id.as_ref().and_then(|id| volume_of_listing(listings, id));
            let count = paths.len();
            let (groups, nowhere) = group_by_store(volumes, volume_id.as_ref(), paths).await;
            let mut per_path = vec![Vec::new(); nowhere.len()];
            for group in &groups {
                per_path.extend(
                    read_on_group(group, XattrReadMode::AssumePathsExist)
                        .await
                        .into_iter()
                        .map(|(_, tags)| tags),
                );
            }
            // A path that didn't answer holds none we know of, and "every path" says so.
            per_path.resize(count, Vec::new());
            Ok::<_, ()>(super::tags::applied_colors(&per_path))
        };
        timeout_detached_typed(MENU_READ_TIMEOUT, || (), |_| (), work)
            .await
            .unwrap_or([false; 8])
    })
}

/// Why a tag write didn't finish.
#[derive(Debug)]
pub enum TagWriteError {
    /// A tag color index other than the seven real ones.
    NotAColor(u8),
    /// The store refused a write. Earlier files keep their new tags.
    Refused {
        /// The file it was refused for.
        path: String,
        /// The store's own reason.
        reason: VolumeError,
    },
}

impl std::fmt::Display for TagWriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAColor(color) => write!(f, "tag color index must be 1..=7, got {color}"),
            Self::Refused { path, reason } => write!(
                f,
                "couldn't write the tags on {path:?}: {reason:?}",
                path = cmdr_fs::log_private::LogPrivate::path(path),
                reason = LogError(reason),
            ),
        }
    }
}

/// One file's tags as read for a write that merges into them.
pub struct CurrentTags {
    volume_id: VolumeId,
    volume: Arc<dyn Volume>,
    /// The file.
    pub path: String,
    /// `path` in its app spelling, what the write addresses.
    app: AppPathBuf,
    /// Its tags now.
    pub tags: Vec<TagRef>,
    /// The attribute as read, `None` for none: what a write journals as its before.
    raw: Option<Vec<u8>>,
}

/// Reads every file a merging write will touch. A file whose tags can't be read or fully
/// decoded goes in the skip list, never the keep list: writing it would replace tags
/// nobody saw (#541). So does one nothing stores tags for.
pub async fn read_for_merge(volume_id: Option<&VolumeId>, paths: Vec<String>) -> (Vec<CurrentTags>, Vec<TagSkip>) {
    let (groups, nowhere) = group_by_store((from_app().volumes)(), volume_id, paths).await;
    let mut current = Vec::new();
    let mut skipped: Vec<TagSkip> = nowhere
        .into_iter()
        .map(|path| TagSkip {
            path,
            reason: TagReadError::Unreadable(VolumeError::NotSupported),
        })
        .collect();
    for group in &groups {
        let answers = group
            .volume
            .read_xattr_many(&group.apps, TAGS_XATTR, XattrReadMode::Verified)
            .await;
        for ((path, app), answer) in group.paths.iter().cloned().zip(group.apps.iter().cloned()).zip(answers) {
            let (tags, raw) = match answer {
                Ok(Some(bytes)) => (parse_tags_plist_strict(&bytes), Some(bytes)),
                Ok(None) => (Ok(Vec::new()), None),
                Err(e) => (Err(TagReadError::from(e)), None),
            };
            match tags {
                Ok(tags) => current.push(CurrentTags {
                    volume_id: group.volume_id.clone(),
                    volume: group.volume.clone(),
                    path,
                    app,
                    tags,
                    raw,
                }),
                Err(reason) => skipped.push(TagSkip { path, reason }),
            }
        }
    }
    (current, skipped)
}

/// One file's tag write, decided and not made yet.
struct FileWrite {
    volume_id: VolumeId,
    volume: Arc<dyn Volume>,
    path: String,
    /// `path` in its app spelling, what the write addresses.
    app: AppPathBuf,
    /// The attribute as read, `None` for none.
    before: Option<Vec<u8>>,
    after: Vec<u8>,
}

impl FileWrite {
    fn refused(&self, reason: VolumeError) -> TagWriteError {
        refused(&self.path, reason)
    }
}

fn refused(path: &str, reason: VolumeError) -> TagWriteError {
    TagWriteError::Refused {
        path: path.to_string(),
        reason,
    }
}

/// The bytes `tags` are on disk, for the file at `path`.
fn encoded(tags: &[TagRef], path: &str) -> Result<Vec<u8>, TagWriteError> {
    encode_tags_plist(tags).map_err(|e| refused(path, VolumeError::from_io_at(&e, path)))
}

/// Writes each file's full tag set to its `_kMDItemUserTags`. An empty set writes an empty
/// plist array, which is what macOS itself does to clear them (verified on macOS 27.0.1,
/// `NSURLTagNamesKey` on APFS, 2026-10-31), and what a QNAP needs: it answers success to a
/// delete and keeps the attribute (`crates/cmdr-smb/DETAILS.md` § "Extended attributes").
///
/// Touches ONLY `_kMDItemUserTags`, never `com.apple.FinderInfo` (D11): that 32-byte blob
/// holds `kHasCustomIcon` plus type/creator codes, and modern Finder reads tags straight
/// from `_kMDItemUserTags`, so a custom folder icon survives a tag write. Each write is
/// atomic per attribute, so there's no partial-write window for a single file.
///
/// Every file goes into `written` with the value it holds BEFORE its write, a chunk at a time, so
/// the history can undo the ones that landed however this ends: a refusal, or a crash. On a
/// failure, earlier files keep their new tags.
async fn write_files(files: Vec<FileWrite>, written: &mut TagWrites) -> Result<(), TagWriteError> {
    let planned = files.len();
    for files in files.chunks(OpJournal::INTENDED_CHUNK) {
        let ahead = files
            .iter()
            .map(|file| TagWrite::new(&file.volume_id, &file.path, file.before.as_deref(), file.after.clone()))
            .collect();
        let mut chunk = written.intend(ahead, planned).await;
        let mut landed = 0;
        let mut outcome = Ok(());
        for (at, file) in files.iter().enumerate() {
            if let Err(reason) = file.volume.write_xattr(&file.app, TAGS_XATTR, &file.after).await {
                // The volume left, or was told to stop: the write may have landed all the same.
                if reason.transport_fault().is_some() || matches!(reason, VolumeError::Cancelled(_)) {
                    chunk.in_doubt(at);
                }
                outcome = Err(file.refused(reason));
                break;
            }
            chunk.wrote(at);
            landed += 1;
        }
        written.settle(chunk, landed);
        outcome?;
    }
    Ok(())
}

/// [`write_files`], then tells the app about every file `asked` for, however the write ended. The
/// ones that needed no write too: a row nobody re-read can still show older tags than the disk has.
async fn write_and_tell(
    files: Vec<FileWrite>,
    asked: Vec<String>,
    written: &mut TagWrites,
) -> Result<(), TagWriteError> {
    let ended = write_files(files, written).await;
    (from_app().tags_may_have_changed)(asked);
    ended
}

/// Writes `desired(tags)` to each file, skipping every file already there so it doesn't
/// churn the modification date on a server that bumps it (`streams_xattr` does), and
/// answers each file's resulting set. On a failure, earlier files keep their new tags,
/// and `written` holds them. A path given twice is written once.
pub async fn apply_merge(
    current: Vec<CurrentTags>,
    desired: impl Fn(&[TagRef]) -> Vec<TagRef>,
    written: &mut TagWrites,
) -> Result<Vec<(String, Vec<TagRef>)>, TagWriteError> {
    let mut results = Vec::with_capacity(current.len());
    let mut writes = Vec::new();
    let mut seen = HashSet::new();
    let asked = current.iter().map(|file| file.path.clone()).collect();
    for file in current {
        let new_tags = desired(&file.tags);
        if new_tags != file.tags && seen.insert((file.volume_id.clone(), file.app.clone())) {
            writes.push(FileWrite {
                after: encoded(&new_tags, &file.path)?,
                volume_id: file.volume_id,
                volume: file.volume,
                path: file.path.clone(),
                app: file.app,
                before: file.raw,
            });
        }
        results.push((file.path, new_tags));
    }
    write_and_tell(writes, asked, written).await?;
    Ok(results)
}

/// Clears every tag on `paths`. Keeps nothing, since the caller asked for all of them gone:
/// only "already none" skips the write, so a value that doesn't decode is overwritten and a
/// file with no attribute stays without one. `written` keeps each value it replaced, an
/// undecodable one too, so an undo puts back exactly that.
///
/// A file whose tags can't be READ is skipped and reported, never cleared: with no before
/// to journal, the clear couldn't be undone. So is one nothing stores tags for.
pub async fn clear_tags(
    volume_id: Option<&VolumeId>,
    paths: Vec<String>,
    written: &mut TagWrites,
) -> Result<TagToggleOutcome, TagWriteError> {
    let (groups, nowhere) = group_by_store((from_app().volumes)(), volume_id, paths).await;
    let mut skipped: Vec<TagSkip> = nowhere
        .into_iter()
        .map(|path| TagSkip {
            path,
            reason: TagReadError::Unreadable(VolumeError::NotSupported),
        })
        .collect();
    let mut cleared = Vec::new();
    let mut writes = Vec::new();
    let mut seen = HashSet::new();
    for group in &groups {
        let answers = group
            .volume
            .read_xattr_many(&group.apps, TAGS_XATTR, XattrReadMode::Verified)
            .await;
        for ((path, app), answer) in group.paths.iter().zip(&group.apps).zip(answers) {
            let before = match answer {
                Ok(before) => before,
                Err(e) => {
                    skipped.push(TagSkip {
                        path: path.clone(),
                        reason: TagReadError::from(e),
                    });
                    continue;
                }
            };
            let already_clear = match &before {
                None => true,
                Some(bytes) => parse_tags_plist_strict(bytes).is_ok_and(|tags| tags.is_empty()),
            };
            if !already_clear && seen.insert((group.volume_id.clone(), app.clone())) {
                writes.push(FileWrite {
                    volume_id: group.volume_id.clone(),
                    volume: group.volume.clone(),
                    path: path.clone(),
                    app: app.clone(),
                    before,
                    after: encoded(&[], path)?,
                });
            }
            cleared.push((path.clone(), Vec::new()));
        }
    }
    let asked = cleared.iter().map(|(path, _)| path.clone()).collect();
    write_and_tell(writes, asked, written).await?;
    Ok(TagToggleOutcome {
        updates: cleared,
        skipped,
    })
}

/// Toggles system colors across a selection, preserving every OTHER tag on every file, and
/// answers the resulting per-path sets for the listing cache. One write per file however many
/// colors, each color decided on what the ones before it leave.
///
/// Finder's multi-file rule, mirrored here: if ALL readable paths already carry the color,
/// remove it from all; otherwise add it to all (`tags::toggled_tags`). A file whose current
/// tags can't be read is left untouched, reported in `skipped`, and doesn't count toward
/// the all-have decision.
pub async fn toggle_colors(
    volume_id: Option<&VolumeId>,
    paths: Vec<String>,
    colors: &[u8],
    written: &mut TagWrites,
) -> Result<TagToggleOutcome, TagWriteError> {
    let named = colors
        .iter()
        .map(|&color| Ok((color, system_color_name(color).ok_or(TagWriteError::NotAColor(color))?)))
        .collect::<Result<Vec<_>, _>>()?;
    let path_count = paths.len();
    let (current, skipped) = read_for_merge(volume_id, paths).await;
    let mut sets: Vec<Vec<TagRef>> = current.iter().map(|file| file.tags.clone()).collect();
    let mut toggles = Vec::with_capacity(named.len());
    for (color, name) in named {
        let all_have = !sets.is_empty() && sets.iter().all(|tags| tags.iter().any(|tag| tag.color == color));
        let add = !all_have;
        for tags in &mut sets {
            *tags = toggled_tags(tags, color, name, add);
        }
        toggles.push((color, name, add));
    }
    let toggled = |tags: &[TagRef]| {
        toggles.iter().fold(tags.to_vec(), |tags, &(color, name, add)| {
            toggled_tags(&tags, color, name, add)
        })
    };
    let updates = apply_merge(current, toggled, written).await;
    let tell = from_app().tags_toggled;
    for &(_, name, add) in &toggles {
        // Told at this one exit, so it covers every trigger (the keyboard commands, the context-menu
        // circles, and the MCP `tag_in_pane` tool) without any of them having to remember. `succeeded` takes
        // in the partial write (an earlier file kept its new tags and a later one didn't) and the
        // skipped file: a tagging feature that keeps bouncing off permissions reads as "unused"
        // otherwise.
        tell(TagsToggled {
            applied: add,
            color: name,
            item_count: path_count,
            succeeded: updates.is_ok() && skipped.is_empty(),
        });
    }
    Ok(TagToggleOutcome {
        updates: updates?,
        skipped,
    })
}

/// Adds and removes named tags across a selection, preserving every other tag on every
/// file, and answers the resulting per-path sets: the tag editor's apply and the MCP
/// `tag` tool's `add` and `remove`. One write per file however many edits (the edits apply
/// to the tags as read, then the file is written once), and a file already in the target
/// state isn't written. A name that matches a tag the file carries in another spelling
/// (`cmdr_fs::finder_tags::tag_key`) is that tag, so an add never makes a near-duplicate.
///
/// A file whose tags can't be read or decoded is skipped and reported, as every merging
/// writer does (#541). The caller checks each name first (`finder_tags::check_tag_name`).
pub async fn edit_tags(
    volume_id: Option<&VolumeId>,
    paths: Vec<String>,
    edits: &[cmdr_fs::finder_tags::TagEdit],
    written: &mut TagWrites,
) -> Result<TagToggleOutcome, TagWriteError> {
    let (current, skipped) = read_for_merge(volume_id, paths).await;
    let updates = apply_merge(current, |tags| cmdr_fs::finder_tags::edited(tags, edits), written).await?;
    known_tags::note_rows(&updates);
    Ok(TagToggleOutcome { updates, skipped })
}

/// Toggles `color` on the rows of `listing_id` and patches the listing. The keyboard
/// command and the context-menu circles both land here. A write failure is logged, not
/// surfaced: tags are low-stakes, each write is atomic, and the pane shows what's on disk
/// at its next read. What landed is journaled as the user's, so the history can undo it.
async fn toggle_and_patch(
    listings: &Listings,
    listing_id: Option<ListingId>,
    paths: Vec<String>,
    color: u8,
    report_skips: impl FnOnce(&[TagSkip]),
) {
    let volume_id = listing_id.as_ref().and_then(|id| volume_of_listing(listings, id));
    let mut written = TagWrites::by(Initiator::User);
    let toggled = toggle_colors(volume_id.as_ref(), paths, &[color], &mut written).await;
    written.finish_off_thread(toggled.is_ok()).await;
    match toggled {
        Ok(outcome) => {
            report_skips(&outcome.skipped);
            if let Some(listing_id) = listing_id
                && !outcome.updates.is_empty()
            {
                listings.apply_row_facts(&listing_id, RowFacts::Tags(outcome.updates));
            }
        }
        Err(e) => log::warn!(target: "tags", "tag toggle failed (color={color}): {e}"),
    }
}

/// The `toggle_tags` command. The reply gives up after the write tier; the write lands.
/// `report_skips` hears which files were left alone.
pub async fn toggle_for_command(
    listing_id: ListingId,
    paths: Vec<String>,
    color: u8,
    report_skips: impl FnOnce(&[TagSkip]) + Send + 'static,
) -> TimedOut<()> {
    let app = from_app();
    let listings = (app.listings)();
    let volume_id = volume_of_listing(listings, &listing_id);
    let wait = wait_on((app.volumes)(), volume_id.as_ref(), WRITE_TIMEOUT);
    let work = async move {
        toggle_and_patch(listings, Some(listing_id), paths, color, report_skips).await;
        Ok::<(), ()>(())
    };
    let timed_out = timeout_detached_typed(wait, || (), |_| (), work).await.is_err();
    TimedOut { data: (), timed_out }
}

/// A context-menu circle's click: off the main (menu) thread, with nobody waiting. `None`
/// is a menu over no listing: the tags still write, with no rows to patch. `report_skips` hears
/// which files were left alone.
pub fn toggle_from_menu(
    listing_id: Option<ListingId>,
    paths: Vec<String>,
    color: u8,
    report_skips: impl FnOnce(&[TagSkip]) + Send + 'static,
) {
    let app = from_app();
    let work = toggle_and_patch((app.listings)(), listing_id, paths, color, report_skips);
    (app.runtime)().spawn(work);
}

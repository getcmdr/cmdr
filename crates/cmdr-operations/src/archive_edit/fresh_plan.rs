//! Fresh-ZIP source planning and source/destination identity checks.

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, ListedFolder, PathArithmetic};
use cmdr_operation_log::types::OperationId;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use super::super::OperationEventSink;
use super::super::out_of_reach::or_picked_out_of_reach;
use super::super::state::WriteOperationState;
use super::super::transfer::volume_outage::OutageAnnounce;
use super::super::transfer_tree::TreeOrder;
use super::super::types::{
    ConflictResolution, DestinationEntry, KnownSize, SkipCause, WriteConflictEvent, WriteConflictResolvedEvent,
    WriteOperationError, WriteOperationType,
};
use super::edit_error::EditError;
use super::fresh_growth::{GrownEntries, Growth, name_local_files};
use super::fresh_listing::{FoundSoFar, PlanProgressObserver, in_tree_order, list_folder};
use super::fresh_zip::{FreshZipEntry, FreshZipSource, RemoteZipFeeder, remote_source_bridge};
use super::left_out::{LeftOut, Unpackable};
use super::outage_wait::read_through_outages;
use super::routing::app_entry_name_text;
use crate::packed_originals::{Look, PackedOriginal, look_at_planned_file};
use crate::protected_check;
use crate::transfer::volume::{failed_path_text, take_out_unreached};
use crate::wire_paths::os_key_under;
use cmdr_fs::entry::{FileEntry, ListedNode};
use cmdr_fs::error_detail::ErrorDetail;
use cmdr_fs::file_identity::Sameness;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::rt::Runtime as Handle;
use cmdr_fs::volume::link_walk::{Descending, RootLinks, descend_into, walk_root};
use cmdr_fs::volume::{EntryKind, Volume, VolumeError};
use std::borrow::Cow;

pub(super) struct RemoteFeed {
    pub(super) path: AppPathBuf,
    pub(super) entry_name: String,
    /// The planned size: the feed hands over this many bytes and no more.
    pub(super) size: u64,
    pub(super) growth: Growth,
    pub(super) feeder: RemoteZipFeeder,
}

/// The frozen plan of one compress: every entry, in the order the zip is
/// written in. It can be run more than once: the compress makes the archive
/// again after a dropped share (`fresh_compress.rs`), and each run gets its
/// own remote feeds ([`bridged`](Self::bridged)).
pub(super) struct FreshPlan {
    pub(super) source_volume: Arc<dyn Volume>,
    pub(super) entries: Vec<PlannedEntry>,
    pub(super) source_bytes: u64,
    pub(super) left_out: LeftOut,
    /// Whether a local entry's xattrs ride an AppleDouble sidecar
    /// (`__MACOSX/._name`). `false` when the person asked a Mac to leave its
    /// junk files out (`OsJunkFiles::leaves_out_apple_double_sidecars`): those sidecars are the same `._` clutter on another system.
    pub(super) sidecars: bool,
    /// What the last run found grown. The one part of the plan a run writes to.
    pub(super) grown: GrownEntries,
}

/// One entry of the plan: the producer's `FreshZipEntry`, with a source that
/// can be read again.
#[derive(Debug, Clone)]
pub(super) struct PlannedEntry {
    pub(super) name: String,
    /// What it packs, on the plan's source volume: the original an undo looks for before
    /// it deletes the archive, and the one a moving compress removes.
    pub(super) original: AppPathBuf,
    /// How that original looked before its bytes were read; `None` for a folder, and for
    /// every entry of a compress that leaves its sources alone.
    pub(super) look: Option<Box<Look>>,
    /// Which file it is, where the listing says: what tells one that grew from another in its place.
    pub(super) node: Option<ListedNode>,
    pub(super) source: PlannedSource,
    pub(super) size: u64,
    pub(super) is_directory: bool,
    pub(super) modified: Option<std::time::SystemTime>,
    pub(super) unix_mode: Option<u32>,
}

impl PlannedEntry {
    /// The entry's original, all as the plan read it: what the undo's journal and the
    /// delete of a moving compress's sources are both made from. So an original that
    /// changes while it's being packed differs from either record, and stays.
    pub(super) fn packed_original(&self) -> PackedOriginal<'_> {
        PackedOriginal {
            path: &self.original,
            is_directory: self.is_directory,
            size: self.size,
            modified: self.modified,
            look: self.look.as_deref(),
        }
    }
}

/// Where a planned entry's bytes come from. Unlike the producer's
/// `FreshZipSource`, whose remote half is a live channel to one feed, a remote
/// source here is only its path on the plan's source volume.
#[derive(Debug, Clone)]
pub(super) enum PlannedSource {
    /// A local file, or for a directory entry the local folder whose xattrs
    /// its sidecar carries.
    Local(PathBuf),
    Bytes(Vec<u8>),
    /// A file on the plan's (remote) source volume.
    Remote(AppPathBuf),
}

impl FreshPlan {
    /// One producer run of the plan: its entries for `produce`, each remote one
    /// bridged to a fresh feed that reads it from the source volume.
    pub(super) fn bridged(&self) -> (Vec<FreshZipEntry>, Vec<RemoteFeed>) {
        self.grown.lock_ignore_poison().clear();
        let mut feeds = Vec::new();
        let growth_of = |index: usize, entry: &PlannedEntry| Growth::of(index, entry.node, &self.grown);
        let entries = self
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| FreshZipEntry {
                name: entry.name.clone(),
                source: match &entry.source {
                    PlannedSource::Local(path) if self.sidecars => FreshZipSource::Local(path.clone()),
                    // A local folder's only use as a source is its sidecar.
                    PlannedSource::Local(_) if entry.is_directory => FreshZipSource::Bytes(Vec::new()),
                    PlannedSource::Local(path) => FreshZipSource::LocalWithoutSidecar(path.clone()),
                    PlannedSource::Bytes(bytes) => FreshZipSource::Bytes(bytes.clone()),
                    PlannedSource::Remote(path) => {
                        let (feeder, remote) = remote_source_bridge();
                        feeds.push(RemoteFeed {
                            path: path.clone(),
                            entry_name: entry.name.clone(),
                            size: entry.size,
                            growth: growth_of(index, entry),
                            feeder,
                        });
                        FreshZipSource::Remote(remote)
                    }
                },
                size: entry.size,
                is_directory: entry.is_directory,
                modified: entry.modified,
                unix_mode: entry.unix_mode,
                growth: growth_of(index, entry),
            })
            .collect();
        (entries, feeds)
    }
}

#[derive(Clone, Copy)]
struct PlanConflictContext<'a> {
    events: &'a dyn OperationEventSink,
    operation_id: &'a OperationId,
    archive_path: &'a AppPath,
}

impl<'a> PlanConflictContext<'a> {
    /// Where the walk announces a wait for a dropped share: its own progress,
    /// since no transfer probe speaks for a compress yet.
    fn announce(self) -> OutageAnnounce<'a> {
        OutageAnnounce {
            sink: self.events,
            operation_id: self.operation_id,
            operation_type: WriteOperationType::Compress,
        }
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "the planning seam carries the selection, its conflict policy and prompt context, and the walk's progress observer"
)]
pub(super) async fn plan_sources(
    source: &Arc<dyn Volume>,
    source_paths: &[AppPathBuf],
    conflict: ConflictResolution,
    state: &Arc<WriteOperationState>,
    events: &dyn OperationEventSink,
    operation_id: &OperationId,
    archive_path: &AppPath,
    on_progress: PlanProgressObserver<'_>,
) -> Result<FreshPlan, EditError> {
    plan_sources_with_context(
        source,
        source_paths,
        conflict,
        state,
        Some(PlanConflictContext {
            events,
            operation_id,
            archive_path,
        }),
        Some(on_progress),
    )
    .await
}

/// Walks the selection into a frozen plan.
///
/// ❗ Only the SELECTED items are stat'ed; every child comes from its parent's
/// listing, which already carries its kind, size, mtime, and mode. A stat per
/// child was one network round trip per file on SMB and SFTP, and a whole
/// parent listing per file on MTP. Symlinks and special files are skipped from
/// the same listing facts (`Unpackable::of`). The one thing a local listing doesn't
/// say is which file each row is, asked a folder at a time (`name_local_files`). Same shape as
/// `cmdr_fs::volume::scan_walk`.
///
/// The plan is the order the zip is written in, so it's in TREE ORDER
/// (`transfer_tree/order.rs`): the selected items are settled first (each one's
/// name in the zip, and whether it's packed at all), then walked folders first,
/// by name, every level sorted the same way. The compress's progress rows then
/// start top to bottom.
async fn plan_sources_with_context(
    source: &Arc<dyn Volume>,
    source_paths: &[AppPathBuf],
    conflict: ConflictResolution,
    state: &Arc<WriteOperationState>,
    conflict_context: Option<PlanConflictContext<'_>>,
    on_progress: Option<PlanProgressObserver<'_>>,
) -> Result<FreshPlan, EditError> {
    let mut entries: Vec<PlannedEntry> = Vec::new();
    let mut source_bytes = 0u64;
    let announce = conflict_context.map(PlanConflictContext::announce);
    let mut found = FoundSoFar::new(on_progress);
    let (tops, mut left_out) =
        match settle_tops(source, source_paths, conflict, state, conflict_context, &mut found).await {
            Ok(settled) => settled,
            Err(EditError::Op(failure)) => {
                let failure = or_picked_out_of_reach(state, source.as_ref(), source_paths, failure).await;
                return Err(EditError::Op(failure));
            }
            Err(stop) => return Err(stop),
        };
    // A local source's entries are read through `std::fs`, each at its native spelling under
    // the volume's root.
    let local_root = source.supports_local_fs_access().then(|| source.local_path()).flatten();
    let order = TreeOrder::active(state.scope().host());

    for (top, top_name, mut top_meta) in tops {
        if let Some(root) = &local_root {
            name_local_files(
                &state.scope().host().runtime(),
                root,
                std::slice::from_mut(&mut top_meta),
            )
            .await;
        }
        let top_at = match top_meta.is_directory {
            true => Some(walk_root(source.as_ref(), &top).await),
            false => None,
        };
        let mut stack = vec![(top.clone(), top_name, top_meta, None)];
        while let Some((path, inner, meta, above)) = stack.pop() {
            // A local entry's file, as the native engines spell it (`os_key_under` the volume's
            // root); one with no such spelling here reads through its volume.
            let local_file = local_root.as_ref().and_then(|root| os_key_under(root, &path));
            if state.stop_or_park_async().await {
                return Err(EditError::Cancelled);
            }
            if let Some(why) = Unpackable::of(&meta) {
                // A picked item's name in the archive is a single one.
                if !inner.contains('/') {
                    left_out.note_top(&path, why, meta.is_directory);
                } else {
                    left_out.note(&path, why);
                }
                continue;
            }
            let modified = meta
                .modified_at
                .map(|seconds| UNIX_EPOCH + Duration::from_secs(seconds));
            let unix_mode = source
                .metadata_caps()
                .reports
                .contains(cmdr_fs::metadata::MetadataClasses::MODE)
                .then_some(meta.permissions)
                .filter(|mode| *mode != 0);
            if meta.is_directory {
                // A share lists a link as the folder it points to, so one back up its own path
                // would pack the same folder lap after lap (#2224): left out like any link.
                let here = match &above {
                    None => top_at.clone(),
                    Some(above) => {
                        let into = read_through_outages(
                            state,
                            source,
                            &path,
                            announce.as_ref(),
                            volume_read_error,
                            || async {
                                // No link the listing marks gets here, so none is counted.
                                let mut root_links = RootLinks::default();
                                descend_into(
                                    source.as_ref(),
                                    &path,
                                    false,
                                    meta.node_id,
                                    above,
                                    &top,
                                    &mut root_links,
                                )
                                .await
                            },
                        )
                        .await?;
                        match into {
                            Descending::Into(here) => Some(here),
                            Descending::LoopsBack => {
                                left_out.note(&path, Unpackable::Link);
                                continue;
                            }
                        }
                    }
                };
                entries.push(PlannedEntry {
                    name: format!("{}/", inner.trim_end_matches('/')),
                    original: path.clone(),
                    look: None,
                    node: None,
                    // A local folder is its entry's source only for its xattrs,
                    // which the producer writes as a sidecar; no bytes.
                    source: local_file.map_or_else(|| PlannedSource::Bytes(Vec::new()), PlannedSource::Local),
                    size: 0,
                    is_directory: true,
                    modified,
                    unix_mode,
                });
                // A listing the dropped share cut off runs again once it's
                // back; its children join the plan only after it answers.
                let mut children =
                    read_through_outages(state, source, &path, announce.as_ref(), volume_read_error, || {
                        list_folder(state, source, &path, &found)
                    })
                    .await?;
                // What no path reaches stays out of the archive too. The completion names it apart
                // (`crate::out_of_reach`), so it's no part of `left_out`.
                let unreached = take_out_unreached(state, source, &mut children).await;
                unreached.note(state);
                // An OS junk file the person asked to leave out never enters
                // the plan, so it's neither packed nor counted (#314).
                children.retain(|child| {
                    !state
                        .os_junk
                        .leaves_out_str(&child.name.wire(), child.is_directory && !child.is_symlink)
                });
                found.listed(&children, &path);
                if let Some(root) = &local_root {
                    name_local_files(&state.scope().host().runtime(), root, &mut children).await;
                }
                let children = in_tree_order(state, &path, children, &order).await?;
                // Reversed onto the stack, so the first in tree order pops first.
                let folder = ListedFolder::new(&path);
                for child in children.into_iter().rev() {
                    // The entry takes the name's own text, ❌ never its app spelling;
                    // one with none is refused and counted, a folder with its subtree.
                    let child_text = child.name.wire().into_owned();
                    let child_path = child_of(&folder, &path, &child_text)?;
                    let Some(entry_text) = app_entry_name_text(child.name.as_app_name()).map(Cow::into_owned) else {
                        left_out.note(&child_path, Unpackable::Other);
                        continue;
                    };
                    let child_inner = format!("{inner}/{entry_text}");
                    // A protected entry (an agent's compress only) never enters the
                    // plan, a folder with its subtree, so the archive can't carry what
                    // the gate never saw inside (`host::ProtectedEntries`). A link is
                    // judged as the link. One nobody can look at waits for its share.
                    let is_folder = child.is_directory && !child.is_symlink;
                    let asked = || async { protected_check::sits_out(state, source, &child_path, is_folder) };
                    if read_through_outages(state, source, &child_path, announce.as_ref(), volume_read_error, asked)
                        .await?
                    {
                        protected_check::note_left_out(state, &child_path, is_folder);
                        left_out.note(&child_path, Unpackable::Other);
                        continue;
                    }
                    stack.push((child_path, child_inner, child, here.clone()));
                }
            } else {
                let size = meta.size.ok_or_else(|| {
                    EditError::Op(WriteOperationError::ReadError {
                        path: failed_path_text(&path),
                        message: "the source did not report its size".into(),
                    })
                })?;
                source_bytes = source_bytes.saturating_add(size);
                let look = look_at_planned_file(state, &**source, &path, &meta).await;
                let entry_source = match local_file {
                    Some(file) => PlannedSource::Local(file),
                    None => PlannedSource::Remote(path.clone()),
                };
                entries.push(PlannedEntry {
                    name: inner,
                    original: path.clone(),
                    look,
                    node: meta.node_id,
                    source: entry_source,
                    size,
                    is_directory: false,
                    modified,
                    unix_mode,
                });
                found.show(path.parent().unwrap_or(&path));
            }
        }
    }
    Ok(FreshPlan {
        source_volume: Arc::clone(source),
        entries,
        source_bytes,
        left_out,
        sidecars: !state.os_junk.leaves_out_apple_double_sidecars(),
        grown: GrownEntries::default(),
    })
}

/// The selected items the plan packs, in tree order, each with its name in the
/// zip and its own stat; plus what was left out. A duplicate top name is
/// settled here, in selection order, by the conflict policy (Stop asks): Skip
/// leaves the later one out, Rename gives it a free name, and Overwrite drops
/// the earlier one. A selected link is left out like a nested one.
async fn settle_tops(
    source: &Arc<dyn Volume>,
    source_paths: &[AppPathBuf],
    conflict: ConflictResolution,
    state: &Arc<WriteOperationState>,
    conflict_context: Option<PlanConflictContext<'_>>,
    found: &mut FoundSoFar<'_>,
) -> Result<(Vec<(AppPathBuf, String, FileEntry)>, LeftOut), EditError> {
    let mut tops: Vec<(AppPathBuf, String, FileEntry)> = Vec::new();
    let mut left_out = LeftOut::default();
    let announce = conflict_context.map(PlanConflictContext::announce);
    // Each planned top name's first item.
    let mut top_names = HashMap::<String, AppPathBuf>::new();
    let mut duplicate_latch = None;
    for top in source_paths {
        if state.stop_or_park_async().await {
            return Err(EditError::Cancelled);
        }
        let top_app = top.clone();
        // The entry takes the name's own text, either escape alphabet decoded (a remote
        // source's names may hold the one this host can't spell); one with none is
        // refused and counted (`routing::entry_name_text`), ❌ never a lossy look-alike.
        let Some(mut top_name) = top_app.file_name().and_then(app_entry_name_text).map(Cow::into_owned) else {
            left_out.note_top(&top_app, Unpackable::Other, shows_as_folder(source, &top_app).await);
            continue;
        };
        if let Some(first_app) = top_names.get(&top_name).cloned() {
            let resolution = if let Some(latched) = duplicate_latch {
                latched
            } else if conflict == ConflictResolution::Stop {
                let Some(context) = conflict_context else {
                    return Err(EditError::Op(WriteOperationError::DuplicateSourceNames {
                        name: top_name,
                        first: failed_path_text(&first_app),
                        second: failed_path_text(top),
                    }));
                };
                let response = prompt_duplicate_source(source, &top_app, &first_app, &top_name, state, context).await?;
                if response.apply_to_all {
                    duplicate_latch = Some(response.resolution);
                }
                response.resolution
            } else {
                conflict
            };
            let resolution = reduce_duplicate_conditional(source, &top_app, &first_app, resolution).await;
            match resolution {
                ConflictResolution::Skip
                | ConflictResolution::OverwriteSmaller
                | ConflictResolution::OverwriteOlder => {
                    // The clash is with the selection's own earlier item, not
                    // with anything already in a zip, so its kind isn't read.
                    state.skips.record(
                        failed_path_text(top),
                        SkipCause::Conflict {
                            destination: DestinationEntry::Unknown,
                            destination_size: None,
                        },
                    );
                    left_out.note_top(&top_app, Unpackable::Other, shows_as_folder(source, &top_app).await);
                    continue;
                }
                ConflictResolution::Stop => {
                    return Err(EditError::Op(WriteOperationError::DuplicateSourceNames {
                        name: top_name,
                        first: failed_path_text(&first_app),
                        second: failed_path_text(top),
                    }));
                }
                ConflictResolution::Rename => top_name = unique_top_name(&top_name, &top_names),
                // Nothing is walked yet, so the earlier item just leaves.
                ConflictResolution::Overwrite => tops.retain(|(_, name, _)| *name != top_name),
            }
        }
        // The root `__MACOSX` is where a zip's sidecars live, hidden from every
        // listing, so an item named that would read back as nothing (and fail
        // the stage's validation). Skipped and counted, like a symlink.
        if cmdr_archive::mutator::is_in_sidecar_folder(&top_name) {
            left_out.note_top(&top_app, Unpackable::Other, shows_as_folder(source, &top_app).await);
            continue;
        }
        top_names.insert(top_name.clone(), top_app.clone());
        // A selected link is skipped like a nested one. Asked with `entry_kind`
        // (an `lstat`), ❌ never read off `get_metadata`: SFTP's `stat` follows
        // the link and reports its target.
        let top_kind = read_through_outages(state, source, top, announce.as_ref(), volume_read_error, || {
            source.entry_kind(&top_app)
        })
        .await?;
        if top_kind == EntryKind::Symlink {
            left_out.note_top(&top_app, Unpackable::Link, shows_as_folder(source, &top_app).await);
            continue;
        }
        let top_meta = read_through_outages(state, source, top, announce.as_ref(), volume_read_error, || {
            source.get_metadata(&top_app)
        })
        .await?;
        found.top(&top_meta, &top_app);
        tops.push((top_app, top_name, top_meta));
    }
    TreeOrder::active(state.scope().host())
        .sort(&mut tops, |(_, name, meta)| (meta.is_directory, name.as_str().into()));
    Ok((tops, left_out))
}

/// Whether a pane shows the item at `path` as a folder, for the count of an item left out: a link
/// as what it points to. Nothing but the toast's wording rides on it, so one that can't say
/// counts as a file.
async fn shows_as_folder(source: &Arc<dyn Volume>, path: &AppPath) -> bool {
    source.get_metadata(path).await.is_ok_and(|row| row.is_directory)
}

/// `name`, listed in `dir` (its join decided once per level in `folder`), as
/// the child the walk goes on with: the scan walk's rule (`ListedFolder`), so a
/// listed name is the row's app spelling, and a folder the
/// caller spelled with no canonical twin (a relative selection) joins as
/// `Path::join` did.
///
/// ❗ A name that isn't one plain name (`..`, a `/`, empty) fails the plan,
/// ❌ never a join: `Path::join` of `..` re-listed the parent, and of `a/b` packed
/// a different subtree under this folder's name.
fn child_of(folder: &ListedFolder<'_>, dir: &AppPath, name: &str) -> Result<AppPathBuf, EditError> {
    let refused = || {
        let name = cmdr_fs::volume::NotAChildName(name.to_string());
        volume_read_error(dir, VolumeError::InvalidName(ErrorDetail::of(name)))
    };
    let typed = AppName::from_listed_text(name).map_err(|_| refused())?;
    folder.join(&typed).map_err(|_| refused())
}

/// Asks the person about a top name the selection repeats. `incoming` is the
/// later item, as the caller spelled it (the prompt's text) and as its app path.
async fn prompt_duplicate_source(
    source: &Arc<dyn Volume>,
    incoming_app: &AppPath,
    existing: &AppPath,
    name: &str,
    state: &Arc<WriteOperationState>,
    context: PlanConflictContext<'_>,
) -> Result<super::super::state::ConflictResolutionResponse, EditError> {
    let incoming_meta = source.get_metadata(incoming_app).await.ok();
    let existing_meta = source.get_metadata(existing).await.ok();
    let source_size = incoming_meta.as_ref().and_then(|meta| meta.size);
    let destination_size = existing_meta.as_ref().and_then(|meta| meta.size);
    let source_modified = incoming_meta
        .as_ref()
        .and_then(|meta| meta.modified_at)
        .and_then(|value| i64::try_from(value).ok());
    let destination_modified = existing_meta
        .as_ref()
        .and_then(|meta| meta.modified_at)
        .and_then(|value| i64::try_from(value).ok());
    let (tx, rx) = tokio::sync::oneshot::channel();
    let event = state.conflict_slot.arm(tx, |conflict_id| WriteConflictEvent {
        operation_id: context.operation_id.to_string(),
        conflict_id,
        source_path: failed_path_text(incoming_app),
        destination_path: format!("{}/{name}", failed_path_text(context.archive_path)),
        source_size: source_size.map(|bytes| KnownSize::Exact { bytes }),
        destination_size: destination_size.map(|bytes| KnownSize::Exact { bytes }),
        source_modified,
        destination_modified,
        destination_is_newer: matches!((source_modified, destination_modified), (Some(source), Some(dest)) if dest > source),
        size_difference: match (destination_size, source_size) {
            (Some(dest), Some(source)) => i64::try_from(dest)
                .ok()
                .zip(i64::try_from(source).ok())
                .map(|(dest, source)| dest - source),
            _ => None,
        },
        source_is_directory: incoming_meta.as_ref().is_some_and(|meta| meta.is_directory),
        destination_is_directory: existing_meta.as_ref().is_some_and(|meta| meta.is_directory),
        destination_is_look_alike: false,
        refused_name: None,
        compare_volumes: None,
        comparing: false,
    });
    let conflict_id = event.conflict_id;
    if state.withdraw_question_if_stopped() {
        return Err(EditError::Cancelled);
    }
    state.announce_human_wait(context.events);
    context.events.emit_conflict(event);
    let response = rx.await.map_err(|_| EditError::Cancelled)?;
    state.announce_human_wait(context.events);
    context.events.emit_conflict_resolved(WriteConflictResolvedEvent {
        operation_id: context.operation_id.to_string(),
        conflict_id,
    });
    Ok(response)
}

async fn reduce_duplicate_conditional(
    source: &Arc<dyn Volume>,
    incoming: &AppPath,
    existing: &AppPath,
    resolution: ConflictResolution,
) -> ConflictResolution {
    let (Ok(incoming), Ok(existing)) = (source.get_metadata(incoming).await, source.get_metadata(existing).await)
    else {
        return match resolution {
            ConflictResolution::OverwriteSmaller | ConflictResolution::OverwriteOlder => ConflictResolution::Skip,
            other => other,
        };
    };
    match resolution {
        ConflictResolution::OverwriteSmaller => match (incoming.size, existing.size) {
            (Some(incoming), Some(existing)) if existing < incoming => ConflictResolution::Overwrite,
            _ => ConflictResolution::Skip,
        },
        ConflictResolution::OverwriteOlder => match (incoming.modified_at, existing.modified_at) {
            (Some(incoming), Some(existing)) if existing < incoming => ConflictResolution::Overwrite,
            _ => ConflictResolution::Skip,
        },
        other => other,
    }
}

fn unique_top_name<V>(name: &str, planned: &HashMap<String, V>) -> String {
    let (stem, extension) = split_extension(name);
    let extension = extension.map(|part| format!(".{part}")).unwrap_or_default();
    for suffix in 1..=9999 {
        let candidate = format!("{stem} ({suffix}){extension}");
        if !planned.contains_key(&candidate) {
            return candidate;
        }
    }
    format!("{stem} ({}){extension}", uuid::Uuid::new_v4())
}

/// A top name's stem and extension, split as `Path::file_stem` and
/// `Path::extension` split one name: at the last `.`, unless that's its first
/// character (`.bashrc` has no extension) or the name is `..`.
fn split_extension(name: &str) -> (&str, Option<&str>) {
    if name == ".." {
        return (name, None);
    }
    match name.rsplit_once('.') {
        Some(("", _)) | None => (name, None),
        Some((stem, extension)) => (stem, Some(extension)),
    }
}

/// A both-local compress's sources and archive as the native engines spell them, each
/// `os_key_under` its volume's root, or `None` when one has no native spelling here.
fn native_ends(
    root: &AppPath,
    sources: &[AppPathBuf],
    dest_root: &AppPath,
    archive_path: &AppPath,
) -> Option<(Vec<PathBuf>, PathBuf)> {
    let sources = sources
        .iter()
        .map(|path| os_key_under(root, path))
        .collect::<Option<Vec<_>>>()?;
    Some((sources, os_key_under(dest_root, archive_path)?))
}

pub(super) async fn validate_aliases(
    runtime: &Handle,
    source: &Arc<dyn Volume>,
    source_paths: &[AppPathBuf],
    dest: &Arc<dyn Volume>,
    archive_path: &AppPath,
) -> Result<(), WriteOperationError> {
    let source_local = source.supports_local_fs_access().then(|| source.local_path()).flatten();
    let dest_local = dest.supports_local_fs_access().then(|| dest.local_path()).flatten();
    // Both local, and every end spelled natively here (`os_key_under` each volume's root): the
    // OS answers. Anything else asks the typed check below.
    if let (Some(root), Some(dest_root)) = (source_local, dest_local)
        && let Some((absolute_sources, absolute_dest)) = native_ends(&root, source_paths, &dest_root, archive_path)
    {
        return runtime
            .spawn_blocking(move || {
                super::super::validation::validate_destination_not_inside_source(&absolute_sources, &absolute_dest)?;
                // An existing archive that IS a source (another route to it) would be
                // replaced by the zip that holds it. One the OS can't tell from a
                // source file is the same hazard, unproven: the dialog already warned
                // that the archive gets replaced, and the person said yes, so this is
                // an Overwrite that refuses like a copy's (`CantTellIfSameFile`),
                // ❌ never "inside the source", which it isn't known to be. A folder
                // source is never the archive (`file_sameness` tells kinds apart).
                for source_path in &absolute_sources {
                    match super::super::validation::file_sameness(source_path, &absolute_dest) {
                        Some(Sameness::Same) => {
                            return Err(WriteOperationError::DestinationInsideSource {
                                source: crate::wire_paths::engine_text(source_path),
                                destination: crate::wire_paths::engine_text(&absolute_dest),
                            });
                        }
                        Some(Sameness::Unknown) => {
                            return Err(WriteOperationError::CantTellIfSameFile {
                                path: crate::wire_paths::engine_text(&absolute_dest),
                            });
                        }
                        Some(Sameness::Different) | None => {}
                    }
                }
                Ok(())
            })
            .await
            .map_err(|error| WriteOperationError::IoError {
                path: failed_path_text(archive_path),
                message: error.to_string().into(),
            })?;
    } else if Arc::ptr_eq(source, dest) || source.lane_key() == dest.lane_key() {
        // Each compared at its canonical twin, as `normalize_remote_path` read the text, and on one
        // volume as its rows spell it: a phone's `/DCIM` and `mtp://…/DCIM` are one folder. ❌ Not
        // across volumes on one lane: two storages of a phone each have a `/DCIM`.
        let one_volume = Arc::ptr_eq(source, dest);
        let compared = |path: &AppPath| {
            let path = crate::wire_paths::start_key(path);
            if one_volume { source.listing_path(&path) } else { path }
        };
        let archive_path = compared(archive_path);
        for source_path in source_paths {
            let source_path = compared(source_path);
            // Fails CLOSED (#1693): only a folder can hold the archive, and a
            // stat that doesn't answer is ❌ never read as "not a folder", or the
            // compressor walks a folder it is writing into.
            let inside_a_folder = source_path != archive_path
                && archive_path.starts_with(&source_path)
                && source
                    .get_metadata(&source_path)
                    .await
                    .map_err(|error| WriteOperationError::ReadError {
                        path: failed_path_text(&source_path),
                        message: ErrorDetail::of(error),
                    })?
                    .is_directory;
            if source_path == archive_path || inside_a_folder {
                return Err(WriteOperationError::DestinationInsideSource {
                    source: failed_path_text(&source_path),
                    destination: failed_path_text(&archive_path),
                });
            }
        }
    }
    Ok(())
}

fn volume_read_error(path: &AppPath, error: VolumeError) -> EditError {
    EditError::Op(WriteOperationError::ReadError {
        path: failed_path_text(path),
        message: ErrorDetail::of(error),
    })
}

#[cfg(test)]
#[path = "fresh_plan_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "fresh_plan_outage_tests.rs"]
mod outage_tests;

#[cfg(test)]
#[path = "fresh_plan_count_tests.rs"]
mod count_tests;

#[cfg(test)]
#[path = "fresh_plan_walk_tests.rs"]
mod walk_tests;

#[cfg(test)]
#[path = "fresh_plan_identity_tests.rs"]
mod identity_tests;

#[cfg(test)]
#[path = "fresh_plan_protected_tests.rs"]
mod protected_tests;

//! One decode for every requested member of a sequential archive (a solid 7z or RAR, a
//! compressed tar, a cab), so a batch over one costs one pass rather than re-decoding the
//! prefix in front of each member (O(n²)).
//!
//! [`groups`] pairs up, by name alone, the paths inside one sequential-named archive.
//! [`run_pass`] is the runner's shared pass for a group (`runner.rs` § Shared passes): it
//! checks each member exactly as the per-path read would before extracting (the sensitive
//! gate, the route, the index's verdict, the 256 MiB cap), opens ONE
//! `Volume::open_sequential_extract` over the ones that pass, streams each into its own
//! bounded viewer temp, and hands it over as a ready read. That read is the per-path
//! read's own tail (`archive::row_from_extracted`), so a member's row is the same either
//! way.
//!
//! A pass only ever leaves members out: one it didn't want (a folder, an encrypted or
//! oversize entry, a path the gate refuses), or every member past a failure (a damaged
//! member, a cancel, an unexpected yield). The runner reads those alone, which yields
//! today's row and today's error, word for word.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cmdr_archive::ArchiveNode;
use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::archive_format::{ArchiveFormat, NameVerdict, archive_boundary_candidate_at, archive_name_verdict};

use super::Ask;
use super::archive::{self, ArchiveRoute};
use super::runner::{Deliver, MemberRead, Passes};
use crate::file_system::volume::manager::get_volume_manager;
use crate::file_system::volume::{ExtractStep, SequentialExtract, Volume, VolumeError};
use crate::file_viewer::materialize::{
    PREVIEW_CAP_BYTES, StreamedMember, materialize_dir, stream_member_to_temp_in, unless_stopped,
};
use crate::tools::is_virtual_path;
use crate::tools::sensitive;

/// Opens the one-pass extract over a group's wanted members, as a value so a test can count
/// the opens. Production: [`open_sequential`].
pub(super) type OpenFn<'a> =
    &'a (dyn Fn(&dyn Volume, &[AppPathBuf]) -> Result<Box<dyn SequentialExtract>, VolumeError> + Sync);

/// What a pass reaches outside itself: the extract open, and where its temps go under
/// which cap.
pub(super) struct PassSeams<'a> {
    pub open: OpenFn<'a>,
    pub temp_dir: PathBuf,
    pub cap: u64,
}

/// The production open: the volume's own one-pass extract.
fn open_sequential(volume: &dyn Volume, entries: &[AppPathBuf]) -> Result<Box<dyn SequentialExtract>, VolumeError> {
    tauri::async_runtime::block_on(volume.open_sequential_extract(entries))
}

/// The call's shared passes: [`groups`] over `paths`, each run by [`run_pass`] with `ask`.
pub(super) fn passes(paths: &[String], ask: Ask) -> Passes {
    Passes {
        groups: groups(paths),
        run: Arc::new(move |paths, cancel, deliver| {
            let seams = PassSeams {
                open: &open_sequential,
                temp_dir: materialize_dir(),
                cap: PREVIEW_CAP_BYTES,
            };
            run_pass(paths, &ask, cancel, deliver, &seams);
        }),
    }
}

/// The paths sharing a pass: two or more inside one archive whose NAME says sequential
/// access. Pure (no I/O); the pass confirms with the volume and drops what doesn't hold.
pub(super) fn groups(paths: &[String]) -> Vec<Vec<usize>> {
    let mut order: Vec<AppPathBuf> = Vec::new();
    let mut by_archive: HashMap<AppPathBuf, Vec<usize>> = HashMap::new();
    for (index, path) in paths.iter().enumerate() {
        let Some((archive_path, inner)) = crate::app_text::parse(path)
            .ok()
            .and_then(|path| archive_boundary_candidate_at(&path))
        else {
            continue;
        };
        // A path through an archive inside this one reads alone: its pass would be
        // the inner archive's, which this lexical grouping can't name.
        let through_another = inner
            .names()
            .any(cmdr_fs::archive_format::has_supported_archive_extension);
        if inner.is_empty() || through_another || !names_sequential(&archive_path) {
            continue;
        }
        let members = by_archive.entry(archive_path.clone()).or_default();
        if members.is_empty() {
            order.push(archive_path);
        }
        members.push(index);
    }
    order
        .into_iter()
        .filter_map(|archive_path| by_archive.remove(&archive_path))
        .filter(|members| members.len() >= 2)
        .collect()
}

/// Whether `archive_path`'s name denotes a multi-member sequential format, the ones
/// `ArchiveVolume::extraction_is_sequential` answers `true` for.
///
/// A name the person added says no format, so it may be one: the pass confirms with
/// the registered volume (`extractable`) and drops it when it isn't.
fn names_sequential(archive_path: &AppPath) -> bool {
    let verdict = archive_path
        .file_name()
        .and_then(AppName::native_text)
        .and_then(|name| archive_name_verdict(&name));
    match verdict {
        Some(NameVerdict::Known(f)) => f.is_sequential() && !matches!(f, ArchiveFormat::Compressed(_)),
        Some(NameVerdict::Added(_)) => true,
        None => false,
    }
}

/// A member the pass will extract.
struct Wanted {
    /// Its position in the group's paths.
    position: usize,
    /// The requested path.
    path: String,
    /// It, read as the app path it spells.
    at: AppPathBuf,
    /// Its path on the archive volume, as the extract names what it yields.
    entry: AppPathBuf,
    node: ArchiveNode,
}

/// One pass over `paths` (one group's members). Blocking. Hands over each member it
/// extracted; stops at the first thing that isn't plain sailing, so the runner reads the
/// rest alone.
pub(super) fn run_pass(paths: &[String], ask: &Ask, cancel: &AtomicBool, deliver: Deliver<'_>, seams: &PassSeams) {
    let Some((volume, mut wanted)) = plan(paths, cancel, seams.cap) else {
        return;
    };
    let entries: Vec<AppPathBuf> = wanted.values().map(|member| member.entry.clone()).collect();
    let Ok(mut extract) = (seams.open)(volume.as_ref(), &entries) else {
        return;
    };
    loop {
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        let step = unless_stopped(extract.step(), || cancel.load(Ordering::Relaxed));
        let file = match tauri::async_runtime::block_on(step) {
            Some(Ok(ExtractStep::File(file))) => file,
            Some(Ok(ExtractStep::Draining)) => continue,
            Some(Ok(ExtractStep::Done) | Err(_)) | None => return,
        };
        // A yield the plan didn't ask for can't be skipped without draining it; the
        // members left read alone.
        let Some(member) = wanted.remove(&*file.source_path.wire()) else {
            return;
        };
        let streamed = StreamedMember {
            entry_path: &file.source_path,
            name: &member.node.name,
            size: file.size,
        };
        let written = tauri::async_runtime::block_on(stream_member_to_temp_in(
            extract.current_stream(),
            streamed,
            &seams.temp_dir,
            seams.cap,
            cancel,
        ));
        let Ok(extracted) = written else {
            return;
        };
        let position = member.position;
        let ask = ask.clone();
        let read: MemberRead = Box::new(move |cancel| {
            archive::row_from_extracted(member.path.clone(), &member.at, &member.node, extracted, &ask, cancel)
        });
        if !deliver(position, read) {
            return;
        }
    }
}

/// The members worth one pass, keyed by their path on the archive volume, and that volume:
/// every member the per-path read would extract (it passed the gate, routes into this
/// one sequential archive, and the index says it's a plain file under the cap). `None`
/// when fewer than two are: a lone member gains nothing over reading alone.
fn plan(paths: &[String], cancel: &AtomicBool, cap: u64) -> Option<(Arc<dyn Volume>, HashMap<String, Wanted>)> {
    let mut volume: Option<Arc<dyn Volume>> = None;
    let mut wanted: HashMap<String, Wanted> = HashMap::new();
    for (position, path) in paths.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let Some((route, node)) = extractable(path, cap) else {
            continue;
        };
        match &volume {
            None => volume = Some(route.volume.clone()),
            Some(shared) if same_volume(shared, &route.volume) => {}
            Some(_) => continue,
        }
        // A path asked twice is extracted once; its twin reads alone.
        wanted.entry(route.entry.wire().into_owned()).or_insert_with(|| Wanted {
            position,
            path: path.clone(),
            at: route.requested.clone(),
            entry: route.entry.clone(),
            node,
        });
    }
    (wanted.len() >= 2).then_some((volume?, wanted))
}

fn same_volume(a: &Arc<dyn Volume>, b: &Arc<dyn Volume>) -> bool {
    std::ptr::addr_eq(Arc::as_ptr(a), Arc::as_ptr(b))
}

/// `path`'s route and index node when the per-path read would EXTRACT it from a sequential
/// archive, the checks in `inspect_path_with` and `archive::inspect_archive_path` order.
fn extractable(path: &str, cap: u64) -> Option<(ArchiveRoute, ArchiveNode)> {
    sensitive::path_gate(path).ok()?;
    let owning_volume = get_volume_manager().mount_id_for_path(path);
    if owning_volume.is_none() && is_virtual_path(path) {
        return None;
    }
    let volume_id = owning_volume.unwrap_or_else(cmdr_fs::volume::root_volume_id);
    let route = archive::resolve_archive(path, volume_id.as_str())?;
    let archive = route.archive()?;
    if !archive.extraction_is_sequential(&route.entry) {
        return None;
    }
    let index = tauri::async_runtime::block_on(archive.index()).ok()?;
    let node = index.get(&route.inner)?;
    let fits = node.size.is_some_and(|size| size <= cap);
    (!node.is_dir && !node.encrypted && fits).then_some((route, node))
}

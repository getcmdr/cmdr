//! What the queue row says an operation is doing: the short `source →
//! destination` names, and the items it acts on ([`OperationItems`]).
//!
//! Built once, at registration, from what the starter already holds: ❌ no I/O
//! here. A source's kind (file or folder) would take a `stat` each, a network
//! round trip on a share, so it comes from the starter
//! ([`ItemKinds`]) or not at all.
//!
//! A location (`OperationItems::from` / `to`) is app TEXT, the wire spelling every typed
//! carrier sends (`C:/x` on Windows, an escape kept), and the queue row shows it through
//! `shownPath` (`QueueRowSummary.svelte`), as the error copy does. A name stays the lossy
//! text a person reads: it holds no separator.

use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::volume::root_volume_id_ref;

use super::manager::{OperationItems, OperationSummaryText};
use super::transfer_sides::{TransferSide, TransferSides};
use super::types::{ItemKinds, WriteOperationType};

/// How many top-level names the row's tooltip lists; past that it says how
/// many more there are.
pub(crate) const ITEM_NAMES_SHOWN: usize = 20;

/// Best-effort `source → destination` summary for a local operation: the
/// source items' display names joined, the destination's name, and the items
/// spelled out for the queue row. Cheap; no I/O.
pub(crate) fn path_summary(
    sources: &[PathBuf],
    destination: Option<&Path>,
    kinds: Option<ItemKinds>,
) -> OperationSummaryText {
    fn name(p: &Path) -> String {
        p.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| p.to_string_lossy().into_owned())
    }
    let source = match sources {
        [] => None,
        [one] => Some(name(one)),
        many => Some(format!("{} ({} items)", name(&many[0]), many.len())),
    };
    let from = sources.first().and_then(|first| first.parent()).map(local_location);
    OperationSummaryText {
        source,
        destination: destination.map(name),
        items: Some(operation_items(sources, kinds, from, destination.map(local_location))),
    }
}

/// [`path_summary`] of a copy or move between two volumes on this computer: each folder reads as
/// [`volume_location`] reads it, so a copy to a drive goes "to Backup/Movies" like a synchronize run,
/// ❌ not to `/Volumes/Backup/Movies`. Without `sides`, both are paths on the computer's own disk.
pub(crate) fn transfer_summary(
    sources: &[PathBuf],
    destination: &Path,
    kinds: Option<ItemKinds>,
    sides: Option<&TransferSides>,
) -> OperationSummaryText {
    let mut summary = path_summary(sources, Some(destination), kinds);
    if let (Some(sides), Some(items)) = (sides, &mut summary.items) {
        let from = sources.first().and_then(|first| first.parent());
        items.from = from.map(|from| side_location(&sides.source, from));
        items.to = Some(side_location(&sides.destination, destination));
    }
    summary
}

/// `path` on the volume of `side`, by the name it had at the start.
fn side_location(side: &TransferSide, path: &Path) -> String {
    if side.volume_id != *root_volume_id_ref()
        && let (Some(root), Some(path)) = (app_of_native(&side.root), app_of_native(path))
        && root.wire() != "/"
        && path.strip_prefix(&root).is_some()
    {
        return location_on(&side.volume_name, &root, &path);
    }
    local_location(path)
}

/// [`path_summary`] for sources held as app paths (a volume delete's): the names as
/// [`path_summary`] reads them, the location from the typed parent.
pub(crate) fn path_summary_at(sources: &[AppPathBuf], kinds: Option<ItemKinds>) -> OperationSummaryText {
    let source = match sources {
        [] => None,
        [one] => Some(name_at(one)),
        many => Some(format!("{} ({} items)", name_at(&many[0]), many.len())),
    };
    let from = sources.first().and_then(|first| first.parent()).map(local_location_at);
    OperationSummaryText {
        source,
        destination: None,
        items: Some(items_named(
            sources.len(),
            sources.iter().take(ITEM_NAMES_SHOWN).map(|source| name_at(source)),
            kinds,
            from,
            None,
        )),
    }
}

/// `sources` as the queue row names them, coming `from` one folder and going
/// `to` another (both already location text).
pub(crate) fn operation_items(
    sources: &[PathBuf],
    kinds: Option<ItemKinds>,
    from: Option<String>,
    to: Option<String>,
) -> OperationItems {
    items_named(
        sources.len(),
        sources.iter().take(ITEM_NAMES_SHOWN).map(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned())
        }),
        kinds,
        from,
        to,
    )
}

/// The items of `count` sources, the first [`ITEM_NAMES_SHOWN`] of them named `names`.
fn items_named(
    count: usize,
    names: impl Iterator<Item = String>,
    kinds: Option<ItemKinds>,
    from: Option<String>,
    to: Option<String>,
) -> OperationItems {
    let count = u32::try_from(count).unwrap_or(u32::MAX);
    OperationItems {
        count,
        kinds: kinds.filter(|kinds| u64::from(kinds.files) + u64::from(kinds.folders) == u64::from(count)),
        names: names.collect(),
        from,
        to,
        zip_edit: None,
        extracts: false,
    }
}

/// The entries an edit of the zip at `archive` acts on, by name: they're `from` the zip
/// itself, whichever folder of it holds them, so the row reads "Deleting r2.bin in big.zip".
/// `parent` is the drive the zip is on.
pub(crate) fn zip_entry_items<'a>(
    parent: Option<&dyn cmdr_fs::volume::Volume>,
    archive: &AppPath,
    entries: impl ExactSizeIterator<Item = &'a str>,
    edit: WriteOperationType,
) -> OperationItems {
    let names = entries.len();
    let shown = entries
        .take(ITEM_NAMES_SHOWN)
        .map(|inner| inner.rsplit('/').next().unwrap_or(inner).to_string());
    OperationItems {
        zip_edit: Some(edit),
        ..items_named(names, shown, None, Some(zip_location(parent, archive)), None)
    }
}

/// `sources` going into folder `inner` (`""` for its top) of the zip at `archive`. `edit` is
/// `None` for a compress, whose operation type says it already.
pub(crate) fn into_zip_items(
    source_volume: &dyn cmdr_fs::volume::Volume,
    sources: &[AppPathBuf],
    parent: Option<&dyn cmdr_fs::volume::Volume>,
    archive: &AppPath,
    inner: &str,
    edit: Option<WriteOperationType>,
) -> OperationItems {
    let zip = zip_location(parent, archive);
    let to = match inner.trim_matches('/') {
        "" => zip,
        inner => format!("{zip}/{inner}"),
    };
    OperationItems {
        to: Some(to),
        zip_edit: edit,
        ..volume_items_at(source_volume, sources, None, None)
    }
}

/// Where a zip is, as a person reads it. A drive that's gone can't be named, so its zip is by path.
fn zip_location(parent: Option<&dyn cmdr_fs::volume::Volume>, archive: &AppPath) -> String {
    match parent {
        Some(parent) => volume_location(parent, archive),
        None => local_location_at(archive),
    }
}

/// A source's name as the row reads it: its last name as the lossy native text a `std::path`
/// name showed (`label_of`, the app path's own split), else the path's text.
fn name_at(path: &AppPath) -> String {
    crate::transfer::volume::label_of(path).unwrap_or_else(|| path.wire().into_owned())
}

/// A path on this Mac as a person reads it: the home folder as `~`, in app text. A native path
/// reads at `from_native` (on Windows `C:\x` reads `C:/x`), else as spelled at the row door (a
/// relative path a test hands the native engines); one neither door takes reads lossily.
pub(crate) fn local_location(path: &Path) -> String {
    match app_of_native(path) {
        Some(app) => local_location_at(&app),
        None => path.to_string_lossy().into_owned(),
    }
}

/// [`local_location`] for an app path.
fn local_location_at(path: &AppPath) -> String {
    let home = crate::local_disk::home_dir().and_then(|home| app_of_native(&home));
    tildify(path, home.as_deref())
}

/// A native path as the app path its location text is built from: `from_native`, else the
/// native row door (the text kept as spelled). `None` for one neither takes (empty, a `..`).
pub(crate) fn app_of_native(path: &Path) -> Option<AppPathBuf> {
    #[cfg(not(target_family = "wasm"))]
    if let Ok(native) = AppPathBuf::from_native(path) {
        return Some(native);
    }
    AppPathBuf::from_native_row(path).ok()
}

/// `sources` on `source_volume` as the queue row names them, going to `destination` on its
/// volume when there is one.
pub(crate) fn volume_items_at(
    source_volume: &dyn cmdr_fs::volume::Volume,
    sources: &[AppPathBuf],
    kinds: Option<ItemKinds>,
    destination: Option<(&dyn cmdr_fs::volume::Volume, &AppPath)>,
) -> OperationItems {
    let from = sources
        .first()
        .and_then(|first| first.parent())
        .map(|parent| volume_location(source_volume, parent));
    let to = destination.map(|(volume, path)| volume_location(volume, path));
    items_named(
        sources.len(),
        sources.iter().take(ITEM_NAMES_SHOWN).map(|source| name_at(source)),
        kinds,
        from,
        to,
    )
}

/// A path on `volume` as a person reads it: `<volume name>/<path inside it>`,
/// or [`local_location`] on the Mac's own disk, where the volume name
/// ("Macintosh HD") says nothing a path doesn't. A volume standing in for that
/// disk (the browser demo's) reads the same, against the home it names.
pub(crate) fn volume_location(volume: &dyn cmdr_fs::volume::Volume, path: &AppPath) -> String {
    if volume.local_path().is_some_and(|root| root.wire() == "/") {
        return local_location_at(path);
    }
    if let Some(home) = volume.stands_in_for_own_disk() {
        return tildify(path, Some(home));
    }
    location_on(volume.name(), volume.root(), path)
}

/// `path` with the home folder as `~`, by whole names.
fn tildify(path: &AppPath, home: Option<&AppPath>) -> String {
    match home.and_then(|home| path.strip_prefix(home)) {
        Some(rest) if rest.is_empty() => "~".to_string(),
        Some(rest) => format!("~/{}", rest.wire()),
        None => path.wire().into_owned(),
    }
}

/// `path` inside the volume named `volume_name`, by whole names: a path the starter handed
/// over relative to the root reads the same as an absolute one.
fn location_on(volume_name: &str, root: &AppPath, path: &AppPath) -> String {
    let inside = match path.strip_prefix(root) {
        Some(rest) => rest.wire().into_owned(),
        None => path.wire().into_owned(),
    };
    let inside = inside.trim_matches('/');
    if inside.is_empty() {
        volume_name.to_string()
    } else {
        format!("{volume_name}/{inside}")
    }
}

#[cfg(test)]
#[path = "summary_tests.rs"]
mod tests;

//! Drag-out file-promise fulfillment: the plain-Rust service that actually
//! downloads a virtual file (MTP/SMB) to the exact destination Finder chose.
//!
//! This module has NO AppKit dependency. The delegate in [`super::promises`]
//! drives it from the promise operation-queue thread; everything here is plain
//! async Rust that unit tests exercise with no `NSFilePromiseProvider`, no
//! `block2`, and no main-thread runloop. That split is deliberate: all the real
//! logic (volume resolution, streaming, partial-file cleanup, error→friendly
//! mapping) lives here where it's testable; the Objective-C surface stays
//! paper-thin.
//!
//! ## Sequence
//!
//! [`fulfill`] resolves the source volume from the registry, marks it busy for
//! the eject guard, notes the destination as a Cmdr-own write (so dropping a
//! phone photo into `~/Downloads` doesn't pop a spurious "Downloaded …" toast),
//! then streams the bytes:
//!
//! - **File**: `open_read_stream` → `write_from_stream(dest, …)` to the EXACT
//!   Finder-chosen leaf path. Finder uniquifies collisions ("sunset 2.jpg") and
//!   we honor that leaf, never the source basename.
//! - **Folder**: `create_dir` at the dest, then a walk (list → mkdir →
//!   per-file `write_from_stream`). The cross-volume copy engine derives landed
//!   names from source basenames and can't be pointed at a Finder-renamed root,
//!   so the walk is hand-rolled on the same per-file primitive.
//! - **Link in an archive** (`Volume::links_land_last`): made as a link, exactly as
//!   stored, after every file and folder of its dragged item ([`make_links`]). It never
//!   takes a name something already has. ❗ Another item of the drag may still come, so
//!   nothing is ever written where a link stands ([`refuse_a_link`]).
//!
//! ## Cleanup contract (load-bearing)
//!
//! On ANY `Err`, the destination this fulfillment created is removed before the
//! error is returned. The "ANY `Err`" wording matters:
//! `LocalPosixVolume::write_from_stream` self-cleans its partial ONLY on the
//! cancel branch (`ControlFlow::Break`), NOT on a propagated source-read error
//! — and a source-read error (device unplugged mid-stream) is exactly the
//! promise failure mode. So a single-file fulfillment removes the partial dest
//! itself; a folder fulfillment removes the whole tree it created. The dest is
//! a fresh Finder-created path (Finder hands us a brand-new URL it just made),
//! so wholesale removal of what we created never touches pre-existing user
//! content. A place that holds something after all ([`holds_nothing`]) isn't one we
//! created, and stays.
//!
//! ## Main-thread invariant
//!
//! The service NEVER performs synchronous main-thread work. Volume I/O runs on
//! the tokio runtime; `note_pending_write_for_cmdr` is a cheap prefix-scoped
//! mutex (no main-thread hop, usually a no-op since Finder destinations are
//! rarely inside Downloads). The delegate calls `fulfill` from the promise
//! queue thread via `block_on`; if the service hopped synchronously to the main
//! thread there, and the main thread were itself busy or waiting, it would
//! deadlock. It doesn't, by construction — there is no `run_on_main_thread`
//! anywhere below.

use cmdr_fs::app_path::{AppPath, AppPathBuf, ListedFolder, Namer};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::link_walk::{Descending, RootLinks, WalkPath, descend_into, walk_root};
use std::path::{Path, PathBuf};

use crate::file_system::volume::Volume;
use crate::file_system::volume::friendly_error::{ErrorCategory, ListingError, listing_error_from_volume_error};
use crate::file_system::volume::{ChildName, NotAChildName, VolumeError, VolumeReadStream, WriteMode};

use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::staging::StagingTemp;
use cmdr_operation_log::types::OperationId;

/// A drag-out fulfillment failure, carrying the typed [`ListingError`]
/// classification so the delegate can surface a title through the promise
/// completion handler's `NSError` (Finder shows its own alert). The exact
/// title is a native-OS surface (not Cmdr's webview), so we derive a short
/// category-keyed string here rather than crossing IPC to the FE copy.
#[derive(Debug, Clone)]
pub struct FulfillError {
    /// Typed classification (category drives the NSError title).
    pub error: ListingError,
    /// Whether this was a user/system cancellation (app quit, device
    /// disconnect mid-stream surfaces as a read error, not this). The delegate
    /// maps a cancel to a Cancelled-shaped `NSError` so Finder doesn't shout.
    pub cancelled: bool,
}

impl FulfillError {
    /// Builds a `FulfillError` from a `VolumeError` and the destination path
    /// (used for provider-aware classification). The path is the DEST so the
    /// provider detector can pick the destination provider; for a source-read
    /// error the dest is still the most useful path.
    fn from_volume_error(err: &VolumeError, dest: &Path) -> Self {
        let cancelled = matches!(err, VolumeError::Cancelled(_));
        Self {
            error: listing_error_from_volume_error(err, dest),
            cancelled,
        }
    }

    /// Short, native-OS title for the Finder `NSError`. The detailed copy lives
    /// on the FE; Finder only needs a one-line summary, keyed off the category.
    pub fn nserror_title(&self) -> &'static str {
        match self.error.category {
            ErrorCategory::Transient => "Couldn't copy the item right now",
            ErrorCategory::NeedsAction => "Couldn't copy the item",
            ErrorCategory::Serious => "Couldn't copy the item",
        }
    }
}

/// The volume side of a fulfillment, abstracted so unit tests can drive the
/// service without the global `VolumeManager`. Production resolves through
/// [`RegistryResolver`]; tests pass a fixed `InMemoryVolume`. `Send + Sync`
/// because the delegate drives `fulfill` from the promise queue thread.
pub trait VolumeResolver: Send + Sync {
    /// Returns the volume that can serve `source_path` on `volume_id`, or `None`
    /// if it's gone (unmounted / disconnected since the drag started).
    ///
    /// ❗ The PATH is part of the question, not decoration. A dragged item can
    /// live in a namespace a ROUTE serves rather than on the volume the pane
    /// named: inside a `.zip`, or inside a repo's virtual `.git` trees. Resolving
    /// by id alone hands back the parent drive, whose `open_read_stream` then
    /// meets a path with no inode and the promise fails on the drop.
    fn resolve(&self, volume_id: &str, source_path: &AppPath) -> Option<std::sync::Arc<dyn Volume>>;
}

/// Production resolver: the global `VolumeManager`.
pub struct RegistryResolver;

impl VolumeResolver for RegistryResolver {
    fn resolve(&self, volume_id: &str, source_path: &AppPath) -> Option<std::sync::Arc<dyn Volume>> {
        let manager = crate::file_system::volume::manager::get_volume_manager();
        // `resolve_local_only` is the SYNC sibling that routes a local `.zip` and a
        // repo's `.git` snapshots; the async `resolve` would need this trait to be
        // async for the one case it adds (a REMOTE archive parent), whose own
        // `open_read_stream` can't serve an inner path either.
        manager
            .resolve_local_only(volume_id, source_path)
            .volume
            .or_else(|| manager.get(volume_id))
    }
}

/// What a successful fulfillment produced, so the session-summary accounting can
/// split the completion toast by kind ("Copied 2 files and 1 folder.").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FulfillOutcome {
    /// Whether the dragged item was a directory (recursively downloaded) vs a
    /// single file.
    pub is_dir: bool,
    /// The names of the links inside it that didn't come along: nobody could make a link of
    /// one, its name was taken, or the disk holds none. The toast names them.
    pub links_left_out: Vec<String>,
    /// How many files the archive it came from holds that no listing shows (`Volume::unlisted_files`).
    pub unlisted_in_archive: usize,
}

/// Fulfills one dragged item: downloads `source_path` from the volume identified
/// by `source_volume_id` to the exact `dest_path` Finder supplied.
///
/// Marks the source volume busy for the eject guard for the whole transfer
/// (released on every exit via an RAII guard). Returns the resolved
/// [`FulfillOutcome`] (file vs folder) on success; on any failure removes the
/// partial/created destination and returns a [`FulfillError`] carrying friendly
/// copy.
pub async fn fulfill(
    source_volume_id: &str,
    source_path: &AppPath,
    dest_path: &Path,
) -> Result<FulfillOutcome, FulfillError> {
    fulfill_with_resolver(&RegistryResolver, source_volume_id, source_path, dest_path).await
}

/// RAII guard that marks a volume busy on construction and releases it on drop,
/// so the eject guard clears no matter how the fulfillment exits (success,
/// error, or a panic unwinding through the `.await`s).
struct BusyGuard {
    op_id: OperationId,
}

impl BusyGuard {
    fn new(volume_id: &str) -> Self {
        let op_id = OperationId::from_wire(format!("drag-out-{}", uuid::Uuid::new_v4()));
        // Before `install` nothing can be ejected mid-transfer either, so there's
        // nothing to guard.
        if let Ok(engine) = crate::operations_host::operations() {
            engine.register_external_volume_op(&op_id, vec![volume_id.to_string()]);
        }
        Self { op_id }
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        if let Ok(engine) = crate::operations_host::operations() {
            engine.release_external_volume_op(&self.op_id);
        }
    }
}

/// Testable core of [`fulfill`] with an injectable volume resolver.
pub(crate) async fn fulfill_with_resolver(
    resolver: &dyn VolumeResolver,
    source_volume_id: &str,
    source: &AppPath,
    dest_path: &Path,
) -> Result<FulfillOutcome, FulfillError> {
    let Some(volume) = resolver.resolve(source_volume_id, source) else {
        // The source vanished between drag-start and fulfillment.
        let err = VolumeError::DeviceDisconnected(format!("Volume '{source_volume_id}' is no longer available").into());
        return Err(FulfillError::from_volume_error(&err, dest_path));
    };

    // Busy-guard the source for the whole transfer (eject guard). Released on
    // every exit path below via Drop.
    let _busy = BusyGuard::new(source_volume_id);

    // Suppress the downloads watcher for this destination (a no-op unless dest
    // is inside ~/Downloads). Cheap mutex, never a main-thread hop.
    crate::downloads::note_pending_write_for_cmdr(dest_path);

    log::info!(
        target: "drag_out",
        "fulfilling promise: {} {} -> {}",
        source_volume_id,
        LogPrivate::path(&*source.wire()),
        LogPrivate::path(dest_path)
    );

    let is_dir = volume
        .is_directory(source)
        .await
        .map_err(|e| FulfillError::from_volume_error(&e, dest_path))?;

    let result = if is_dir {
        fulfill_directory(volume.as_ref(), source, dest_path).await
    } else {
        fulfill_file(volume.as_ref(), source, dest_path)
            .await
            .map(|()| Vec::new())
    };

    if let Err(ref err) = result {
        log::warn!(
            target: "drag_out",
            "promise fulfillment failed for {} -> {}: {}",
            LogPrivate::path(&*source.wire()),
            LogPrivate::path(dest_path),
            err.nserror_title()
        );
    }
    let links_left_out = result?;
    Ok(FulfillOutcome {
        is_dir,
        links_left_out,
        unlisted_in_archive: volume.unlisted_files(),
    })
}

/// Streams one source file to the EXACT `dest_path`. On any error, removes the
/// partial destination (the local writer leaves it on a read error — see the
/// module-level cleanup contract).
async fn fulfill_file(volume: &dyn Volume, source: &AppPath, dest_path: &Path) -> Result<(), FulfillError> {
    let failed = |e: VolumeError| FulfillError::from_volume_error(&e, dest_path);
    if volume.links_land_last()
        && let Some(target) = volume.read_link_target(source).await.map_err(failed)?
    {
        return replace_placeholder_with_link(dest_path, &target).await.map_err(failed);
    }
    // Before anything of ours is there, so a refusal cleans nothing up: the link is another item's.
    refuse_a_link(dest_path).await.map_err(failed)?;
    let result = stream_one_file(volume, source, dest_path).await;
    if result.is_err() {
        // Best-effort: remove whatever partial landed at the Finder-chosen path.
        let _ = remove_file_best_effort(dest_path).await;
    }
    result
}

/// Refuses a place a link has: writing there would write what it leads to. Finder picks a free
/// name for each dragged item, but it can't know that an item dragged with it is a link, or, on a
/// disk that takes `X` and `x` for one name, that the two meet.
async fn refuse_a_link(dest_path: &Path) -> Result<(), VolumeError> {
    let dest = dest_path.to_path_buf();
    let found = tokio::task::spawn_blocking(move || std::fs::symlink_metadata(&dest)).await;
    match found {
        Ok(Ok(found)) if found.is_symlink() => Err(taken(dest_path)),
        // Nothing there, or a stat that says nothing: the write answers for itself.
        _ => Ok(()),
    }
}

/// The refusal for a place that has something of somebody else's.
fn taken(dest_path: &Path) -> VolumeError {
    VolumeError::AlreadyExists(dest_path.to_string_lossy().into_owned())
}

/// The happy-path stream of one file: open the source reader, write it to the
/// destination, no cleanup (the caller owns cleanup on error).
async fn stream_one_file(volume: &dyn Volume, source: &AppPath, dest_path: &Path) -> Result<(), FulfillError> {
    let size_hint = volume.get_metadata(source).await.ok().and_then(|m| m.size);

    let stream: Box<dyn VolumeReadStream> = volume
        .open_read_stream(source)
        .await
        .map_err(|e| FulfillError::from_volume_error(&e, dest_path))?;
    let size = match size_hint {
        Some(size) => size,
        None => stream
            .total_size()
            .known()
            .ok_or_else(|| FulfillError::from_volume_error(&VolumeError::NotSupported, dest_path))?,
    };

    // No cancel from this path in v1 (Finder owns the gesture, no progress UI);
    // always Continue. App-quit / device-disconnect aborts arrive as the source
    // stream dropping mid-flight or `next_chunk` erroring, handled by cleanup.
    let on_progress = &|_: crate::file_system::volume::StreamWriteProgress| std::ops::ControlFlow::<()>::Continue(());

    write_to_local_dest(dest_path, size, stream, on_progress)
        .await
        .map_err(|e| FulfillError::from_volume_error(&e, dest_path))?;
    Ok(())
}

/// Writes a source stream to a LOCAL destination path. The destination is
/// always a local FS path (Finder hands us a `file://` URL on the user's disk),
/// so we resolve through the local-FS write primitive directly rather than the
/// VolumeManager: the dest "volume" is whatever local disk Finder picked, and
/// `LocalVolume` rooted at `/` writes to any absolute local path.
async fn write_to_local_dest(
    dest_path: &Path,
    size: u64,
    stream: Box<dyn VolumeReadStream>,
    on_progress: &(dyn Fn(crate::file_system::volume::StreamWriteProgress) -> std::ops::ControlFlow<()> + Sync),
) -> Result<u64, VolumeError> {
    refuse_a_link(dest_path).await?;
    let (local, dest) = local_dest(dest_path)?;
    // Finder created `dest_path` as a placeholder for us to fill, so it's ours
    // to replace.
    let written = local
        .write_from_stream(
            &dest,
            WriteMode::CreateOrReplace,
            crate::file_system::volume::StreamLength::Known(size),
            stream,
            on_progress,
        )
        .await?;
    // The file's device barrier before Finder hears it's done: the write only
    // handed it to the drive (`Volume::flush_writes`).
    local.flush_writes().await?;
    Ok(written.bytes)
}

/// This computer's disk, and `dest_path` as it spells it.
fn local_dest(dest_path: &Path) -> Result<(cmdr_local::LocalVolume, AppPathBuf), VolumeError> {
    let local = cmdr_local::LocalVolume::local_folder("Local", PathBuf::from("/"), crate::volume_host::host());
    // Finder's placeholder is a native path this host reported: its native door.
    let dest = AppPathBuf::from_native(dest_path).map_err(|why| VolumeError::IoError {
        message: format!("Finder's destination is no app path: {why}").into(),
        raw_os_error: None,
    })?;
    Ok((local, dest))
}

/// Recursively downloads a source directory into the Finder-created `dest_path`.
///
/// Creates the dest dir, then walks the source (list → mkdir per subdir →
/// per-file stream). On any error, removes the ENTIRE created tree
/// (`remove_dir_all`): the dest is a freshly Finder-created directory
/// ([`holds_nothing`] asks), so wholesale removal of what we created can't touch
/// pre-existing user content.
async fn fulfill_directory(
    volume: &dyn Volume,
    source: &AppPath,
    dest_path: &Path,
) -> Result<Vec<String>, FulfillError> {
    let is_fresh = holds_nothing(dest_path).await;
    let result = populate_directory(volume, source, dest_path).await;
    if result.is_err() && is_fresh {
        let _ = remove_dir_all_best_effort(dest_path).await;
    }
    result
}

/// Whether `dest_path` is a new folder's place: nothing there, or an empty folder. Anything else is
/// another dragged item's, under a name this disk takes for the same, or a link, and a failure
/// leaves it alone.
async fn holds_nothing(dest_path: &Path) -> bool {
    let dest = dest_path.to_path_buf();
    tokio::task::spawn_blocking(move || match std::fs::symlink_metadata(&dest) {
        Ok(found) => {
            found.is_dir() && cmdr_fs::dir_read::read_dir(&dest).is_ok_and(|mut inside| inside.next().is_none())
        }
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    })
    .await
    .unwrap_or(false)
}

/// The happy-path populate. No cleanup (the caller removes the whole created
/// tree on error).
///
/// The folders the walk is inside live on a `Vec`, outermost first, and one
/// loop runs them all, depth first in listing order: ❌ never a future per level.
/// This polls on the promise queue's own thread (`block_on`), a GCD thread with
/// a 512 KiB stack, which a future per level overflowed on a deep enough folder
/// (#1541). Every folder it descends asks `cmdr_fs::volume::link_walk` first, as
/// the copy walk does: a listing's `is_directory` follows links on some backends
/// (a Samba share lists `loop -> ..` as a plain folder), and following one back
/// up its own path would write the same folder into Finder's again and again. A
/// folder that leads back up is left out, with nothing created for it.
///
/// Each listed name joins twice: under the SOURCE folder as an app name (the volume's own
/// spelling, so a name holding an escape reaches the volume as itself), and under the
/// Finder-side folder as the native name it decodes to (`AppName::to_native`, once spelled in
/// this disk's alphabet: a share's differs), ❌ never its app text handed to `std::path`.
///
/// An archive's links wait until the walk is over ([`make_links`]); returned are the names of
/// the ones that stayed out.
async fn populate_directory(
    volume: &dyn Volume,
    source: &AppPath,
    dest_path: &Path,
) -> Result<Vec<String>, FulfillError> {
    let mut walk = DragWalk {
        volume,
        root: None,
        root_links: RootLinks::default(),
    };
    let mut inside: Vec<DragFolder> = Vec::new();
    let links_wait = volume.links_land_last();
    let mut waiting: Vec<WaitingLink> = Vec::new();
    let mut opening = Some(FolderToOpen {
        source: source.to_owned(),
        dest: dest_path.to_path_buf(),
        reached: Reached::Root,
    });
    loop {
        if let Some(next) = opening.take()
            && let Some(folder) = walk.open(next).await?
        {
            inside.push(folder);
        }
        let Some(folder) = inside.last_mut() else {
            return make_links(volume, waiting).await;
        };
        let Some(entry) = folder.entries.next() else {
            inside.pop();
            continue;
        };
        // ❗ The phone or server named this child: `../x` or `/x` joined raw
        // would write outside the folder Finder made.
        let refused =
            || FulfillError::from_volume_error(&NotAChildName(entry.name.wire().into_owned()).into(), &folder.dest);
        let name = entry.name.as_app_name();
        let child_source = ListedFolder::new(&folder.source).join(name).map_err(|_| refused())?;
        let native_name = name.respelled_for(Namer::HOST).to_native().map_err(|_| refused())?;
        let child_dest = ChildName::new(&native_name).map_err(|_| refused())?.under(&folder.dest);
        if links_wait && entry.is_symlink {
            waiting.push(WaitingLink {
                source: child_source,
                dest: child_dest,
            });
        } else if entry.is_directory {
            opening = Some(FolderToOpen {
                source: child_source,
                dest: child_dest,
                reached: Reached::Below {
                    parent: folder.path.clone(),
                    marked_link: entry.is_symlink,
                },
            });
        } else {
            stream_one_file(volume, &child_source, &child_dest).await?;
        }
    }
}

/// A link of an archive, waiting for every file and folder of the drag to be in place.
struct WaitingLink {
    source: AppPathBuf,
    dest: PathBuf,
}

/// Makes the links a dragged archive folder holds, the last thing the drag does: ❗ nothing is
/// written, dated, or made inside the folder afterwards, so nothing can go through one.
///
/// Each is made at its own name, which the OS refuses when anything has it (another entry, or
/// one the disk spells the same), so a link never takes a file's or a folder's place. One that
/// can't be made stays out, and its name comes back. A read the archive itself fails ends the
/// drag, like a file's.
async fn make_links(volume: &dyn Volume, waiting: Vec<WaitingLink>) -> Result<Vec<String>, FulfillError> {
    let mut left_out = Vec::new();
    for WaitingLink { source, dest } in waiting {
        let made = match volume.read_link_target(&source).await {
            Ok(Some(target)) => make_link(&dest, &target).await,
            Ok(None) => Err(VolumeError::NotSupported),
            Err(e @ VolumeError::NoContent(_)) => Err(e),
            Err(e) => return Err(FulfillError::from_volume_error(&e, &dest)),
        };
        if let Err(why) = made {
            log::info!(
                target: "drag_out",
                "leaving out the link {}: {}",
                LogPrivate::path(&source),
                cmdr_fs::log_error::LogError(&why)
            );
            left_out.extend(dest.file_name().map(|name| name.to_string_lossy().into_owned()));
        }
    }
    Ok(left_out)
}

/// Makes a link at `dest`, which must be free, holding `target` exactly as given.
async fn make_link(dest: &Path, target: &Path) -> Result<(), VolumeError> {
    let (local, dest) = local_dest(dest)?;
    local.create_symlink(&dest, target).await
}

/// Puts a link where Finder left its placeholder for one dragged link: made beside it, then
/// renamed over it, so the placeholder is replaced and never followed. ❗ Only a placeholder, an
/// empty file: a file with something in it is another dragged item's, under a name this disk
/// takes for the same.
async fn replace_placeholder_with_link(dest_path: &Path, target: &Path) -> Result<(), VolumeError> {
    let at = dest_path.to_path_buf();
    let is_free = tokio::task::spawn_blocking(move || match std::fs::symlink_metadata(&at) {
        Ok(found) => found.is_file() && found.len() == 0,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    })
    .await
    .unwrap_or(false);
    if !is_free {
        return Err(taken(dest_path));
    }
    let staged = StagingTemp::mint(dest_path, None);
    if let Err(e) = make_link(staged.path(), target).await {
        // The placeholder goes, as for a file that never came.
        let _ = remove_file_best_effort(dest_path).await;
        return Err(e);
    }
    let (from, to) = (staged.path().to_path_buf(), dest_path.to_path_buf());
    let renamed = tokio::task::spawn_blocking(move || std::fs::rename(&from, &to))
        .await
        .unwrap_or_else(|e| Err(std::io::Error::other(e)));
    if let Err(e) = renamed {
        let _ = remove_file_best_effort(staged.path()).await;
        return Err(VolumeError::from_io_at(&e, dest_path));
    }
    Ok(())
}

/// What every folder of one drag-out walk reads.
struct DragWalk<'v> {
    volume: &'v dyn Volume,
    /// The walk's root as the volume spells it, once its folder is open.
    root: Option<AppPathBuf>,
    root_links: RootLinks,
}

/// A source folder the walk is about to open, and the Finder-side folder it fills.
struct FolderToOpen {
    source: AppPathBuf,
    dest: PathBuf,
    reached: Reached,
}

/// How the walk got to a folder: it's the root, or a child its parent listed.
enum Reached {
    Root,
    Below {
        parent: WalkPath,
        /// The parent's listing called it a link.
        marked_link: bool,
    },
}

/// One folder the walk is inside: what is left of its listing, and where it sits.
struct DragFolder {
    source: AppPathBuf,
    dest: PathBuf,
    path: WalkPath,
    entries: std::vec::IntoIter<FileEntry>,
}

impl DragWalk<'_> {
    /// Asks whether to go into `folder` (`None`: it leads back up the walk's
    /// path, so it's left out), then creates its Finder-side folder and lists it.
    async fn open(&mut self, folder: FolderToOpen) -> Result<Option<DragFolder>, FulfillError> {
        let FolderToOpen { source, dest, reached } = folder;
        let path = match reached {
            Reached::Below { parent, marked_link } => {
                let root = self.root.as_ref().expect("the root opens before any folder below it");
                let descending = descend_into(
                    self.volume,
                    &source,
                    marked_link,
                    None,
                    &parent,
                    root,
                    &mut self.root_links,
                )
                .await
                .map_err(|e| FulfillError::from_volume_error(&e, &dest))?;
                match descending {
                    Descending::Into(path) => path,
                    Descending::LoopsBack => {
                        log::info!(
                            target: "drag_out",
                            "leaving out {}, a link back to a folder this drag is already inside",
                            LogPrivate::path(&source)
                        );
                        return Ok(None);
                    }
                }
            }
            Reached::Root => {
                let path = walk_root(self.volume, &source).await;
                self.root = Some(source.clone());
                path
            }
        };
        create_local_dir(&dest)
            .await
            .map_err(|e| FulfillError::from_volume_error(&e, &dest))?;
        let entries = self
            .volume
            .list_directory(&source, None)
            .await
            .map_err(|e| FulfillError::from_volume_error(&e, &dest))?;
        Ok(Some(DragFolder {
            source,
            dest,
            path,
            entries: entries.into_iter(),
        }))
    }
}

/// Creates a single local directory (the dest tree's leaf-by-leaf mkdir). One that's there
/// already is fine (Finder's own, or one an earlier folder made whose name this disk takes for
/// the same), ❌ never a link to one, which would take everything inside out of the tree.
async fn create_local_dir(dest_path: &Path) -> Result<(), VolumeError> {
    let dest = dest_path.to_path_buf();
    let dest_for_error = dest.clone();
    tokio::task::spawn_blocking(move || match std::fs::create_dir(&dest) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => match std::fs::symlink_metadata(&dest) {
            Ok(found) if found.is_dir() => Ok(()),
            _ => Err(e),
        },
        made => made,
    })
    .await
    .map_err(|e| VolumeError::IoError {
        message: e.to_string().into(),
        raw_os_error: None,
    })?
    .map_err(|e| VolumeError::from_io_at(&e, &dest_for_error))
}

/// Best-effort removal of a partial destination file. Never fails the caller.
async fn remove_file_best_effort(dest_path: &Path) -> std::io::Result<()> {
    let dest = dest_path.to_path_buf();
    match tokio::task::spawn_blocking(move || std::fs::remove_file(&dest)).await {
        Ok(r) => r,
        Err(_) => Ok(()),
    }
}

/// Best-effort removal of the entire created destination tree. Safe because the
/// dest is a fresh Finder-created directory (no pre-existing user content).
async fn remove_dir_all_best_effort(dest_path: &Path) -> std::io::Result<()> {
    let dest = dest_path.to_path_buf();
    match tokio::task::spawn_blocking(move || cmdr_fs::dir_read::remove_dir_all(&dest)).await {
        Ok(r) => r,
        Err(_) => Ok(()),
    }
}

#[cfg(test)]
#[path = "fulfillment_test.rs"]
mod tests;

#[cfg(test)]
#[path = "fulfillment_walk_test.rs"]
mod walk_tests;

#[cfg(test)]
#[path = "fulfillment_links_test.rs"]
mod links_tests;

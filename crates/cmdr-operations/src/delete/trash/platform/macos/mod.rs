//! macOS: `NSFileManager.trashItemAtURL`, one Trash per volume, and the fallback
//! routes for a cloud drive that refuses it (`carbon.rs`, `provider_trash.rs`,
//! `finder.rs`; the order is `../../routes.rs`, cmdr-reports#164, #166).

use cmdr_fs::disk as fs;
use std::path::{Path, PathBuf};

use super::super::super::super::mutation_error::MutationError;
use super::super::super::super::types::{FolderWriteBlock, TrashRefusalKind};
use super::super::{FinderFallback, StickyFacts, sticky_rule_refuses};
use super::PersonWait;
use super::routes::{
    DriveTrash, RefusalFacts, TrashRoute, fallback_routes, first_that_lands, trash_folder_refuses_writes,
};
use crate::local_disk::{RemovalProbe, is_on_own_disk, removal_probe};
use crate::trash_landing::TrashLanding;

/// `trashItemAtURL` reports where each item landed (`reversibility.rs`).
pub(crate) const REPORTS_WHERE_IT_LANDS: bool = true;

mod carbon;
mod finder;
mod provider_trash;

/// Moves `path` to its Trash, through `trashItemAtURL` first and, for a cloud-drive
/// item it refused, through the fallback routes (`routes::fallback_routes`).
///
/// Returns the item's **in-trash location** (`At` on macOS, where every route
/// reports it): the journal records it as the trash row's dest so a later restore
/// knows where the OS put the item (the trash rollback depends on it). `Unreported`
/// means "trashed, but no restore location recorded" (the rare case a route
/// omitted it).
///
/// Uses `symlink_metadata()` for existence checks so dangling symlinks
/// are handled correctly (the link itself exists even if its target doesn't).
///
/// The macOS in-trash URL comes from `trashItemAtURL:resultingItemURL:error:`,
/// which populates the out-param with the final URL inside the user's Trash
/// (verified on macOS 15, live trash of a temp file returns a `~/.Trash/…` path,
/// 2026-07-10). NSFileManager may de-duplicate the name (`file 2.txt`) if the
/// Trash already holds one, so the returned location is the authoritative one.
pub(crate) fn move_to_trash_with(
    path: &Path,
    finder_fallback: FinderFallback,
    person: &dyn PersonWait,
) -> Result<TrashLanding, MutationError> {
    use objc2::rc::{Retained, autoreleasepool};
    use objc2_foundation::{NSFileManager, NSString, NSURL};

    let Ok(meta) = fs::symlink_metadata(path) else {
        return Err(MutationError::NotFound {
            path: crate::wire_paths::engine_text(path),
        });
    };

    // Every route may meet a dataless item or folder; a process launched from a
    // shell that turned materialization off would get `EDEADLK` there (`carbon.rs`).
    let _materialize = carbon::MaterializeDataless::on();

    // Drain autoreleased ObjC objects (NSURL, NSString, NSFileManager internals).
    // Called from spawn_blocking threads that lack AppKit's autorelease pool.
    let first = autoreleasepool(|_| {
        let path_str = path.to_string_lossy();
        let ns_path = NSString::from_str(&path_str);
        let url = NSURL::fileURLWithPath(&ns_path);
        let file_manager = NSFileManager::defaultManager();

        // Capture resultingItemURL (the final location inside Trash) so the
        // journal can record where to restore from (the trash rollback).
        let mut resulting: Option<Retained<NSURL>> = None;
        file_manager
            .trashItemAtURL_resultingItemURL_error(&url, Some(&mut resulting))
            .map(|()| resulting.and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string())))
            // The words are the user's, but the codes (the underlying one most of
            // all) are what a report needs to tell two refusals with the same
            // sentence apart (cmdr-reports#104).
            .map_err(|e| (classify_trash_refusal(&e), error_codes(&e), e.to_string()))
    });

    let (first_reason, codes, detail) = match first {
        Ok(in_trash) => return Ok(landed(in_trash)),
        Err(refusal) => refusal,
    };

    let holding = super::super::super::cloud_trash::platform::cloud_drive_holding(path);
    let in_cloud_drive = holding.is_some();
    let facts = RefusalFacts {
        first: first_reason,
        drive: holding.as_ref().map(drive_trash),
        // The `lstat` from before the refusal: `trashItemAtURL` is atomic, so it still holds.
        online_only: super::super::super::cloud_trash::metadata_is_online_only(&meta),
        locked: crate::error_classification::is_locked_item(path),
        symlink: meta.file_type().is_symlink(),
    };
    let routes = fallback_routes(facts, finder_fallback);
    let drive_root = holding.as_ref().map(|holding| holding.root.as_path());
    let refusals = match first_that_lands(&routes, |route| attempt(route, path, drive_root, person)) {
        Ok((in_trash, route)) => {
            // Which route a cloud trash took is what a report needs to tell the
            // fallbacks' health apart; numbers and names only, never the path.
            log::info!(
                target: "trash",
                "trashItemAtURL refused a cloud-drive item ({codes}); {} took it",
                // allowed-log-private: a trash route's fixed API name, never the user's
                route.log_name()
            );
            return Ok(landed(in_trash));
        }
        Err(refusals) => refusals,
    };

    let finder_denied = refusals
        .iter()
        .any(|(_, refusal)| *refusal == RouteRefusal::Finder(finder::FinderRefusal::AutomationDenied));
    let reason = if finder_denied {
        TrashRefusalKind::FinderNotAllowed
    } else {
        refine_permission_refusal(path, first_reason, in_cloud_drive)
    };
    let mut codes = codes;
    for (route, refusal) in &refusals {
        codes.push_str(&format!("; {} {}", route.log_name(), refusal.code()));
    }
    if !refusals.is_empty() {
        log::info!(target: "trash", "every trash route refused a cloud-drive item: {codes}");
    }
    Err(MutationError::TrashRefused {
        reason,
        detail,
        codes: Some(codes),
    })
}

/// A fallback route's refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RouteRefusal {
    Carbon(carbon::CarbonRefusal),
    ProviderTrash(provider_trash::ProviderTrashRefusal),
    Finder(finder::FinderRefusal),
}

impl RouteRefusal {
    fn code(self) -> String {
        match self {
            Self::Carbon(refusal) => refusal.code(),
            Self::ProviderTrash(refusal) => refusal.code(),
            Self::Finder(refusal) => refusal.code(),
        }
    }
}

/// One fallback route's attempt. `drive_root` is the root of the cloud drive holding
/// the item, whose trash the provider-trash route uses.
fn attempt(
    route: TrashRoute,
    path: &Path,
    drive_root: Option<&Path>,
    person: &dyn PersonWait,
) -> Result<Option<PathBuf>, RouteRefusal> {
    match route {
        TrashRoute::CarbonCore => carbon::move_to_trash(path).map_err(RouteRefusal::Carbon),
        TrashRoute::ProviderTrash => match drive_root {
            Some(root) => provider_trash::move_to_trash(path, root).map_err(RouteRefusal::ProviderTrash),
            None => Err(RouteRefusal::ProviderTrash(
                provider_trash::ProviderTrashRefusal::NoTrashFolder,
            )),
        },
        TrashRoute::Finder => finder::move_to_trash(path, person).map_err(RouteRefusal::Finder),
    }
}

/// The in-trash location a route reported, noted for the tests' cleanup.
fn landed(in_trash: Option<PathBuf>) -> TrashLanding {
    #[cfg(any(test, feature = "testing"))]
    if let Some(landed) = &in_trash {
        crate::testing::note_trashed(landed);
    }
    TrashLanding::reported(in_trash)
}

/// Which trash the known cloud drive holding an item keeps. The drive comes from
/// the online-only routing's own lookup (`cloud_trash::platform::cloud_drive_holding`,
/// iCloud Drive included), ❌ never a second one.
fn drive_trash(holding: &super::super::super::cloud_trash::platform::DriveHolding) -> DriveTrash {
    if holding.provider.keeps_a_synced_trash() {
        DriveTrash::Synced
    } else {
        DriveTrash::MacTrash
    }
}

/// Read an `NSError` from `trashItemAtURL` as a [`TrashRefusalKind`].
///
/// ❗ Domain plus code, ❌ never the message. `localizedDescription` is written for
/// the user, ships in the user's language, and Apple rewords it between releases;
/// classifying on it means the dialog silently stops offering the right next step
/// for everyone who isn't running English. `error-string-match` enforces this.
///
/// The codes are Foundation's `NSCocoaErrorDomain` constants (`NSFileReadNoPermissionError`
/// 257, `NSFileWriteNoPermissionError` 513, `NSFeatureUnsupportedError` 3328), which
/// are ABI-stable and documented; objc2 doesn't re-export them, so they're spelled
/// here with their names. (Verified against Foundation's `FoundationErrors.h` on
/// macOS 27.0, 2026-09-16.)
fn classify_trash_refusal(error: &objc2_foundation::NSError) -> TrashRefusalKind {
    const NS_FILE_READ_NO_PERMISSION: isize = 257;
    const NS_FILE_WRITE_NO_PERMISSION: isize = 513;
    const NS_FEATURE_UNSUPPORTED: isize = 3328;
    const EPERM: isize = 1;
    const EACCES: isize = 13;

    let domain = error.domain().to_string();
    let code = error.code();
    match domain.as_str() {
        "NSCocoaErrorDomain" => match code {
            NS_FILE_READ_NO_PERMISSION | NS_FILE_WRITE_NO_PERMISSION => TrashRefusalKind::NotPermitted,
            NS_FEATURE_UNSUPPORTED => TrashRefusalKind::NoTrashForVolume,
            _ => TrashRefusalKind::Other,
        },
        "NSPOSIXErrorDomain" => match code {
            EPERM | EACCES => TrashRefusalKind::NotPermitted,
            _ => TrashRefusalKind::Other,
        },
        _ => TrashRefusalKind::Other,
    }
}

/// An `NSError`'s domain and code, then each `NSUnderlyingErrorKey` below it, as
/// `NSCocoaErrorDomain 513 < NSOSStatusErrorDomain -5000`. Capped at four levels
/// so a cyclic or very deep chain can't run away.
fn error_codes(error: &objc2_foundation::NSError) -> String {
    use objc2::Message;
    use objc2_foundation::{NSError, NSUnderlyingErrorKey};

    // SAFETY: `NSUnderlyingErrorKey` is an immutable `NSString` constant Foundation
    // exports and initializes before any code of ours runs.
    let key = unsafe { NSUnderlyingErrorKey };
    let mut codes = Vec::new();
    let mut current = Some(error.retain());
    while let Some(level) = current.take() {
        codes.push(format!("{} {}", level.domain(), level.code()));
        if codes.len() == 4 {
            break;
        }
        current = level
            .userInfo()
            .objectForKey(key)
            .and_then(|underlying| underlying.downcast::<NSError>().ok());
    }
    codes.join(" < ")
}

/// Narrow a [`TrashRefusalKind::NotPermitted`] down to what the item, its folder,
/// and its Trash say about themselves, since the `NSError` can't: each of these
/// refuses as 513, the same code a spot behind macOS's privacy protection gives.
/// None is a grant away, so each gets its own advice. Asked right after the
/// refusal: `trashItemAtURL` is atomic, so the item is still where it was.
///
/// A cloud-drive item every route refused reads as `CloudDriveRefused` once the
/// item and its folder are cleared, ahead of the Trash check: `fileproviderd`
/// refuses for the app, not for the Trash, and the Trash it names often doesn't
/// exist (cmdr-reports#164). That covers `NoTrashForVolume` too, which a File
/// Provider answers from run to run for the same item.
///
/// A folder that takes no writes from us can't move to another parent, and a `chmod 0555` one of ours
/// refuses with 513 over `NSOSStatusErrorDomain -5000`, while a `0444` file moves and a `0555` folder
/// inside a writable one moves along (verified on macOS 27.2.1, 2026-12-17).
///
/// (verified on macOS 27.0 with `trashItemAtURL`: a `chflags uchg` file and a file
/// in a `0555` folder, 2026-10-14; a root-owned file in `/private/tmp` and a file
/// on a disk image whose `.Trashes/<uid>` is `0500`, both 513 over
/// `NSOSStatusErrorDomain -5000`, 2026-11-10. `NSWorkspace.recycleURLs` refuses
/// both of the latter with the same 513, so it's no fallback.)
fn refine_permission_refusal(path: &Path, reason: TrashRefusalKind, in_cloud_drive: bool) -> TrashRefusalKind {
    use crate::error_classification::is_locked_item;
    use crate::local_disk::folder_removal_probe;
    use crate::validation::folder_write_refusal;

    let cloud_shaped = in_cloud_drive && reason == TrashRefusalKind::NoTrashForVolume;
    if reason != TrashRefusalKind::NotPermitted && !cloud_shaped {
        return reason;
    }
    if is_locked_item(path) {
        return TrashRefusalKind::Locked;
    }
    if let Some(folder) = path.parent() {
        // Both: an entry can deny taking items out of a folder that takes new ones.
        let keeps_its_items = matches!(folder_removal_probe(folder), RemovalProbe::Refused(_));
        if folder_write_refusal(folder).is_some() || keeps_its_items {
            return TrashRefusalKind::FolderNotWritable;
        }
        if sticky_folder_keeps_it(path, folder) {
            return TrashRefusalKind::OwnedByAnotherUser;
        }
    }
    // Only the item itself: a folder like this INSIDE it moves along fine.
    match crate::delete::unwritable_folders::write_block_at(path) {
        Some(FolderWriteBlock::OwnedByAnotherUser) => return TrashRefusalKind::FolderOwnedByAnotherUser,
        Some(FolderWriteBlock::ReadOnly) => return TrashRefusalKind::FolderReadOnly,
        // A lock is asked about above, by the item's own flag.
        Some(FolderWriteBlock::Locked) | None => {}
    }
    if in_cloud_drive {
        return TrashRefusalKind::CloudDriveRefused;
    }
    // ❗ Only a Trash that EXISTS and refuses us: a missing one (errno 2) is no
    // permission problem, and calling it one sent people off to repair a Trash that
    // was fine (`routes::trash_folder_refuses_writes`).
    if trash_dir_for_path(path).is_some_and(|trash| trash_folder_refuses_writes(folder_write_refusal(&trash))) {
        return TrashRefusalKind::TrashNotWritable;
    }
    if denies_deleting_it(path) {
        return TrashRefusalKind::ProtectedFromDeletion;
    }
    // Nothing explains it, so the log says what the item looks like: the next report then tells an
    // app macOS keeps other apps from changing (App Management) from a place behind its privacy
    // protection, or from a case nobody has met.
    log::info!(
        target: "trash",
        "nothing about the item explains the refusal: {}",
        // allowed-log-private: numbers and yes or no about the item, never its name or path
        refused_item_facts(path)
    );
    reason
}

/// Whether an access control entry ON THE ITEM denies us deleting it: macOS puts one on its standard
/// folders (`~/Public/Drop Box`, `~/Documents`). Asked once the folder, its sticky bit, and a lock are
/// ruled out, which the same question answers no for. Our own disks only: a server's no can be about
/// anything.
///
/// (verified on macOS 27.2.1: `~/Public/Drop Box` passes `access(W_OK)` and answers `EACCES` here; a
/// folder with `chmod +a "everyone deny delete"` does too, and `trashItemAtURL` refuses it with 513
/// over `NSOSStatusErrorDomain -5000`, 2026-12-27.)
fn denies_deleting_it(path: &Path) -> bool {
    removal_probe(path) == RemovalProbe::Refused(libc::EACCES) && is_on_own_disk(path)
}

/// What a refused item and its folder say about themselves, as log text: numbers and yes or no, ❌ never
/// a name or a path.
fn refused_item_facts(path: &Path) -> String {
    use std::os::macos::fs::MetadataExt as _;
    use std::os::unix::fs::MetadataExt as _;

    let of = |path: &Path| match fs::symlink_metadata(path) {
        Ok(meta) => {
            let kind = match (meta.is_symlink(), meta.is_dir()) {
                (true, _) => "link",
                (_, true) => "folder",
                _ => "file",
            };
            let (owner, mode, flags) = (meta.uid(), meta.mode() & 0o7777, meta.st_flags());
            format!("kind={kind} owner_uid={owner} mode={mode:o} flags={flags:#x}")
        }
        Err(error) => format!("unreadable (errno {})", error.raw_os_error().unwrap_or(0)),
    };
    // SAFETY: `geteuid` takes no arguments, touches no memory of ours, and can't fail.
    let euid = unsafe { libc::geteuid() };
    let is_app = path.extension().is_some_and(|extension| extension == "app");
    let folder = path.parent().map_or_else(|| "none".to_string(), of);
    format!("euid={euid} app={is_app} item[{}] folder[{folder}]", of(path))
}

/// Whether `folder` is sticky and keeps `item` from us: a sticky folder lets only
/// the item's owner, the folder's owner, or root move an item out, however
/// writable the folder is.
pub(in super::super) fn trash_folder_facts(trash: &Path) -> String {
    use std::os::macos::fs::MetadataExt as _;
    use std::os::unix::fs::MetadataExt;

    let meta = match fs::symlink_metadata(trash) {
        Ok(meta) => meta,
        Err(error) => {
            return match error.raw_os_error() {
                Some(errno) => format!("unreadable (errno {errno})"),
                None => "unreadable".to_string(),
            };
        }
    };
    // The boot volume's is `~/.Trash`; any other volume's is `.Trashes/<uid>`.
    let kind = if trash.file_name().is_some_and(|name| name == ".Trash") {
        "home"
    } else {
        "volume"
    };
    // SAFETY: `geteuid` takes no arguments, touches no memory of ours, and can't fail.
    let euid = unsafe { libc::geteuid() };
    format!(
        "kind={kind} owner_uid={} euid={euid} mode={:o} symlink={} flags={:#x}",
        meta.uid(),
        meta.mode() & 0o7777,
        meta.file_type().is_symlink(),
        meta.st_flags(),
    )
}

fn sticky_folder_keeps_it(item: &Path, folder: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;

    let (Ok(item_meta), Ok(folder_meta)) = (fs::symlink_metadata(item), fs::metadata(folder)) else {
        return false;
    };
    // SAFETY: `geteuid` takes no arguments, touches no memory of ours, and can't fail.
    let euid = unsafe { libc::geteuid() };
    sticky_rule_refuses(StickyFacts {
        folder_mode: folder_meta.mode(),
        folder_owner: folder_meta.uid(),
        item_owner: item_meta.uid(),
        us: euid,
    })
}
/// The trash directory that holds items trashed from `path`'s volume.
///
/// macOS keeps ONE trash per volume, so there is no single answer: the boot
/// volume's is `~/.Trash`, and every other mounted volume gets its own
/// `<mount point>/.Trashes/<uid>`. Rather than reconstruct that from `statfs` +
/// `getuid`, this asks Cocoa the same question the trash move itself asks, via
/// `URLForDirectory:inDomain:appropriateForURL:create:`, so an unusual mount
/// (a disk image, a synthetic firmlink, a volume with trash turned off) answers
/// for itself instead of against our guess. `create: false` keeps this a pure
/// lookup: a volume nobody has trashed anything to yet has no trash directory,
/// and that answers `None` rather than quietly creating one.
///
/// `None` also covers a volume with no trash at all (FAT32, SMB), which is why
/// callers treat it as "nowhere to go", never as a failure.
///
/// **Gotcha**: `appropriateForURL:` answers only for a path that EXISTS — it
/// resolves the URL's volume, and a missing path has none. The question is asked
/// about paths that are routinely gone by then (the item the user just trashed is
/// no longer where it was), so this walks up to the nearest existing ancestor,
/// which sits on the same volume and gives the same trash. Without the walk, "Go
/// to trash" would answer `None` in exactly the case it exists for.
///
/// (verified on macOS 15: the boot volume answers `~/.Trash` and a mounted
/// USB volume answers `/Volumes/<name>/.Trashes/501`; a nonexistent path answers
/// an error until it's resolved against a live ancestor, 2026-08-27.)
pub fn trash_dir_for_path(path: &Path) -> Option<PathBuf> {
    use objc2::rc::autoreleasepool;
    use objc2_foundation::{NSFileManager, NSSearchPathDirectory, NSSearchPathDomainMask, NSString, NSURL};

    let anchor = path.ancestors().find(|p| fs::symlink_metadata(p).is_ok())?;

    autoreleasepool(|_| {
        let path_str = anchor.to_string_lossy();
        let ns_path = NSString::from_str(&path_str);
        let url = NSURL::fileURLWithPath(&ns_path);
        let file_manager = NSFileManager::defaultManager();

        let trash_url = file_manager
            .URLForDirectory_inDomain_appropriateForURL_create_error(
                NSSearchPathDirectory::TrashDirectory,
                NSSearchPathDomainMask::UserDomainMask,
                Some(&url),
                false,
            )
            .ok()?;
        trash_url.path().map(|p| PathBuf::from(p.to_string()))
    })
}

/// Nothing to tidy: the Trash keeps no record beside an item.
pub(crate) fn forget_restored(_in_trash: &Path) {}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

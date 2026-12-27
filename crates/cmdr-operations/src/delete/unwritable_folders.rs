//! What a delete couldn't remove, found before it removes anything.
//!
//! Taking an item out of a folder needs write access to that folder, so a permanent delete stops at the
//! first non-empty folder without it, with every file it met before already gone. The delete preview
//! names the picked items holding such a folder or a locked item, and both walkers ask again right before they remove
//! anything ([`refuse_what_cannot_go`]), so the delete refuses whole.
//!
//! The trash asks the same question about the item itself: moving a folder to another parent rewrites
//! its `..` entry, which needs write access to the folder (`trash/platform/macos/mod.rs`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::Volume;

use crate::local_disk::{ASKS_BEFORE_REMOVING, RemovalProbe, has_owner_lock, is_on_own_disk, removal_probe};
use crate::state::WriteOperationState;
use crate::types::{BlockedDeleteSource, FolderWriteBlock, WriteOperationError};
use crate::validation::folder_write_refusal;

/// What the rule looks at, as plain values, so it's testable without a second account on the machine.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FolderFacts {
    /// A real folder, ❌ not a link to one.
    pub is_dir: bool,
    /// The code `access(W_OK)` refused with, `None` where it allowed.
    pub refused: Option<i32>,
    /// Our own account owns it.
    pub ours: bool,
}

/// Why nothing can be taken out of a folder, or `None` for one that takes changes.
///
/// ❗ Only a permission refusal (`EACCES`) is the owner's or the mode's doing. A locked folder answers
/// `EPERM` and a read-only disk `EROFS`, and each has a refusal of its own that says more.
pub(crate) fn write_block(facts: FolderFacts) -> Option<FolderWriteBlock> {
    const EACCES: i32 = 13;
    if !facts.is_dir || facts.refused != Some(EACCES) {
        return None;
    }
    Some(if facts.ours {
        FolderWriteBlock::ReadOnly
    } else {
        FolderWriteBlock::OwnedByAnotherUser
    })
}

/// [`write_block`] of the folder at `path`, links not followed. `None` on Windows, where a folder's own
/// permissions don't decide a delete in it (`local_disk::is_ours`), so refusing by them would stop deletes
/// that work. Blocking.
pub(crate) fn write_block_at(path: &Path) -> Option<FolderWriteBlock> {
    // Nearly every folder ends here, on one `access`.
    let refused = folder_write_refusal(path)?;
    let meta = cmdr_fs::disk::symlink_metadata(path).ok()?;
    write_block(FolderFacts {
        is_dir: meta.is_dir(),
        refused: Some(refused),
        ours: crate::local_disk::is_ours(path)?,
    })
}

/// How the check asks the OS, so a test can answer for it.
struct Ask<'a> {
    /// What the OS would refuse to remove the item with, if it can be asked about one item.
    item: &'a dyn Fn(&Path) -> RemovalProbe,
    /// The errno the folder refuses writes with.
    folder: &'a dyn Fn(&Path) -> Option<i32>,
    /// Why, for a folder of the selection that does.
    block: &'a dyn Fn(&Path) -> Option<FolderWriteBlock>,
    /// Whether what's in the folder is on one of this machine's own disks, where a question costs
    /// microseconds.
    on_own_disk: &'a dyn Fn(&Path) -> bool,
    /// Whether it wears a lock the person can take off.
    locked: &'a dyn Fn(&Path) -> bool,
}

impl Ask<'static> {
    /// The real questions.
    const OS: Self = Self {
        item: &removal_probe,
        folder: &folder_write_refusal,
        block: &write_block_at,
        on_own_disk: &is_on_own_disk,
        locked: &has_owner_lock,
    };
}

/// What a delete would stop at.
#[derive(Debug)]
pub(crate) struct CannotGo {
    /// The picked items holding a folder we can't change or something locked, in the order picked.
    pub blocked: Vec<BlockedDeleteSource>,
    /// The first item refused for any other reason: a system lock, an entry denying its delete, a folder
    /// holding the selection that takes no changes, a read-only disk.
    pub other: Option<OtherRefusal>,
}

/// An item the OS wouldn't let go, for a reason that isn't its folder's permissions.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct OtherRefusal {
    pub item: PathBuf,
    /// What the OS refuses it with.
    pub errno: i32,
}

impl OtherRefusal {
    /// What the delete would have met there.
    fn into_error(self) -> WriteOperationError {
        let refused = std::io::Error::from_raw_os_error(self.errno);
        crate::error_classification::classify_io_error(&refused, crate::wire_paths::engine_text(&self.item))
    }
}

/// Why a picked item can't go whole, as the walk's items tell it.
struct Block {
    why: FolderWriteBlock,
    /// The first thing in it that's locked.
    lock: Option<PathBuf>,
}

/// How much a block outweighs another on one item: what helps with the heavier one comes first. Turning on
/// write access gets nobody into another user's folder, and unlocking an item doesn't open a read-only one.
fn weight(block: FolderWriteBlock) -> u8 {
    match block {
        FolderWriteBlock::OwnedByAnotherUser => 2,
        FolderWriteBlock::ReadOnly => 1,
        FolderWriteBlock::Locked => 0,
    }
}

/// One folder the walk's items are in.
struct Folder<'a> {
    /// The picked items it's in, itself included. None for the folder holding the selection.
    picked: Vec<&'a Path>,
    on_own_disk: bool,
    /// Its own answer, once asked.
    refused: Option<Option<i32>>,
    /// Nothing more to learn from it.
    settled: bool,
}

/// [`what_cannot_go`] with the OS asked: nothing where an item goes by its own permissions, whatever its
/// folder's say (Windows). Blocking.
pub(crate) fn what_the_os_refuses<'a>(
    sources: &'a [PathBuf],
    items: impl Iterator<Item = &'a Path>,
    should_stop: &dyn Fn() -> bool,
) -> CannotGo {
    if !ASKS_BEFORE_REMOVING {
        return CannotGo {
            blocked: Vec::new(),
            other: None,
        };
    }
    what_cannot_go(sources, items, &Ask::OS, should_stop)
}

/// What stops a delete of `items`, a finished walk's files and folders under `sources`. An empty folder
/// counts by the folder it's in, which removes it.
///
/// On our own disks each item is asked about, where the OS can be (macOS). On a share, a question can be
/// a round trip, so a folder is asked, and an item in it only when the folder says no: a server can let
/// a file go from a folder that takes no new ones. `should_stop` ends it early with what it has, for a
/// caller that then checks its own cancel.
fn what_cannot_go<'a>(
    sources: &'a [PathBuf],
    items: impl Iterator<Item = &'a Path>,
    ask: &Ask<'_>,
    should_stop: &dyn Fn() -> bool,
) -> CannotGo {
    let picked: HashSet<&Path> = sources.iter().map(PathBuf::as_path).collect();
    let mut folders: HashMap<&Path, Folder<'a>> = HashMap::new();
    // By the folder holding the selection: a delete never crosses a mount below it (`mount_boundary.rs`).
    let mut own_disks: HashMap<&Path, bool> = HashMap::new();
    let mut blocked: HashMap<&Path, Block> = HashMap::new();
    let mut block_of = |source: &'a Path, why: FolderWriteBlock, lock: Option<&Path>| {
        let known = blocked.entry(source).or_insert(Block { why, lock: None });
        if weight(why) > weight(known.why) {
            known.why = why;
        }
        if known.lock.is_none() {
            known.lock = lock.map(Path::to_path_buf);
        }
    };
    let mut other = None;
    for item in items {
        let Some(parent) = item.parent() else { continue };
        if should_stop() {
            break;
        }
        let folder = folders.entry(parent).or_insert_with(|| {
            let above: Vec<&Path> = parent.ancestors().filter(|above| picked.contains(above)).collect();
            let holder = above.last().and_then(|top| top.parent()).unwrap_or(parent);
            Folder {
                picked: above,
                on_own_disk: *own_disks.entry(holder).or_insert_with(|| (ask.on_own_disk)(holder)),
                refused: None,
                settled: false,
            }
        });
        if folder.settled {
            continue;
        }
        let mut by_folder = || *folder.refused.get_or_insert_with(|| (ask.folder)(parent));
        let refused = if folder.on_own_disk || by_folder().is_some() {
            match (ask.item)(item) {
                RemovalProbe::Allowed => None,
                RemovalProbe::Refused(errno) => Some(errno),
                RemovalProbe::AsItsFolder => {
                    let refused = by_folder();
                    folder.settled = true;
                    refused
                }
            }
        } else {
            folder.settled = true;
            None
        };
        let Some(errno) = refused else { continue };
        let block = match folder.picked.is_empty() {
            false => (ask.block)(parent),
            true => None,
        };
        let Some(block) = block else {
            // A locked folder keeps what's in it. ❌ Not the one holding the selection: nobody
            // deletes that one, so its refusal stays the OS's.
            let inside = (!folder.picked.is_empty()).then_some(parent);
            let lock = [Some(item), inside]
                .into_iter()
                .flatten()
                .find(|path| (ask.locked)(path));
            match lock {
                Some(lock) => {
                    // The item itself can be a picked one: its folder's list doesn't have it.
                    for source in folder.picked.iter().chain(picked.get(item)) {
                        block_of(source, FolderWriteBlock::Locked, Some(lock));
                    }
                }
                None => {
                    other.get_or_insert_with(|| OtherRefusal {
                        item: item.to_path_buf(),
                        errno,
                    });
                }
            }
            continue;
        };
        folder.settled = true;
        for source in &folder.picked {
            block_of(source, block, None);
        }
    }
    let blocked = sources
        .iter()
        .filter_map(|source| {
            blocked.get(source.as_path()).map(|block| BlockedDeleteSource {
                path: crate::wire_paths::engine_text(source),
                block: block.why,
                lock: match block.why {
                    FolderWriteBlock::Locked => block.lock.as_deref().map(crate::wire_paths::engine_text),
                    FolderWriteBlock::OwnedByAnotherUser | FolderWriteBlock::ReadOnly => None,
                },
            })
        })
        .collect();
    CannotGo { blocked, other }
}

/// Refuses a delete that would stop partway, while everything is still there: with the folders we can't
/// change and the locked items if there are any, else with what the OS would have said at the item. Asked right before the
/// first removal: a preview's answer can be minutes old, and "Delete the others" has none. Blocking.
pub(super) fn refuse_what_cannot_go<'a>(
    sources: &'a [PathBuf],
    items: impl Iterator<Item = &'a Path>,
    should_stop: &dyn Fn() -> bool,
) -> Result<(), WriteOperationError> {
    let CannotGo { blocked, other } = what_the_os_refuses(sources, items, should_stop);
    // The caller's own loop ends it, as the cancel it is.
    if should_stop() {
        return Ok(());
    }
    let count = |kind: FolderWriteBlock| blocked.iter().filter(|one| one.block == kind).count();
    // The item the message can name: the first one of the kind it leads with.
    let heaviest = blocked.iter().map(|one| weight(one.block)).max();
    let Some(first) = blocked.iter().find(|one| Some(weight(one.block)) == heaviest) else {
        return match other {
            Some(refusal) => Err(refusal.into_error()),
            None => Ok(()),
        };
    };
    // One item alone: which one to unlock says it all.
    if let ([_], Some(lock)) = (sources, &first.lock) {
        return Err(WriteOperationError::FileLocked { path: lock.clone() });
    }
    Err(WriteOperationError::FoldersNotWritable {
        path: first.path.clone(),
        item_count: sources.len(),
        owned_by_another_user: count(FolderWriteBlock::OwnedByAnotherUser),
        read_only: count(FolderWriteBlock::ReadOnly),
        locked: count(FolderWriteBlock::Locked),
        named: named_items(&blocked),
    })
}

/// The first few of each kind, in the order picked: what the message names. A selection can hold
/// thousands, and the error crosses to every window. A log line leaves them out (`log_detail`).
fn named_items(blocked: &[BlockedDeleteSource]) -> Vec<BlockedDeleteSource> {
    const NAMED_PER_KIND: usize = 3;
    let mut seen: HashMap<FolderWriteBlock, usize> = HashMap::new();
    let mut is_named = |one: &&BlockedDeleteSource| {
        let of_its_kind = seen.entry(one.block).or_default();
        *of_its_kind += 1;
        *of_its_kind <= NAMED_PER_KIND
    };
    blocked.iter().filter(|one| is_named(one)).cloned().collect()
}

/// [`refuse_what_cannot_go`] for a delete on a volume, over the walk's `items` on disk: an external
/// drive, a cloud drive, a share the OS mounted. Another backend has no path here to ask about, and its
/// server answers at the delete.
pub(super) async fn refuse_what_cannot_go_on(
    volume: &dyn Volume,
    sources: &[AppPathBuf],
    items: impl Iterator<Item = &AppPathBuf>,
    state: &Arc<WriteOperationState>,
) -> Result<(), WriteOperationError> {
    let Some(root) = volume.local_path() else {
        return Ok(());
    };
    let on_disk = |path: &AppPathBuf| crate::wire_paths::os_key_under(&root, path);
    let sources: Vec<PathBuf> = sources.iter().filter_map(on_disk).collect();
    let items: Vec<PathBuf> = items.filter_map(on_disk).collect();
    let cancel = Arc::clone(state);
    // On the worker pool: a dead share can hold a question for a long time.
    let checked = state.scope().host().runtime().spawn_blocking(move || {
        refuse_what_cannot_go(&sources, items.iter().map(PathBuf::as_path), &|| {
            cancel.intent().is_cancelled()
        })
    });
    // A pool that couldn't finish it found nothing; the delete itself still answers.
    checked.await.unwrap_or(Ok(()))
}

#[cfg(test)]
#[path = "unwritable_folders_tests.rs"]
mod tests;

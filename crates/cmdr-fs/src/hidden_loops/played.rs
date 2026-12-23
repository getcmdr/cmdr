//! A test's Samba share: a folder on the local disk whose links list as what they point at,
//! as an OS-mounted share shows them, so every walk over OS paths meets the case on any
//! machine.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::dir_read::FileType;
use crate::file_identity::{FileId, Follow};
use crate::ignore_poison::IgnorePoison;

/// What the played mount says a folder's id is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderIds {
    /// The server's own, so a folder reached again has the same one (macOS' `smbfs`, a mapped
    /// drive on Windows).
    Kept,
    /// A new one per path, as GVFS and other FUSE mounts answer.
    MadeUpPerPath,
}

static PLAYED: Mutex<Vec<(PathBuf, FolderIds)>> = Mutex::new(Vec::new());
/// How many shares are played, so the check costs one relaxed load while none is.
static COUNT: AtomicUsize = AtomicUsize::new(0);

/// While held, the folder plays a share whose listings hide their links.
#[must_use = "the links show again when the guard drops"]
pub struct HiddenLinks(PathBuf);

/// Hides the links under `root`, a folder this test alone uses. See [`HiddenLinks`].
pub fn hide_links_under(root: &Path, ids: FolderIds) -> HiddenLinks {
    let mut played = PLAYED.lock_ignore_poison();
    played.push((root.to_path_buf(), ids));
    COUNT.store(played.len(), Ordering::Relaxed);
    HiddenLinks(root.to_path_buf())
}

impl Drop for HiddenLinks {
    fn drop(&mut self) {
        let mut played = PLAYED.lock_ignore_poison();
        if let Some(at) = played.iter().position(|(root, _)| *root == self.0) {
            played.swap_remove(at);
        }
        COUNT.store(played.len(), Ordering::Relaxed);
    }
}

fn ids_under(path: &Path) -> Option<FolderIds> {
    if COUNT.load(Ordering::Relaxed) == 0 {
        return None;
    }
    let played = PLAYED.lock_ignore_poison();
    played
        .iter()
        .find_map(|(root, ids)| path.starts_with(root).then_some(*ids))
}

pub(crate) fn plays(path: &Path) -> bool {
    ids_under(path).is_some()
}

/// What a listing calls `path`, on a played share.
pub(crate) fn listed_kind(path: &Path) -> Option<FileType> {
    plays(path)
        .then(|| std::fs::metadata(path).ok())
        .flatten()
        .map(|m| m.file_type().into())
}

/// How a read of `path` itself treats a link there: a share has none to not follow.
pub(crate) fn follow(path: &Path, asked: Follow) -> Follow {
    if plays(path) && std::fs::metadata(path).is_ok() {
        Follow::Links
    } else {
        asked
    }
}

/// `id`, as the played share answers it for `path`.
pub(crate) fn id_at(path: &Path, id: Option<FileId>) -> Option<FileId> {
    let id = id?;
    if ids_under(path) != Some(FolderIds::MadeUpPerPath) {
        return Some(id);
    }
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    Some(FileId::from_parts(id.device(), u128::from(hasher.finish() | 1)))
}

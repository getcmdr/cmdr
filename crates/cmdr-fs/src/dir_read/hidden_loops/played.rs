//! A test's Samba share: a folder on the local disk whose links list as what they point at,
//! as an OS-mounted share shows them, so every walk over OS paths meets the case on any
//! machine. Beside it, a mount that shows its links ([`mount_showing_links_under`]).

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
    /// One for every folder, as an NFS share answers for nested btrfs subvolumes, each of
    /// whose roots is 256.
    Repeated,
}

#[derive(Clone)]
struct Mount {
    root: PathBuf,
    ids: FolderIds,
    hides_links: bool,
    gives_links_away: bool,
}

static PLAYED: Mutex<Vec<Mount>> = Mutex::new(Vec::new());
/// How many shares are played, so the check costs one relaxed load while none is.
static COUNT: AtomicUsize = AtomicUsize::new(0);

/// While held, the folder plays a share whose listings hide their links.
#[must_use = "the folder is an ordinary one again when the guard drops"]
pub struct HiddenLinks(PathBuf);

/// Hides the links under `root`, a folder this test alone uses. See [`HiddenLinks`].
pub fn hide_links_under(root: &Path, ids: FolderIds) -> HiddenLinks {
    play(Mount {
        root: root.to_path_buf(),
        ids,
        hides_links: true,
        gives_links_away: false,
    })
}

/// Makes `root`, a folder this test alone uses, play a mount that isn't a known local disk and
/// still calls each link a link, as an NFS or `sshfs` one does.
pub fn mount_showing_links_under(root: &Path) -> HiddenLinks {
    play(Mount {
        root: root.to_path_buf(),
        ids: FolderIds::Kept,
        hides_links: false,
        gives_links_away: false,
    })
}

fn play(mount: Mount) -> HiddenLinks {
    let root = mount.root.clone();
    let mut played = PLAYED.lock_ignore_poison();
    played.push(mount);
    COUNT.store(played.len(), Ordering::Relaxed);
    HiddenLinks(root)
}

impl HiddenLinks {
    /// From now on the share gives a link away to who asks for an attribute nobody set
    /// ([`super::gives_away_a_link`]), as macOS' `smbfs` does on some Samba shares.
    pub fn give_links_away(&self) {
        let mut played = PLAYED.lock_ignore_poison();
        if let Some(mount) = played.iter_mut().find(|mount| mount.root == self.0) {
            mount.gives_links_away = true;
        }
    }
}

impl Drop for HiddenLinks {
    fn drop(&mut self) {
        let mut played = PLAYED.lock_ignore_poison();
        if let Some(at) = played.iter().position(|mount| mount.root == self.0) {
            played.swap_remove(at);
        }
        COUNT.store(played.len(), Ordering::Relaxed);
    }
}

fn mount_of(path: &Path) -> Option<Mount> {
    if COUNT.load(Ordering::Relaxed) == 0 {
        return None;
    }
    let path = plain(path);
    let played = PLAYED.lock_ignore_poison();
    played
        .iter()
        .find(|mount| path.starts_with(plain(&mount.root)))
        .cloned()
}

/// `path` without Windows' verbatim prefix: a test names its share plainly, and a volume over it
/// opens the same folder as `\\?\C:\…`.
pub(crate) fn plain(path: &Path) -> &Path {
    path.to_str()
        .and_then(|text| text.strip_prefix(r"\\?\"))
        .map_or(path, Path::new)
}

pub(crate) fn plays(path: &Path) -> bool {
    mount_of(path).is_some()
}

/// Whether `path` is on a played share that lists its links as what they point at. One that shows
/// them (NFS, `sshfs`) is walked and removed like a local disk.
pub(crate) fn hides_links(path: &Path) -> bool {
    mount_of(path).is_some_and(|mount| mount.hides_links)
}

/// Whether a played share gives the link at `path` away. Links on the way are followed, as a
/// mount resolves them.
pub(crate) fn gives_away_a_link(path: &Path) -> bool {
    let gives = |path: &Path| mount_of(path).is_some_and(|mount| mount.gives_links_away);
    let resolved = || {
        let folder = std::fs::canonicalize(path.parent()?).ok()?;
        // allowed-std-join: a test's own native path
        Some(folder.join(path.file_name()?))
    };
    COUNT.load(Ordering::Relaxed) > 0
        && (gives(path) || resolved().is_some_and(|path| gives(&path)))
        && std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// Whether `path` is on a played share that gives its links away.
pub(crate) fn gives_links_away(path: &Path) -> bool {
    mount_of(path).is_some_and(|mount| mount.gives_links_away)
}

/// Whether a listing or an `lstat` of the link at `path` shows what it points at instead, on a
/// played share. For the readers that ask the OS themselves (`cmdr-local`'s listers), so a
/// volume over a played share hides its links in every listing call it has.
pub fn hides_link_at(path: &Path) -> bool {
    hides_links(path) && std::fs::metadata(path).is_ok()
}

/// What a listing calls `path`, on a played share.
pub(crate) fn listed_kind(path: &Path) -> Option<FileType> {
    hides_link_at(path)
        .then(|| std::fs::metadata(path).ok())
        .flatten()
        .map(|m| m.file_type().into())
}

/// `remove_dir_all` as it goes on a mounted share: a link lists as a folder, so what it points at
/// goes, and the link itself stays, since the mount can't take it as the folder it calls it.
pub(crate) fn remove_as_mounted(path: &Path) -> std::io::Result<()> {
    for child in crate::dir_read::read_dir(path)? {
        let child = child?;
        if child.file_type()?.is_dir() {
            remove_as_mounted(&child.path())?;
        } else {
            std::fs::remove_file(child.path())?;
        }
    }
    let is_link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
    if is_link { Ok(()) } else { std::fs::remove_dir(path) }
}

/// How a read of `path` itself treats a link there: a share has none to not follow.
pub(crate) fn follow(path: &Path, asked: Follow) -> Follow {
    if hides_link_at(path) { Follow::Links } else { asked }
}

/// `id`, as the played share answers it for `path`.
pub(crate) fn id_at(path: &Path, id: Option<FileId>) -> Option<FileId> {
    let id = id?;
    let node = match mount_of(path).map(|mount| mount.ids) {
        None | Some(FolderIds::Kept) => return Some(id),
        Some(FolderIds::MadeUpPerPath) => {
            let mut hasher = DefaultHasher::new();
            plain(path).hash(&mut hasher);
            hasher.finish() | 1
        }
        Some(FolderIds::Repeated) if path.is_dir() => 256,
        Some(FolderIds::Repeated) => return Some(id),
    };
    Some(FileId::from_parts(id.device(), u128::from(node)))
}

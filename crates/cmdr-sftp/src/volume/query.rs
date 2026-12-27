//! Reading what's on the server without changing it.
use cmdr_fs::app_path::{AppPath, AppPathBuf, escape_bytes};
use cmdr_fs::volume::Presence;
use cmdr_fs::volume::RealPath;
use cmdr_fs::volume::dot_dot::{LinkFuture, LinkReader, parent_across_links};
use std::path::PathBuf;

use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{EntryKind, ListingProgress, SpaceInfo, VolumeError};
use openssh_sftp_client::fs::DirEntry;
use tokio_util::sync::CancellationToken;

use super::SftpVolume;
use super::paths::{ServerPath, join_remote, remote_file_name};
use cmdr_fs::volume::remote_paths::RemoteRoot;

use super::mapping::{metadata_to_file_entry, statvfs_to_space_info};
use crate::errors::map_sftp_error;

/// The server's links, for a `..` ([`SftpVolume::parent_for_dot_dot_impl`]). A link
/// read off this volume's root answers `NotFound` (no link this volume can see), and an
/// absolute target off it can't be spelled, so it's refused.
impl LinkReader for SftpVolume {
    fn read_link<'a>(&'a self, path: &'a AppPath) -> LinkFuture<'a> {
        Box::pin(self.read_link_target_impl(path))
    }

    fn absolute_target(&self, target: &[u8]) -> Option<AppPathBuf> {
        self.root.to_app_bytes(target).ok()
    }
}

impl SftpVolume {
    /// One `readdir` walk, in the batches the server sends them.
    ///
    /// ❗ Cancellation is checked between BATCHES rather than per entry: a
    /// directory over a 50 ms link is many round trips, and the token is what
    /// lets a pane the user navigated away from stop paying for them.
    pub(super) async fn list_directory_impl(
        &self,
        path: &AppPath,
        on_progress: Option<&(dyn Fn(ListingProgress) + Sync)>,
        cancel: Option<&CancellationToken>,
    ) -> Result<Vec<FileEntry>, VolumeError> {
        use futures_util::StreamExt;

        let remote = self.to_remote_path(path)?;
        let session = self.clone_session().await?;
        let dir = session
            .sftp()
            .fs()
            .open_dir(&remote)
            .await
            .map_err(|e| map_sftp_error(&e, remote.spelled()))?;

        let mut entries = Vec::new();
        let mut tally = ListingProgress::default();
        // `ReadDir` holds a cancellation future, so it isn't `Unpin`.
        let mut stream = std::pin::pin!(dir.read_dir());
        while let Some(next) = stream.next().await {
            if cancel.is_some_and(CancellationToken::is_cancelled) {
                return Err(VolumeError::Cancelled(remote.spelled().to_string().into()));
            }
            // On Windows a name that isn't UTF-8 still ends the session here
            // (`DETAILS.md` § "4. A filename that isn't UTF-8").
            let entry = next.map_err(|e| map_sftp_error(&e, remote.spelled()))?;
            let Some(built) = file_entry(&self.root, &entry, &remote) else {
                continue;
            };
            if built.is_directory {
                tally.dirs += 1;
            } else {
                tally.files += 1;
                tally.bytes += built.size.unwrap_or(0);
            }
            entries.push(built);
        }

        // One report for the whole listing, ❌ never one per entry: the seam is a
        // trait object and a quarter-million-entry directory would pay for every
        // one of them.
        if let Some(on_progress) = on_progress {
            on_progress(tally);
        }
        Ok(entries)
    }

    /// One `stat` round trip, as a `FileEntry`.
    pub(super) async fn get_metadata_impl(&self, path: &AppPath) -> Result<FileEntry, VolumeError> {
        let remote = self.to_remote_path(path)?;
        let session = self.clone_session().await?;
        let meta = session
            .sftp()
            .fs()
            .metadata(&remote)
            .await
            .map_err(|e| map_sftp_error(&e, remote.spelled()))?;
        self.entry_at(path, &remote, &meta)
    }

    /// [`Self::get_metadata_impl`], and the link itself (one `LSTAT` more) where it leads
    /// nowhere: what a scan counts a SELECTED broken link as, the way the local disk's, NFS's,
    /// and ADB's stats answer. Without it, one such link failed the scan of everything beside
    /// it, where a transfer leaves only that link out (#2287).
    pub(super) async fn metadata_or_the_link_impl(&self, path: &AppPath) -> Result<FileEntry, VolumeError> {
        let followed = self.get_metadata_impl(path).await;
        if !matches!(followed, Err(VolumeError::NotFound(_))) {
            return followed;
        }
        let remote = self.to_remote_path(path)?;
        let session = self.clone_session().await?;
        match session.sftp().fs().symlink_metadata(&remote).await {
            Ok(meta) if meta.file_type().is_some_and(|t| t.is_symlink()) => self.entry_at(path, &remote, &meta),
            Err(e) => match map_sftp_error(&e, remote.spelled()) {
                VolumeError::NotFound(_) => followed,
                other => Err(other),
            },
            Ok(_) => followed,
        }
    }

    /// The row a stat of `path` makes.
    fn entry_at(
        &self,
        path: &AppPath,
        remote: &ServerPath,
        meta: &openssh_sftp_client::metadata::MetaData,
    ) -> Result<FileEntry, VolumeError> {
        // The root's name is the volume's, plain text, so it's spelled here.
        let name = remote_file_name(remote.spelled())
            .map_or_else(|| escape_bytes(self.name.as_bytes()), std::borrow::Cow::Borrowed);
        let app_path = self
            .app_text_of(remote.spelled())
            .ok_or_else(|| VolumeError::NotFound(path.wire().into_owned()))?;
        metadata_to_file_entry(&name, &app_path, meta).map_err(cmdr_fs::entry::NotARow::into_volume_error)
    }

    /// What is AT `path`, with a link reported as the link: one `lstat`.
    ///
    /// `get_metadata_impl` asks `stat`, which follows a link, so the trait
    /// default would report a link to a folder as the folder.
    pub(super) async fn entry_kind_impl(&self, path: &AppPath) -> Result<EntryKind, VolumeError> {
        let remote = self.to_remote_path(path)?;
        let session = self.clone_session().await?;
        let meta = session
            .sftp()
            .fs()
            .symlink_metadata(&remote)
            .await
            .map_err(|e| map_sftp_error(&e, remote.spelled()))?;
        Ok(match meta.file_type() {
            Some(t) if t.is_symlink() => EntryKind::Symlink,
            Some(t) if t.is_dir() => EntryKind::Directory,
            _ => EntryKind::File,
        })
    }

    /// The target of the link at `path`, as the server stores it. `lstat` first:
    /// `SSH_FXP_READLINK` on anything else answers a generic failure, which
    /// reads the same as a real one.
    pub(super) async fn read_link_target_impl(&self, path: &AppPath) -> Result<Option<PathBuf>, VolumeError> {
        if self.entry_kind_impl(path).await? != EntryKind::Symlink {
            return Ok(None);
        }
        let remote = self.to_remote_path(path)?;
        let session = self.clone_session().await?;
        let target = session
            .sftp()
            .fs()
            .read_link(&remote)
            .await
            .map_err(|e| map_sftp_error(&e, remote.spelled()))?;
        Ok(Some(target))
    }

    /// Where `path` really is, off one `SSH_FXP_REALPATH`, which follows every link on the
    /// server. A place above this volume's root answers the root (`Volume::resolved_path`).
    pub(super) async fn resolved_path_impl(&self, path: &AppPath) -> RealPath {
        let Ok(remote) = self.to_remote_path(path) else {
            return RealPath::CantSay;
        };
        let Ok(session) = self.clone_session().await else {
            return RealPath::CantSay;
        };
        let real = match session.sftp().fs().canonicalize(&remote).await {
            Ok(real) => real,
            Err(e) if matches!(map_sftp_error(&e, remote.spelled()), VolumeError::NotFound(_)) => {
                return RealPath::NotThere;
            }
            Err(_) => return RealPath::CantSay,
        };
        let app = if self.root.remote_root().starts_with(&real) {
            self.root.app().ok().map(AppPath::to_owned)
        } else {
            self.root.to_app_bytes(real.as_os_str().as_encoded_bytes()).ok()
        };
        app.map_or(RealPath::CantSay, RealPath::At)
    }

    /// `<path>/..` as the server reads it: the link target's parent when the last
    /// name is a symlink (`cmdr_fs::volume::dot_dot`), one `LSTAT` per name asked
    /// and one `READLINK` per link followed. A target off this volume's root is
    /// refused, ❌ never anchored.
    pub(super) async fn parent_for_dot_dot_impl(&self, path: &AppPath) -> Result<AppPathBuf, VolumeError> {
        parent_across_links(self, path).await
    }

    /// The free and total space of the filesystem holding `path`: one
    /// `statvfs@openssh.com` round trip.
    ///
    /// A server without the extension answers `NotSupported` without touching
    /// the wire, which callers read as "can't tell", ❌ never "no room".
    /// Asked per path because one server can hold several filesystems, and a
    /// copy is judged against the one it lands on.
    pub(super) async fn space_info_impl(&self, path: &AppPath) -> Result<SpaceInfo, VolumeError> {
        let remote = self.to_remote_path(path)?;
        let session = self.clone_session().await?;
        if !session.extensions().statvfs {
            return Err(VolumeError::NotSupported);
        }
        let stat = session
            .sftp()
            .fs()
            .statvfs(&remote)
            .await
            .map_err(|e| map_sftp_error(&e, remote.spelled()))?;
        Ok(statvfs_to_space_info(&stat))
    }

    /// Whether `path` is there. A path off this volume is `Absent` (nothing is
    /// there ON THIS VOLUME, the question asked); a refusal is `Unknown`.
    pub(super) async fn presence_impl(&self, path: &AppPath) -> Presence {
        Presence::of(&self.get_metadata_impl(path).await)
    }
}

/// One directory entry as a `FileEntry`, or `None` for the two the protocol
/// includes and a pane never shows, and for a name that would land off the root.
///
/// The name is the server's raw bytes, spelled through the bytes door: a byte that isn't UTF-8
/// as its escape, a literal escape-range code point as its four. So two names one byte apart
/// are two rows, and each row's path reaches the server as listed ([`ServerPath`]).
fn file_entry(root: &RemoteRoot, entry: &DirEntry, parent: &ServerPath) -> Option<FileEntry> {
    let name = escape_bytes(entry.filename().as_os_str().as_encoded_bytes());
    if name == "." || name == ".." {
        return None;
    }
    let app_path = root.to_app_path(&join_remote(parent.spelled(), &name))?;
    let app_path = app_path.to_str()?;
    metadata_to_file_entry(&name, app_path, &entry.metadata())
        .inspect_err(|why| why.skip_listed(&name, app_path))
        .ok()
}

#[cfg(test)]
#[path = "raw_names_test.rs"]
mod raw_names_test;

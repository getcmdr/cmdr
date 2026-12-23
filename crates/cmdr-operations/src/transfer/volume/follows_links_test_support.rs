//! The local disk behind a stat that answers for what a link LEADS TO, as an SFTP
//! server's does: a broken link is there for `entry_kind` and nowhere for
//! `get_metadata`, `exists`, and `presence`. And the same disk behind a server that names no nodes.

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{EntryKind, Presence, Volume, VolumeError};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// `inner` (the local disk), as a server whose stat follows links answers for it.
pub(crate) struct FollowsLinks {
    pub(crate) inner: Arc<dyn Volume>,
}

crate::forward_volume_methods!(impl Volume for FollowsLinks, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn local_path(&self) -> Option<AppPathBuf> {
        None
    }
    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            // An open follows the link, so it says whether anything is at the other end.
            if self.inner.entry_kind(path).await? == EntryKind::Symlink
                && let Err(gone @ VolumeError::NotFound(_)) = self.inner.open_read_stream(path).await
            {
                return Err(gone);
            }
            self.inner.get_metadata(path).await
        })
    }
    fn exists<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move { self.get_metadata(path).await.is_ok() })
    }
    fn presence<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Presence> + Send + 'a>> {
        Box::pin(async move { Presence::of(&self.get_metadata(path).await) })
    }
});

/// `inner` (the local disk), as a server that names no nodes answers for it (SFTP): only
/// `resolved_path` says where a link leads.
pub(crate) struct NamesNoNodes {
    pub(crate) inner: Arc<dyn Volume>,
}

crate::forward_volume_methods!(impl Volume for NamesNoNodes, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn reached_node<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Option<cmdr_fs::file_identity::FileId>> + Send + 'a>> {
        Box::pin(async { None })
    }
});

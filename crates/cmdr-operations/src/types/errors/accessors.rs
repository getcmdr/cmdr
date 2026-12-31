//! What a caller asks a `WriteOperationError`, and the constructors it can't build by hand: the
//! item it names, the same failure named elsewhere or with the files a stop kept, and the one way
//! to a `PermissionDenied`.

use super::super::StagedLeftovers;
use super::{PermissionRefusal, PermissionSide, WriteOperationError};

/// The path of the item an in-flight failure happened on, from the variants
/// that carry one: `&String` from a shared borrow, `&mut String` from a unique
/// one. One list for [`WriteOperationError::item_path`] and
/// [`WriteOperationError::on_item_instead`], so they can't disagree on which
/// variants name an item.
macro_rules! item_path_of {
    ($error:expr) => {
        match $error {
            WriteOperationError::IoError { path, .. }
            | WriteOperationError::ReadError { path, .. }
            | WriteOperationError::SourceDamaged { path, .. }
            | WriteOperationError::ArchiveEntryDamaged { path, .. }
            | WriteOperationError::DiskImage { path, .. }
            | WriteOperationError::WriteError { path, .. }
            | WriteOperationError::SourceNotFound { path }
            | WriteOperationError::SourceAlreadyAtDestination { path, .. }
            | WriteOperationError::DestinationNotFound { path }
            | WriteOperationError::DeviceDisconnected { path, .. }
            | WriteOperationError::PermissionDenied { path, .. }
            | WriteOperationError::DestinationFull { path }
            | WriteOperationError::ConnectionInterrupted { path }
            | WriteOperationError::LinkNeedsConsent { path, .. }
            | WriteOperationError::ServerConnectionLost { path, .. }
            | WriteOperationError::DirectConnectionOff { path, .. }
            | WriteOperationError::ChangedWhileDisconnected { path, .. }
            | WriteOperationError::ReplySignatureRefused { path, .. }
            | WriteOperationError::SmbEncryptionRequired { path }
            | WriteOperationError::SmbNegotiationInvalid { path, .. }
            | WriteOperationError::SmbEncryptionUnavailable { path }
            | WriteOperationError::FileLocked { path }
            | WriteOperationError::MoveNotConfirmed { path, .. }
            | WriteOperationError::NameTooLong { path }
            | WriteOperationError::InvalidName { path, .. }
            | WriteOperationError::DeletePending { path }
            | WriteOperationError::FileInUse { path }
            | WriteOperationError::SourceInColdStorage { path }
            | WriteOperationError::FolderHoldsUnlistedItems { path }
            | WriteOperationError::NoOverwriteGuard { path }
            | WriteOperationError::CantTellIfSameFile { path }
            | WriteOperationError::SourceChanged { path }
            | WriteOperationError::LandingNotRecorded { path }
            | WriteOperationError::LinksNotSupported { path }
            | WriteOperationError::LinksNeedDeveloperMode { path }
            | WriteOperationError::HoldsProtected { path }
            | WriteOperationError::LandsProtected { path }
            | WriteOperationError::SharesItsName { path }
            | WriteOperationError::ItemOutOfReach { path }
            | WriteOperationError::FolderStayed { path, .. }
            | WriteOperationError::NameOutOfReach { path }
            | WriteOperationError::FoldersMayBeLinks { path, .. }
            | WriteOperationError::LinkLeadsBack { path, .. }
            | WriteOperationError::LinkOnMount { path, .. }
            | WriteOperationError::LinkActsOnTarget { path }
            | WriteOperationError::SymlinkLoop { path } => Some(path),
            _ => None,
        }
    };
}

impl WriteOperationError {
    /// The operation stopped because it was told to, ❌ never because something went wrong.
    pub(crate) fn cancelled() -> Self {
        Self::Cancelled {
            message: "Operation cancelled by user".into(),
        }
    }

    /// The same failure, naming the new files its stop kept (`leftovers`'
    /// groups whose fate holds new data) as [`NewFilesKept`](Self::NewFilesKept);
    /// untouched when there are none.
    #[must_use]
    pub fn with_new_files_kept(self, leftovers: &[StagedLeftovers]) -> Self {
        let kept: Vec<StagedLeftovers> = leftovers
            .iter()
            .filter(|group| group.fate.holds_new_data())
            .cloned()
            .collect();
        if kept.is_empty() {
            return self;
        }
        Self::NewFilesKept {
            cause: Box::new(self),
            kept,
        }
    }

    /// The item an in-flight failure happened ON, as its variant names it: the
    /// file or folder the operation was reading or writing when it stopped.
    ///
    /// `None` for a refusal raised before any I/O (no single item, or one that
    /// isn't a file), and for the variants whose payload is the point
    /// (`NewDataKeptAt`, `OriginalsKeptAside`, `SourceNotRemoved`, `NewFilesKept`): a caller
    /// that rewrites the error by its path would drop where the user's data
    /// is. ❌ Never read an item out of a message.
    pub fn item_path(&self) -> Option<&str> {
        item_path_of!(self).map(String::as_str)
    }

    /// The same failure, named on `to` when its item is `from` (untouched
    /// otherwise). For a staged write: its temp is a name the user never saw,
    /// so a failure there is about the file the temp was becoming (a local write's native path).
    #[must_use]
    pub fn on_item_instead(mut self, from: &std::path::Path, to: &std::path::Path) -> Self {
        if let Some(path) = item_path_of!(&mut self)
            && cmdr_fs::native_text::os_path(path) == from
        {
            *path = crate::wire_paths::engine_text(to);
        }
        self
    }

    /// The one way to build [`PermissionDenied`](Self::PermissionDenied).
    ///
    /// It derives `refusal` from `errno`, so no caller can ship a variant whose
    /// advice contradicts the errno it was built from. ❗ Except on a mounted network
    /// share, which has no scheme for [`refused_by`](Self::refused_by) to read: there
    /// the file server said no, whatever the errno, and Finder's Locked box or this
    /// Mac's folder permissions are the wrong advice. Costs a `statfs` (and a directory
    /// read on the share) on a refusal under `/Volumes`, and nothing elsewhere.
    pub fn permission_denied(
        path: String,
        message: impl Into<cmdr_fs::error_detail::ErrorDetail>,
        errno: Option<i32>,
        refused_folder: Option<String>,
        side: Option<PermissionSide>,
    ) -> Self {
        let native = cmdr_fs::app_path::AppPathBuf::from_text(&path).map(|app| app.native_if_any());
        let server_refused = matches!(native, Ok(Some(at)) if cmdr_fs::tcc_paths::mounted_share_refused(&at));
        Self::permission_denied_on(path, message, errno, refused_folder, side, server_refused)
    }

    /// [`permission_denied`](Self::permission_denied) with the mount's answer passed in,
    /// so a test needs no live share.
    fn permission_denied_on(
        path: String,
        message: impl Into<cmdr_fs::error_detail::ErrorDetail>,
        errno: Option<i32>,
        refused_folder: Option<String>,
        side: Option<PermissionSide>,
        server_refused: bool,
    ) -> Self {
        let (refusal, refused_folder) = if server_refused {
            // No folder: `access(W_OK)` only speaks for this Mac's view of a share.
            (PermissionRefusal::Server, None)
        } else {
            (PermissionRefusal::from_errno(errno), refused_folder)
        };
        Self::PermissionDenied {
            path,
            message: message.into(),
            errno,
            refusal,
            refused_folder,
            side,
        }
    }

    /// [`PermissionDenied`](Self::PermissionDenied) from a backend whose own scheme
    /// says who refused ([`cmdr_fs::volume::refuser_of_path`]). That beats the errno
    /// for advice: NFS's `EACCES` is the server's, and reading it as this Mac's folder
    /// permissions would send someone to Finder. The errno still rides for the details
    /// block. No folder: proving one takes `access(W_OK)`, which only speaks for
    /// local paths.
    pub fn refused_by(
        path: String,
        message: impl Into<cmdr_fs::error_detail::ErrorDetail>,
        errno: Option<i32>,
        refuser: cmdr_fs::volume::RemoteRefuser,
        side: Option<PermissionSide>,
    ) -> Self {
        Self::PermissionDenied {
            path,
            message: message.into(),
            errno,
            refusal: refuser.into(),
            refused_folder: None,
            side,
        }
    }
}

#[cfg(test)]
#[path = "permission_denied_tests.rs"]
mod permission_denied_tests;

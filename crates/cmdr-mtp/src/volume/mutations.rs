//! Looking at, creating, removing, and renaming one item on a phone: the bodies behind `MtpVolume`'s `Volume` methods.

use super::cancel::MtpCancelBridge;
use super::mapping::map_mtp_error;
use super::{MtpVolume, device_spelling, device_text};
use crate::connection::mutation_ops::Wanted;
use crate::connection::storage_path::{folder_or_root, storage_path};
use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{BytesReadStream, MutationEvent, StreamLength, Volume, VolumeError, WriteMode};
use std::future::Future;
use std::pin::Pin;
use tokio_util::sync::CancellationToken;

impl MtpVolume {
    /// `Volume::fresh_metadata`: the object as the device describes it now, a twin's by the handle its
    /// row path picks. The root is no object, so nothing is asked about it.
    pub(super) async fn object_now(&self, path: &AppPath) -> Result<FileEntry, VolumeError> {
        let mtp_path = self.to_mtp_path(path)?;
        if mtp_path.is_empty() {
            return self.get_metadata(path).await;
        }
        self.manager
            .object_now(&self.device_id, self.storage_id, &mtp_path)
            .await
            .map_err(map_mtp_error)
    }

    /// Deletes one node, as long as it's what the caller `wanted`.
    pub(super) fn delete_wanted<'a>(
        &'a self,
        path: &'a AppPath,
        wanted: Wanted,
        cancel: Option<&'a CancellationToken>,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let mtp_path = self.to_mtp_path(path)?;

            let bridge = MtpCancelBridge::open(self.manager.host(), cancel);
            let cancel_ref = bridge.as_ref().map(MtpCancelBridge::token);

            // One node, as `Volume::delete` means on every backend: the manager
            // refuses a non-empty folder. A caller that wants a tree walks it itself.
            self.manager
                .delete_object_with_cancel(&self.device_id, self.storage_id, &mtp_path, wanted, cancel_ref)
                .await
                .map_err(map_mtp_error)?;

            // A twin's row path hands its pick to `notify_mutation` as the parent,
            // which re-reads the folder rather than dropping a row by name.
            if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
                self.notify_mutation(
                    &self.volume_id,
                    parent,
                    MutationEvent::Deleted(device_spelling(name).into_owned()),
                )
                .await;
            }
            Ok(())
        })
    }

    /// One upload under `CreateNew`: `write_from_stream` has the window that leaves and why it
    /// stays. A failed upload takes its partial back while the phone still answers.
    pub(super) async fn create_file_impl(&self, path: &AppPath, content: &[u8]) -> Result<(), VolumeError> {
        let upload = || {
            self.write_from_stream(
                path,
                WriteMode::CreateNew,
                StreamLength::Known(content.len() as u64),
                Box::new(BytesReadStream::new(content.to_vec())),
                &|_| std::ops::ControlFlow::Continue(()),
            )
        };
        match upload().await {
            // The device re-keyed its handles since the folder was listed. They're fresh now
            // and nothing was written, so once more, as a copy does.
            Err(VolumeError::StaleDestinationHandle(_)) => upload().await,
            uploaded => uploaded,
        }
        .map(|_| ())
    }

    pub(super) fn rename_impl<'a>(
        &'a self,
        from: &'a AppPath,
        to: &'a AppPath,
        force: bool,
    ) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            // The no-clobber refusal, and it can only be check-then-act: MTP has
            // no operation that CLAIMS a name. `SetObjectPropValue` and
            // `MoveObject` take no exclusive flag, PTP has no collision response
            // code, and the protocol lets two siblings share a name, so a device
            // asked to collide complies rather than refusing. ❌ Don't wrap a
            // lock or a retry loop around the window: the device has other
            // writers, so that would read as a guarantee it isn't. Reasoning and
            // the cell that pins the refusal: `backends/DETAILS.md` § "MTP's
            // no-clobber rename is check-then-act".
            // A destination is a NEW name in its folder, so a twin's pick on it
            // (`Path::parent` of a row, joined with the new name) means nothing:
            // the check and the rename both take the plain spelling.
            let to = cmdr_fs::twin_path::unpicked_app(to);
            let to = to.as_ref();
            if !force && self.exists(to).await {
                return Err(VolumeError::AlreadyExists(device_text(to).into_owned()));
            }

            // Both ends as storage paths, split on `/` alone; a `..` name has none.
            let invalid = |message: &str| VolumeError::IoError {
                message: message.into(),
                raw_os_error: None,
            };
            let from_mtp = self.to_mtp_path(from)?;
            let to_mtp = self.to_mtp_path(to)?;
            let from_storage = storage_path(&from_mtp).ok_or_else(|| invalid("Invalid source path"))?;
            let to_storage = storage_path(&to_mtp).ok_or_else(|| invalid("Invalid destination path"))?;

            let to_parent = folder_or_root(&to_storage);
            let same_parent = folder_or_root(&from_storage) == to_parent;

            let from_name = from_storage
                .file_name()
                .ok_or_else(|| invalid("Invalid source path"))?
                .wire();
            let to_name = to_storage
                .file_name()
                .ok_or_else(|| invalid("Invalid destination path"))?
                .wire();
            let same_name = from_name == to_name;

            if same_parent {
                // Same directory: just rename
                let new_name = to_name.to_string();
                self.manager
                    .rename_object(&self.device_id, self.storage_id, &from_mtp, &new_name)
                    .await
                    .map(|_| ())
                    .map_err(map_mtp_error)?;

                // Notify listing cache about same-directory rename
                if let Some(from_parent_path) = from.parent() {
                    self.notify_mutation(
                        &self.volume_id,
                        from_parent_path,
                        // Both by the names the device lists (`MutationEvent`'s spelling).
                        MutationEvent::Renamed {
                            from: from_name.to_string(),
                            to: to_name.to_string(),
                        },
                    )
                    .await;
                }
            } else {
                // Different directory: MTP's MoveObject, which keeps the name, so
                // a new name takes a second call. ❗ The order matters: moved
                // under its OLD name into a folder already holding that name, the
                // item REPLACES the file there (Android's MoveObject is a
                // filesystem rename). So when the destination holds the old name,
                // the item is renamed where it is first, and moves under a name
                // the destination doesn't hold. `DETAILS.md` § "A move that also
                // renames".
                let to_parent_str = to_parent.wire();
                let old_name_taken_there = !same_name
                    && match to.parent() {
                        Some(folder) => match super::move_rename::sibling(folder, &from_name) {
                            Some(sibling) => self.exists(&sibling).await,
                            None => true,
                        },
                        None => false,
                    };
                if old_name_taken_there {
                    self.rename_then_move(from, &from_storage, &from_name, &to_parent_str, &to_name)
                        .await?;
                } else {
                    self.manager
                        .move_object(&self.device_id, self.storage_id, &from_mtp, &to_parent_str)
                        .await
                        .map(|_| ())
                        .map_err(map_mtp_error)?;
                    if !same_name {
                        self.manager
                            .rename_object(
                                &self.device_id,
                                self.storage_id,
                                &super::move_rename::child_of(&to_parent_str, &from_name),
                                &to_name,
                            )
                            .await
                            .map(|_| ())
                            .map_err(map_mtp_error)?;
                    }
                }

                // Cross-directory move: remove from source dir, add in dest dir
                if let Some(from_parent_path) = from.parent() {
                    self.notify_mutation(
                        &self.volume_id,
                        from_parent_path,
                        MutationEvent::Deleted(from_name.to_string()),
                    )
                    .await;
                }
                if let Some(to_parent_path) = to.parent() {
                    self.notify_mutation(
                        &self.volume_id,
                        to_parent_path,
                        MutationEvent::Created(to_name.to_string()),
                    )
                    .await;
                }
            }
            Ok(())
        })
    }
}

//! The rename pre-flight the inline editor runs before it opens: may this path be renamed at
//! all? An `lstat` plus `access` on the local disk, after the home folder's guard, and a skip
//! on a volume that serves its own I/O.

use std::path::Path;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::log_private::LogPrivate;

use super::super::host;
use super::super::mutation_error::MutationError;
use super::{RenameStage, log_rename_refusal};

impl crate::Operations {
    /// The pre-flight the inline editor runs before it opens: may this path be
    /// renamed at all?
    ///
    /// **Whether it applies is the VOLUME's answer, ❌ never the id's spelling.**
    /// The check below is `lstat` + `access`, so it means something only for a path
    /// an OS syscall can open by itself. A volume that serves its own I/O spells its
    /// paths with a scheme (`sftp://root@host:22/srv/data/x.xml`), and handing one to
    /// `symlink_metadata` doesn't ask a question, it manufactures a `NotFound`:
    /// ERR-KVERS reached a user as "There's nothing at "sftp://…" any more" on every
    /// F2, because the rename itself was never reached. Skipping is safe on those
    /// volumes — `rename_managed` is the authority, and it refuses with the backend's
    /// own typed answer.
    ///
    /// An id that resolves to no volume skips too: it's an unmount race, and the
    /// rename behind it will say so properly.
    pub async fn check_rename_permission_for_volume(
        &self,
        path: AppPathBuf,
        volume_id: String,
    ) -> Result<(), MutationError> {
        // The home folder's refusal holds on every volume kind the guard covers,
        // so it comes before the reach check (`home_folder.rs`).
        if let Err(refusal) = self.home_folder_rename_guard(&volume_id, &path) {
            log_rename_refusal(RenameStage::Preflight, &*path.wire(), &volume_id, &refusal);
            return Err(refusal);
        }
        if !preflight_reaches(self.host(), &volume_id) {
            log::debug!(
                target: "volume",
                "rename pre-flight skipped on '{volume_id}': the volume serves its own I/O ({})",
                LogPrivate::path(&path)
            );
            return Ok(());
        }
        // The local `lstat` and `access` ask the OS, so the path crosses down once, typed: a
        // path with no native form here names nothing the local disk holds.
        let Some(native) = path.native_if_any() else {
            let refusal = MutationError::NotFound {
                path: path.wire().into_owned(),
            };
            log_rename_refusal(RenameStage::Preflight, &*path.wire(), &volume_id, &refusal);
            return Err(refusal);
        };

        let attempted = native.clone();
        let checked = self
            .host()
            .runtime()
            .spawn_blocking(move || check_rename_permission_sync(&native));
        let result = match checked.await {
            Ok(result) => result,
            Err(join_err) => Err(MutationError::Unexpected {
                detail: format!("the permission check didn't finish: {join_err}").into(),
            }),
        };
        if let Err(error) = &result {
            log_rename_refusal(RenameStage::Preflight, &attempted, &volume_id, error);
        }
        result
    }
}

/// Whether a local `lstat` / `access` can answer for a path on this volume.
fn preflight_reaches(host: &host::EngineHost, volume_id: &str) -> bool {
    if host.volumes().local_disk(volume_id).is_some() {
        return true;
    }
    host.volumes()
        .get(volume_id)
        .is_some_and(|volume| volume.supports_local_fs_access())
}

/// Synchronous permission check: file exists, parent writable, and (macOS) not
/// immutable / SIP-protected. Runs on the blocking pool, behind the volume gate
/// in `Operations::check_rename_permission_for_volume` — ❌ never on a path off
/// a volume that serves its own I/O.
fn check_rename_permission_sync(path: &Path) -> Result<(), MutationError> {
    // Check that the file itself exists
    if cmdr_fs::disk::symlink_metadata(path).is_err() {
        return Err(MutationError::NotFound {
            path: crate::wire_paths::engine_text(path),
        });
    }

    // Check parent directory is writable
    let parent = path.parent().ok_or(MutationError::CantRenameVolumeRoot)?;
    check_dir_writable(parent)?;

    // Check macOS-specific flags (immutable, SIP, locks)
    #[cfg(target_os = "macos")]
    check_macos_flags(path)?;

    Ok(())
}

/// A path the OS call can't take: it holds a NUL byte, which no C string carries.
fn unrepresentable_name() -> MutationError {
    MutationError::NameNotAllowed {
        reason: cmdr_fs::validation::ValidationError::DisallowedCharacter {
            character: "NUL".to_string(),
        },
    }
}

/// Checks if a directory is writable, by the OS's write probe (`access(W_OK)` on
/// POSIX). A host with no probe passes, and the rename itself decides.
fn check_dir_writable(dir: &Path) -> Result<(), MutationError> {
    match crate::local_disk::write_probe(dir) {
        crate::local_disk::WriteProbe::Allowed | crate::local_disk::WriteProbe::Unknown => Ok(()),
        crate::local_disk::WriteProbe::Refused(_) => Err(MutationError::ParentNotWritable {
            path: crate::wire_paths::engine_text(dir),
        }),
        crate::local_disk::WriteProbe::Unrepresentable => Err(unrepresentable_name()),
    }
}

/// Checks macOS-specific immutable/SIP/lock flags.
#[cfg(target_os = "macos")]
fn check_macos_flags(path: &Path) -> Result<(), MutationError> {
    use crate::local_disk::BsdFlags;

    let flags = match crate::local_disk::bsd_flags(path) {
        BsdFlags::Read(flags) => flags,
        // Can't stat; file may have been deleted, let the rename itself fail with a clear error
        BsdFlags::Unreadable => return Ok(()),
        BsdFlags::Unrepresentable => return Err(unrepresentable_name()),
    };

    // UF_IMMUTABLE (user immutable / "uchg" flag)
    const UF_IMMUTABLE: u32 = 0x00000002;
    // SF_IMMUTABLE (system immutable, set by SIP)
    const SF_IMMUTABLE: u32 = 0x00020000;

    if (flags & UF_IMMUTABLE) != 0 {
        return Err(MutationError::FileLocked {
            path: crate::wire_paths::engine_text(path),
        });
    }
    if (flags & SF_IMMUTABLE) != 0 {
        return Err(MutationError::SipProtected {
            path: crate::wire_paths::engine_text(path),
        });
    }

    Ok(())
}

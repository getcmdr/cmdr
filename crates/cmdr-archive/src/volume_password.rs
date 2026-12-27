//! The archive's password: stored on this instance only, never saved, and handed
//! to the archive AROUND this one when the refusal can only have been its. The
//! host reaches it through the [`PasswordLocked`] seam after the frontend prompts.

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{PasswordLocked, UnlockOutcome, VolumeError};
use std::future::Future;
use std::pin::Pin;
use zeroize::Zeroizing;

use super::ArchiveVolume;

impl ArchiveVolume {
    /// Stores the password for this archive, overwriting any previous one (so a
    /// fresh attempt replaces a rejected password). The host reaches it through
    /// the [`PasswordLocked`] seam after the frontend prompts.
    pub fn set_password(&self, password: String) {
        *self.password.lock_ignore_poison() = Some(Zeroizing::new(password));
    }

    /// Forgets any stored password (the person cancelled the prompt, through the
    /// [`PasswordLocked`] seam, and the internal wrong-password reset).
    pub fn clear_password(&self) {
        *self.password.lock_ignore_poison() = None;
    }

    /// A cloned snapshot of the stored password to move into the blocking read
    /// closure. Cloning keeps it `Zeroizing`, so the transient copy is wiped when
    /// the closure ends.
    pub(super) fn password_snapshot(&self) -> Option<Zeroizing<String>> {
        self.password.lock_ignore_poison().clone()
    }

    /// The archive around this one when a password refusal can only have been its:
    /// this archive reads through a local copy and has none (it was never unpacked,
    /// or the unpack stopped). `None` when the refusal is this archive's own.
    fn locked_level(&self) -> Option<&dyn PasswordLocked> {
        if !self.reads_through_local_copy() {
            return None;
        }
        // An unpack in flight holds the lock: it has no copy yet either.
        let has_copy = self.local_copy.try_lock().is_ok_and(|held| held.is_some());
        if has_copy {
            None
        } else {
            self.parent.as_password_locked()
        }
    }
}

/// An archive stores the password unchecked: it can only tell a wrong one by
/// decrypting, which happens on the next read (`NeedsPassword { wrong_attempt:
/// true }`). It keeps the trait's `remember_password`, which files nothing: an
/// archive's password lives on this instance only and is never saved anywhere.
///
/// An archive inside an archive that has no local copy yet can only have been
/// refused by the archive AROUND it (its unpack reads the outer entry, which may be
/// encrypted), so it hands the password there ([`Self::locked_level`]).
impl PasswordLocked for ArchiveVolume {
    fn unlock<'a>(
        &'a self,
        password: String,
    ) -> Pin<Box<dyn Future<Output = Result<UnlockOutcome, VolumeError>> + Send + 'a>> {
        // Inside the future, so a host that drops it unpolled stored nothing.
        Box::pin(async move {
            if let Some(outer) = self.locked_level() {
                return outer.unlock(password).await;
            }
            self.set_password(password);
            Ok(UnlockOutcome::Stored)
        })
    }

    fn forget_password(&self) {
        if let Some(outer) = self.locked_level() {
            outer.forget_password();
        }
        self.clear_password();
    }
}

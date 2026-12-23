//! What differs per OS about the grant store: which OS this is, whether this code holds the keychain group, whether a
//! Secret Service answers, and the keychain store itself. A platform seam (`docs/guides/platform-seams.md`):
//! `select.rs` decides from these facts and never names an OS.

use std::path::Path;
use std::sync::Arc;

use cmdr_grants::GrantStore;

use super::select::{GroupFact, Os};

#[cfg_attr(target_os = "macos", path = "macos/mod.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn() -> Os = os;
    let _: fn() -> GroupFact = own_group;
    let _: fn() -> bool = secret_service_answers;
    let _: fn(&Path) -> Option<Arc<dyn GrantStore>> = keychain_store;
    let _: fn(&Path) = forget_keychain_item;
}

/// This OS.
pub(super) use imp::os;

/// Whether the running code's own signature lists Cmdr's keychain access group. Only macOS can; elsewhere `NotHeld`.
pub(super) use imp::own_group;

/// Whether a Secret Service answered a write-read-delete probe (Linux only; `false` elsewhere, where nobody asks).
pub(super) use imp::secret_service_answers;

/// The keychain-item store for `data_dir`: `Some` on macOS, `None` where there's no such store.
pub(super) use imp::keychain_store;

/// Deletes the keychain item for `data_dir` when this code owns one ("Delete all Cmdr data"). A no-op elsewhere.
pub(super) use imp::forget_keychain_item;

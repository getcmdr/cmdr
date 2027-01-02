//! Who signed a local AI runtime's file, as each OS can tell. A platform seam:
//! `docs/guides/platform-seams.md`.

use std::path::Path;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn(&Path) -> bool = is_signed_by_cmdr;
}

/// Whether `file` is a program or library signed by Cmdr's Developer ID, and unchanged since. `false`
/// where there's no local AI.
pub(super) use imp::is_signed_by_cmdr;

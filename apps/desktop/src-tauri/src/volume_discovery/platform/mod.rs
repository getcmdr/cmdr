//! Where each OS's row icons come from. A platform seam (`docs/guides/platform-seams.md`).

use crate::volumes::RowIcons;

#[cfg_attr(unix, path = "unix.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: RowIcons = ROW_ICONS;
}

/// The icon lookup discovery is handed. On Windows it fills a whole list at once, under one short
/// wait; elsewhere it draws one place's icon.
pub(super) use imp::ROW_ICONS;

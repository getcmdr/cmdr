//! The app lifecycle's per-OS answers (`docs/guides/platform-seams.md`).

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn() = forget_parked_reveals;
}

/// Re-park reveals ("Show in Cmdr" from another app) until a rebuilt window drains them, where
/// the OS delivers reveals at all.
pub(crate) use imp::forget_parked_reveals;

//! Which OS's rules a grant's places follow here. A platform seam (`docs/guides/platform-seams.md`):
//! the rules themselves take an [`Os`] as a value (`../scope.rs`), so every OS's run in every OS's
//! tests.

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
mod imp;

/// An OS, for the rules that differ per OS: a value, so every OS's rules run in every OS's tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    dead_code,
    reason = "a build runs on one OS, and only macOS and Linux tests name the others"
)]
pub enum Os {
    /// A Mac.
    Macos,
    /// Windows.
    Windows,
    /// Any Linux.
    Linux,
}

/// Every arm answers with these signatures (`docs/guides/platform-seams.md` § The shape).
fn _signatures() {
    let _: fn() -> Os = this_os;
}

/// The OS Cmdr runs on.
pub use imp::this_os;

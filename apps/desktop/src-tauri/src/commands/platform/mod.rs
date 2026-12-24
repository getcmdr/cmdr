//! Commands only some OSes have. No arms to pick from (`docs/guides/platform-seams.md`): `ipc.rs`
//! registers each under the same gate as here.

/// The cold-launch drain, where the delivery it starts (`crate::reveal::delivery`) exists.
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod pending_reveals;

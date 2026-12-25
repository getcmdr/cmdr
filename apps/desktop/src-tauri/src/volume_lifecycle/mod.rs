//! Volumes coming and going: Cmdr's own eject, the one door every index stop and start of a
//! removable drive goes through, and what Cmdr does when the OS says a volume mounted, is about
//! to unmount, or has unmounted.
//!
//! It sits above `volumes` (which volumes there are), `file_system` (what reads and watches
//! them), and `network` (the shares among them), because letting go of a volume means telling all
//! three. ❌ None of them may name this module.

// The per-volume gate every app-side index stop of a removable drive and every
// non-root index start goes through.
pub(crate) mod drive_release;
// Volume teardown (USB/SD/DMG/SMB/MTP/ADB/SFTP/WebDAV) on every OS. What differs
// per OS (the unmount tool, ejectability, an SMB mount's disconnect) asks
// `eject/platform/`; the per-disk flight is macOS-only inside.
pub mod eject;
mod platform;

// The seam's whole surface, OS-only extras included: `platform/mod.rs` lists and documents it.
pub(crate) use platform::*;

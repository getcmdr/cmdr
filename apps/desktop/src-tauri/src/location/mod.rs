//! The `Location` type: a `(volume_id, path)` pair that is navigation's currency.
//!
//! A bare path is ambiguous: the same path string can name a folder on the local
//! disk, an SMB share, or an MTP device. Pairing it with a mandatory `volume_id`
//! makes "a path without a volume" unrepresentable, which is what keeps navigation
//! from listing a local path over the wrong (e.g. SMB) connection.
//!
//! `Location` is platform-independent and shared by all three volume command
//! backends (macOS, Linux, stub). The `resolve_location` command (per platform)
//! turns a bare path into a `Location` and is the specta-export vehicle that
//! lands both types in `bindings.ts`. Distinct from `volumes::LocationInfo`,
//! which describes a volume/favorite, not a navigable destination.
//!
//! `Location` is `cmdr-fs`'; the tools' location resolver lives Tauri-free in `cmdr-agent-tools`
//! (`src/place/`), so a core-only host places a path the same way; `resolve.rs`, `miss.rs`,
//! `same_share.rs`, and `share_identity.rs` re-export them under their old paths. The app
//! keeps what reads its own state: `facts.rs` (the in-memory volume facts the resolver
//! reads, the earlier-roots record, and the app's GUID-to-identity step via
//! `share_identity.rs`), `last_roots.rs` (each volume's last root, saved across sessions,
//! and the rebase a restored tab or an undo asks for), `path_volume.rs` (the volume a path is
//! on, which the volume commands and the favorites add gate answer from), and `store_path.rs`
//! (app paths to and from an importance store's path space). The contract: `tools/DETAILS.md` § The
//! location contract.

use serde::Serialize;

pub(crate) mod facts;
pub(crate) mod last_roots;
pub(crate) mod miss;
pub(crate) mod path_volume;
pub(crate) mod resolve;
pub(crate) mod same_share;
pub(crate) mod share_identity;
pub(crate) mod store_path;

/// A navigable destination: a path together with the volume it lives on.
pub use cmdr_fs::location::Location;

/// Result of resolving a bare path into a `Location` via `resolve_location`.
///
/// `timed_out: true` means the filesystem didn't respond, so the volume is
/// genuinely unknown; that is distinct from `location: None` (we resolved, but
/// no volume contains the path). Callers must not collapse the two.
#[derive(Clone, Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ResolveLocationResult {
    pub location: Option<Location>,
    pub timed_out: bool,
}

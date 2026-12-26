//! The bounded local copies a file is read through when the OS can't open it where it is. The host pulls them; the
//! shapes are here, for whoever reads one.

use std::path::PathBuf;

use cmdr_fs::app_path::AppPath;

/// Max bytes to materialize for a single preview. Above this the open is refused
/// (typed) before any extraction, which doubles as the zip-bomb guard.
///
/// 256 MiB comfortably covers real preview content (documents, images, PDFs, most
/// media) while bounding the temp write, extraction time, and decompression
/// amplification. Chosen independently of the FE copy-selection ceiling
/// (`COPY_REFUSE_BYTES`, 100 MB) — that caps a *selection*, this caps a whole-entry
/// materialization.
pub const PREVIEW_CAP_BYTES: u64 = 256 * 1024 * 1024;

/// A successful extraction: the temp file to open, and the subdir to remove when done.
#[derive(Debug)]
pub struct MaterializedFile {
    /// The extracted file on local disk, named with the source's basename so the
    /// viewer shows the right title and classifies media by the right extension.
    pub temp_file: PathBuf,
    /// The `.cmdr-viewer-<uuid>/` subdir wrapping `temp_file`. Whoever receives this
    /// removes it: the viewer and Quick Look by handing it to the kept copies
    /// (the app's `copy_cache.rs`), the agent's `inspect_file` in its own `Drop` guard.
    pub cleanup_dir: PathBuf,
}

/// Which member a stream off a one-pass read carries: its path on the archive volume
/// (for the error mapping), its listed name (the temp's), and its declared size.
#[derive(Debug, Clone, Copy)]
pub struct StreamedMember<'a> {
    /// Its path on the archive volume.
    pub entry_path: &'a AppPath,
    /// Its listed name.
    pub name: &'a str,
    /// Its declared size, in bytes.
    pub size: u64,
}

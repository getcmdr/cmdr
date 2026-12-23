//! Finder tags: whether a volume holds them, and a read of a batch of rows.
//!
//! The sweep (`fact_sweep.rs`) and the first-load hold (`streaming.rs`) read a
//! listing's tags through this seam, so the engine never knows how a volume stores
//! them (an xattr on a drive, an SMB named stream on a share). The host's answer
//! keeps its own I/O budget: one permit per CHUNK, shared with the visible-range
//! read and the watcher's re-reads.

use std::future::Future;
use std::pin::Pin;

use cmdr_fs::entry::TagRef;
use cmdr_fs::volume::{Volume, VolumeId};

/// What a chunk read answers: `(path, tags)` for every path the store answered.
pub(crate) type TagAnswers<'a> = Pin<Box<dyn Future<Output = Vec<(String, Vec<TagRef>)>> + Send + 'a>>;

/// What the engine asks of the app to know and read Finder tags.
pub trait TagReader: Send + Sync {
    /// Whether `volume`'s rows can carry tags: the platform shows them AND the volume
    /// stores them. A sort by Tags falls back to Name where this says no. Called once
    /// per read, ❌ never per row.
    fn reads_tags(&self, volume: &dyn Volume) -> bool;

    /// Reads the tags of `paths` (row text) on `volume_id`, answering `(path, tags)` for
    /// every path the store answered.
    ///
    /// ❌ A path whose read FAILED is left out rather than answered as empty: the
    /// listing replaces unconditionally, so an empty answer would blank a row's real
    /// dots. One call is one chunk (the sweep sends 500 paths), and the implementation
    /// takes one read permit for it.
    fn read_tags<'a>(&'a self, volume_id: &'a VolumeId, paths: Vec<String>) -> TagAnswers<'a>;
}

/// No tags anywhere: no volume reads them, so no sort or sweep ever asks.
pub struct NoTags;

impl TagReader for NoTags {
    fn reads_tags(&self, _volume: &dyn Volume) -> bool {
        false
    }

    fn read_tags<'a>(&'a self, _volume_id: &'a VolumeId, _paths: Vec<String>) -> TagAnswers<'a> {
        Box::pin(async { Vec::new() })
    }
}

//! Parsed-index cache, keyed by `(path, size, mtime)`.
//!
//! Parsing a central directory is real I/O plus allocation, and browsing hits
//! `list`/`get` constantly, so the parsed [`ArchiveIndex`] is cached. The key
//! includes the file's size and mtime, so an external edit to the archive
//! (which changes at least one of them) is a natural cache miss and forces a
//! re-parse — no explicit invalidation needed. Indexes are shared as `Arc`, so
//! a hit is a cheap clone.
//!
//! This is a plain content cache with no eviction policy of its own; the volume
//! layer owns archive lifetime (refcount + LRU per the plan) and can drop the
//! whole cache on teardown.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::archive_format::archive_name_text;
use cmdr_fs::ignore_poison::IgnorePoison;

use super::error::ArchiveError;
use super::format::ArchiveFormat;
use super::index::ArchiveIndex;
use super::source::{ArchiveByteSource, LocalFileSource};

/// Identity of a cached archive: its path plus the size and mtime that were
/// current when it was parsed. Any change to size or mtime misses the cache.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    path: CachedAt,
    size: u64,
    /// Modification time as nanoseconds since the Unix epoch, or `None` if the
    /// platform/file doesn't report one (then only size guards freshness).
    mtime_nanos: Option<i128>,
}

/// Where a cached archive lives: a local file by its native path, a remote one
/// by its app path on the parent volume. Never equal across the two.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum CachedAt {
    Local(PathBuf),
    Remote(AppPathBuf),
}

/// A thread-safe cache of parsed archive indexes for local files.
#[derive(Default)]
pub struct ArchiveIndexCache {
    entries: Mutex<HashMap<CacheKey, Arc<ArchiveIndex>>>,
}

impl ArchiveIndexCache {
    /// An empty cache. Every `ArchiveVolume` owns one, so its parsed indexes drop
    /// with the volume.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the parsed index for the local archive at `path`, parsing on a
    /// miss and caching the result under `(path, size, mtime)`.
    ///
    /// Blocking: stats the file and (on a miss) reads and parses the central
    /// directory. Call from a blocking context (`spawn_blocking`), not directly
    /// on the async executor.
    pub fn index_for_local(
        &self,
        path: &Path,
        format: ArchiveFormat,
        password: Option<&str>,
    ) -> Result<Arc<ArchiveIndex>, ArchiveError> {
        let key = cache_key_for(path)?;

        if let Some(hit) = self.get(&key) {
            return Ok(hit);
        }

        let source: Arc<dyn ArchiveByteSource> = Arc::new(LocalFileSource::open(path)?);
        let name = path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
        let modified = unix_seconds(key.mtime_nanos);
        let index = Arc::new(ArchiveIndex::parse_named(source, format, password, &name, modified)?);
        self.insert(key, Arc::clone(&index));
        Ok(index)
    }

    /// Returns the parsed index for a remote archive, parsing from `source` on a
    /// miss and caching under `(path, size, mtime)`.
    ///
    /// The caller supplies the freshness fields (`size`, `mtime_nanos`) from the
    /// PARENT volume's metadata, because a remote archive can't be `std::fs`-stat'd
    /// the way [`index_for_local`](Self::index_for_local) does — the byte source is
    /// the parent volume's ranged read. The key still misses on any size/mtime
    /// change, so an external edit re-parses. Blocking (drives `source.read_at`,
    /// which for a remote source bridges to the parent's async read): call from a
    /// `spawn_blocking` context.
    pub fn index_for_source(
        &self,
        path: &AppPath,
        size: u64,
        mtime_nanos: Option<i128>,
        source: Arc<dyn ArchiveByteSource>,
        format: ArchiveFormat,
        password: Option<&str>,
    ) -> Result<Arc<ArchiveIndex>, ArchiveError> {
        let key = CacheKey {
            path: CachedAt::Remote(path.to_owned()),
            size,
            mtime_nanos,
        };
        if let Some(hit) = self.get(&key) {
            return Ok(hit);
        }
        // The app spelling escapes a name that isn't text natively; read it as
        // its native text, the way the format was picked from it.
        let name = path.file_name().and_then(archive_name_text).unwrap_or_default();
        let index = Arc::new(ArchiveIndex::parse_named(
            source,
            format,
            password,
            &name,
            unix_seconds(mtime_nanos),
        )?);
        self.insert(key, Arc::clone(&index));
        Ok(index)
    }

    /// Drops every cached index (e.g. on volume teardown).
    pub fn clear(&self) {
        self.entries.lock_ignore_poison().clear();
    }

    /// Number of cached indexes. For tests and diagnostics.
    pub fn len(&self) -> usize {
        self.entries.lock_ignore_poison().len()
    }

    /// Whether nothing is cached. For tests and diagnostics.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn get(&self, key: &CacheKey) -> Option<Arc<ArchiveIndex>> {
        self.entries.lock_ignore_poison().get(key).map(Arc::clone)
    }

    fn insert(&self, key: CacheKey, index: Arc<ArchiveIndex>) {
        self.entries.lock_ignore_poison().insert(key, index);
    }
}

/// A key's mtime as whole Unix seconds, what an entry's date is in.
fn unix_seconds(mtime_nanos: Option<i128>) -> Option<i64> {
    mtime_nanos.and_then(|nanos| i64::try_from(nanos.div_euclid(1_000_000_000)).ok())
}

/// Builds the `(path, size, mtime)` key by stat-ing `path`.
fn cache_key_for(path: &Path) -> Result<CacheKey, ArchiveError> {
    let meta = std::fs::metadata(path)?;
    let mtime_nanos = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i128);
    Ok(CacheKey {
        path: CachedAt::Local(path.to_path_buf()),
        size: meta.len(),
        mtime_nanos,
    })
}

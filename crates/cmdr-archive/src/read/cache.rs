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

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::ignore_poison::IgnorePoison;

use super::error::ArchiveError;
use super::format::ArchiveFormat;
use super::index::ArchiveIndex;
use super::source::{ArchiveByteSource, LocalFileSource, PartStamp};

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
    /// The index the latest lookup answered with.
    latest: Mutex<Option<Arc<ArchiveIndex>>>,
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
        let open =
            || -> Result<Arc<dyn ArchiveByteSource>, ArchiveError> { Ok(Arc::new(LocalFileSource::open(path)?)) };
        self.index_for_local_set(path, format, password, &open)
    }

    /// [`index_for_local`](Self::index_for_local) over the source `open` gives,
    /// which can open the archive's sibling parts: a multi-volume set's parse
    /// reads them, and a hit re-opens each by name and checks it's still the
    /// file the parse read (size and mtime, as the first part's key does), so
    /// a replaced later part re-parses. Stat-cheap locally, so every lookup
    /// checks every part.
    pub(crate) fn index_for_local_set(
        &self,
        path: &Path,
        format: ArchiveFormat,
        password: Option<&str>,
        open: &dyn Fn() -> Result<Arc<dyn ArchiveByteSource>, ArchiveError>,
    ) -> Result<Arc<ArchiveIndex>, ArchiveError> {
        let key = cache_key_for(path)?;
        let name = path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
        self.lookup(key, &name, format, password, open, LaterParts::Check)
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
    ///
    /// A hit trusts a multi-volume set's LATER parts unchecked: each check is a
    /// round trip to the parent, and this is every listing's path. The read
    /// paths, where a stale part would feed wrong bytes, ask
    /// [`index_for_source_checked`](Self::index_for_source_checked) instead.
    pub fn index_for_source(
        &self,
        path: &AppPath,
        size: u64,
        mtime_nanos: Option<i128>,
        source: Arc<dyn ArchiveByteSource>,
        format: ArchiveFormat,
        password: Option<&str>,
    ) -> Result<Arc<ArchiveIndex>, ArchiveError> {
        let at = RemoteAt {
            path,
            size,
            mtime_nanos,
        };
        self.index_for_remote(&at, source, format, password, LaterParts::Trust)
    }

    /// [`index_for_source`](Self::index_for_source), checking a hit's later
    /// parts too (one `get_metadata` of the parent each): a replaced part
    /// re-parses before a read trusts its offsets.
    pub(crate) fn index_for_source_checked(
        &self,
        path: &AppPath,
        size: u64,
        mtime_nanos: Option<i128>,
        source: Arc<dyn ArchiveByteSource>,
        format: ArchiveFormat,
        password: Option<&str>,
    ) -> Result<Arc<ArchiveIndex>, ArchiveError> {
        let at = RemoteAt {
            path,
            size,
            mtime_nanos,
        };
        self.index_for_remote(&at, source, format, password, LaterParts::Check)
    }

    fn index_for_remote(
        &self,
        at: &RemoteAt<'_>,
        source: Arc<dyn ArchiveByteSource>,
        format: ArchiveFormat,
        password: Option<&str>,
        later_parts: LaterParts,
    ) -> Result<Arc<ArchiveIndex>, ArchiveError> {
        let key = CacheKey {
            path: CachedAt::Remote(at.path.to_owned()),
            size: at.size,
            mtime_nanos: at.mtime_nanos,
        };
        // The app spelling escapes a name that isn't text natively; read it as
        // its native text, the way the format was picked from it.
        let name = at.path.file_name().and_then(AppName::native_text).unwrap_or_default();
        let open = || Ok(Arc::clone(&source));
        self.lookup(key, &name, format, password, &open, later_parts)
    }

    /// The cached index under `key`, else a fresh parse of what `open` gives
    /// (named `name`), cached. With [`LaterParts::Check`], a hit for a
    /// multi-volume set first re-opens each later part and drops the entry when
    /// one changed or went away (the re-parse then says which is missing).
    fn lookup(
        &self,
        key: CacheKey,
        name: &str,
        format: ArchiveFormat,
        password: Option<&str>,
        open: &dyn Fn() -> Result<Arc<dyn ArchiveByteSource>, ArchiveError>,
        later_parts: LaterParts,
    ) -> Result<Arc<ArchiveIndex>, ArchiveError> {
        let answer = |index: Arc<ArchiveIndex>| {
            *self.latest.lock_ignore_poison() = Some(Arc::clone(&index));
            index
        };
        let mut opened = None;
        if let Some(hit) = self.get(&key) {
            if later_parts == LaterParts::Trust || hit.later_parts().is_empty() {
                return Ok(answer(hit));
            }
            let first = open()?;
            if parts_unchanged(first.as_ref(), hit.later_parts())? {
                return Ok(answer(hit));
            }
            self.entries.lock_ignore_poison().remove(&key);
            opened = Some(first);
        }
        let source = match opened {
            Some(source) => source,
            None => open()?,
        };
        let modified = unix_seconds(key.mtime_nanos);
        let index = Arc::new(ArchiveIndex::parse_named(source, format, password, name, modified)?);
        self.insert(key, Arc::clone(&index));
        Ok(answer(index))
    }

    /// The index the latest lookup answered with, unchecked: for a question whose answer
    /// a read asks again anyway, where checking would cost a round trip.
    pub(crate) fn latest(&self) -> Option<Arc<ArchiveIndex>> {
        self.latest.lock_ignore_poison().clone()
    }

    /// The file names of every later part the cached indexes read (a
    /// multi-volume set's `name.part2.rar`, …), for the content watch: a change
    /// to one of them is a change to the archive.
    pub(crate) fn later_part_names(&self) -> Vec<String> {
        self.entries
            .lock_ignore_poison()
            .values()
            .flat_map(|index| index.later_parts().iter().map(|part| part.name.clone()))
            .collect()
    }

    /// Drops every cached index (e.g. on volume teardown).
    pub fn clear(&self) {
        self.entries.lock_ignore_poison().clear();
        *self.latest.lock_ignore_poison() = None;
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

/// Whether a cache hit re-checks a multi-volume set's later parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaterParts {
    Check,
    Trust,
}

/// A remote archive's identity as its parent reported it.
struct RemoteAt<'a> {
    path: &'a AppPath,
    size: u64,
    mtime_nanos: Option<i128>,
}

/// Whether every later part beside `first` is still the file `stamps` say the
/// parse read. A part that's gone or changed is `false` (re-parse); a parent
/// that can't answer is an error, ❌ never a guess either way.
fn parts_unchanged(first: &dyn ArchiveByteSource, stamps: &[PartStamp]) -> Result<bool, ArchiveError> {
    for stamp in stamps {
        match first.sibling(&stamp.name)? {
            Some(part) if stamp.matches(part.as_ref()) => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

/// A key's mtime as whole Unix seconds, what an entry's date is in.
fn unix_seconds(mtime_nanos: Option<i128>) -> Option<i64> {
    mtime_nanos.and_then(|nanos| i64::try_from(nanos.div_euclid(1_000_000_000)).ok())
}

/// Builds the `(path, size, mtime)` key by stat-ing `path`.
fn cache_key_for(path: &Path) -> Result<CacheKey, ArchiveError> {
    let meta = cmdr_fs::disk::metadata(path)?;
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

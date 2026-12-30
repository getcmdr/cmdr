//! Where an [`ArchiveVolume`]'s parsed index and byte source come from: the
//! cached parse, over a LOCAL file's `pread` or a REMOTE parent's ranged reads
//! (picked by `parent.supports_local_fs_access()`, ❌ never by whether the path
//! opens locally). An archive inside an archive is local too: it reads its
//! unpacked copy (`volume_local_copy.rs`). Each source can open the archive's sibling parts (a
//! multi-volume set's later parts) through the same route. A remote source
//! holds one parent handle; its lease closes it when the caller's work ends.

use std::path::PathBuf;
use std::sync::Arc;

use super::local_copy::OnProgress;
use super::read_progress::{MeteredSource, ReadMeter, reporting};
use super::remote_source::{SourceLease, VolumeByteSource};
use super::streams::LocalArchiveFile;
use super::wanted_source::Waiting;
use super::{ArchiveVolume, to_volume_error};
use crate::{ArchiveByteSource, ArchiveError, ArchiveIndex, DEFAULT_TAIL_CACHE_LEN, TailCachedSource};
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::VolumeError;

impl ArchiveVolume {
    /// Builds a parent-backed byte source for a REMOTE archive, plus the
    /// freshness fields the index cache keys on and the lease that closes the
    /// source's held handle when the caller's work ends.
    ///
    /// The size and mtime come from the parent volume's metadata (a remote `.zip`
    /// can't be `std::fs`-stat'd). Async because it does one metadata round-trip
    /// to the backend; the returned [`VolumeByteSource`] opens its handle on the
    /// first read.
    pub(super) async fn open_remote_source(&self) -> Result<RemoteSource, VolumeError> {
        self.open_remote_source_with(true, None).await
    }

    /// [`open_remote_source`](Self::open_remote_source), with or without the tail cache. The
    /// `.exe` probe reads the FRONT of the file in one request and wants no tail fetch beside it.
    /// `meter` counts what the parent gives up, under the cache.
    async fn open_remote_source_with(
        &self,
        tail_cached: bool,
        meter: Option<&Arc<ReadMeter>>,
    ) -> Result<RemoteSource, VolumeError> {
        // Fresh, or a zip saved a moment ago on a phone would be read by its old size and directory.
        let meta = self.parent.fresh_metadata(&self.archive_path).await?;
        let size = meta.size.unwrap_or(0);
        // `FileEntry::modified_at` is Unix SECONDS; widen to nanos for the cache
        // key. Second granularity is enough to catch an external edit (size also
        // guards), and it round-trips the same way on every browse.
        let mtime_nanos = meta.modified_at.map(|s| i128::from(s) * 1_000_000_000);
        let raw = VolumeByteSource::new(
            Arc::clone(&self.parent),
            self.archive_path.clone(),
            size,
            mtime_nanos,
            self.host.runtime(),
        );
        let lease = raw.lease();
        let raw: Arc<dyn ArchiveByteSource> = match meter {
            Some(meter) => Arc::new(MeteredSource::new(Arc::new(raw), Arc::clone(meter))),
            None => Arc::new(raw),
        };
        // Cache the file's tail so the central-directory parse costs one ranged
        // read of the backend, not many small ones (entry reads mid-file fall
        // through to the raw parent-backed source).
        let source: Arc<dyn ArchiveByteSource> = if tail_cached {
            Arc::new(TailCachedSource::new(raw, DEFAULT_TAIL_CACHE_LEN))
        } else {
            raw
        };
        let source = self.shifted(source);
        Ok(RemoteSource {
            size,
            mtime_nanos,
            source,
            lease,
        })
    }

    /// Loads the parsed central-directory index (cached), picking the local fast
    /// path or the remote parent-backed path by [`parent_is_local`](Self::parent_is_local).
    /// The pure tree queries the callers run on the returned index don't block, so
    /// only the parse itself is off-executor.
    ///
    /// Public because [`FileEntry`](cmdr_fs::entry::FileEntry) can't carry everything an
    /// [`ArchiveNode`](crate::ArchiveNode) knows
    /// (`encrypted`, and the archive-wide
    /// [`has_encrypted_entries`](ArchiveIndex::has_encrypted_entries)): a caller
    /// that must name encryption (the Ask Cmdr `inspect_file` tool) queries the
    /// index directly, keyed by the inner path `archive_boundary_candidate` splits
    /// off. It is the same cached parse `list_directory` reads, so the two never
    /// disagree. Fails as the listing does: `NeedsPassword` for a header-encrypted
    /// 7z.
    pub async fn index(&self) -> Result<Arc<ArchiveIndex>, VolumeError> {
        self.index_reporting(None).await
    }

    /// The local file a parse reads: the archive itself on a local parent, its
    /// unpacked copy when it sits inside another archive, or `None` for a remote
    /// parent's ranged reads.
    async fn local_backing(&self, on_progress: OnProgress<'_>) -> Result<Option<PathBuf>, VolumeError> {
        if self.parent_is_local() {
            self.native_backing().map(Some)
        } else if self.reads_through_local_copy() {
            self.local_copy(on_progress).await.map(Some)
        } else {
            Ok(None)
        }
    }

    /// [`index`](Self::index), reporting to a listing's `on_progress` how far the
    /// parse has read the archive (`volume_read_progress.rs`), and before it an
    /// unpack's progress (an archive inside an archive unpacks before it parses).
    pub(super) async fn index_reporting(&self, on_progress: OnProgress<'_>) -> Result<Arc<ArchiveIndex>, VolumeError> {
        let cache = Arc::clone(&self.cache);
        let archive_path = self.archive_path.clone();
        let format = self.format;
        let sfx_offset = self.sfx_offset;
        // Needed only for a HEADER-encrypted 7z, whose metadata is encrypted; every
        // other archive parses (browses) with no password. `None` on a header-
        // encrypted 7z fails the parse with `Encrypted` → `NeedsPassword`, the
        // browse-time prompt.
        let password = self.password_snapshot();
        let runtime = self.host.runtime();
        let meter = self.read_meter();
        // Held until this future is done or dropped, so a parse nobody waits for stops at its
        // next read.
        let waiting = Waiting::new();
        let while_waiting = waiting.reads();
        if let Some(native) = self.local_backing(on_progress).await? {
            let counted = Arc::clone(&meter);
            let parse = parse_blocking(&runtime, move || {
                // Opened only for a parse, or to check a set's later parts.
                let open = || -> Result<Arc<dyn ArchiveByteSource>, ArchiveError> {
                    let file = Arc::new(LocalArchiveFile::open(&archive_path, &native)?);
                    let metered = Arc::new(MeteredSource::new(file, Arc::clone(&counted)));
                    Ok(shifted_by(sfx_offset, while_waiting.of(metered)))
                };
                cache
                    .index_for_local_set(&native, format, password.as_deref().map(String::as_str), &open)
                    .map_err(to_volume_error)
            });
            reporting(&meter, on_progress, parse).await
        } else {
            let RemoteSource {
                size,
                mtime_nanos,
                source,
                lease,
            } = self.open_remote_source_with(true, Some(&meter)).await?;
            let parse = parse_blocking(&runtime, move || {
                cache
                    .index_for_source(
                        &archive_path,
                        size,
                        mtime_nanos,
                        while_waiting.of(source),
                        format,
                        password.as_deref().map(String::as_str),
                    )
                    .map_err(to_volume_error)
            });
            let parsed = reporting(&meter, on_progress, parse).await;
            lease.close().await;
            parsed
        }
    }

    /// Loads the index AND a byte source for streaming an entry's bytes (local
    /// `LocalFileSource` or remote [`VolumeByteSource`]), plus the lease the
    /// caller closes when its reads end (empty for a local source). Used by
    /// [`open_stream`](Self::open_stream); the query-only methods use
    /// [`index`](Self::index), which skips opening a source. The parse and the
    /// entry read share the remote source, so an uncached read opens ONE handle.
    pub(super) async fn load(&self) -> Result<Loaded, VolumeError> {
        let cache = Arc::clone(&self.cache);
        let archive_path = self.archive_path.clone();
        let format = self.format;
        let sfx_offset = self.sfx_offset;
        let password = self.password_snapshot();
        let runtime = self.host.runtime();
        // The parse stops with this future; the source handed back reads on.
        let waiting = Waiting::new();
        let while_waiting = waiting.reads();
        if let Some(native) = self.local_backing(None).await? {
            parse_blocking(&runtime, move || -> Result<Loaded, VolumeError> {
                let source = shifted_by(
                    sfx_offset,
                    Arc::new(
                        LocalArchiveFile::open(&archive_path, &native)
                            .map_err(|e| VolumeError::from_io_at(&e, &native))?,
                    ),
                );
                let index = cache
                    .index_for_opened(
                        &native,
                        while_waiting.of(Arc::clone(&source)),
                        format,
                        password.as_deref().map(String::as_str),
                    )
                    .map_err(to_volume_error)?;
                Ok((index, source, SourceLease::default()))
            })
            .await
        } else {
            let RemoteSource {
                size,
                mtime_nanos,
                source,
                lease,
            } = self.open_remote_source().await?;
            let parse_source = while_waiting.of(Arc::clone(&source));
            let path_for_parse = archive_path.clone();
            // A read is where a replaced later part would feed wrong bytes, so
            // this lookup checks a set's later parts (a round trip each); a
            // listing's (`index`) trusts them.
            let parsed = parse_blocking(&runtime, move || {
                cache
                    .index_for_source_checked(
                        &path_for_parse,
                        size,
                        mtime_nanos,
                        parse_source,
                        format,
                        password.as_deref().map(String::as_str),
                    )
                    .map_err(to_volume_error)
            })
            .await;
            match parsed {
                Ok(index) => Ok((index, source, lease)),
                Err(err) => {
                    lease.close().await;
                    Err(err)
                }
            }
        }
    }
}

impl ArchiveVolume {
    /// How many entries the archive lists, folders and `__MACOSX` ones included, with no tree
    /// built and none of a parse's limits. ❌ Only for an archive this app just wrote, which is
    /// how Compress checks one that [`index`](Self::index) would turn down for its size
    /// (`read/count.rs`). `sevenz_memory_kib` is what reading a 7z's header may take.
    ///
    /// # Errors
    ///
    /// A directory that isn't whole reads as a damaged archive's, and a refused read as the
    /// parent volume's own error.
    pub async fn count_entries(&self, sevenz_memory_kib: usize) -> Result<u64, VolumeError> {
        let format = self.format;
        let password = self.password_snapshot();
        let runtime = self.host.runtime();
        let count = move |source| {
            crate::read::count_entries(
                source,
                format,
                password.as_deref().map(String::as_str),
                sevenz_memory_kib,
            )
            .map_err(to_volume_error)
        };
        if let Some(native) = self.local_backing(None).await? {
            let archive_path = self.archive_path.clone();
            return parse_blocking(&runtime, move || {
                let file =
                    LocalArchiveFile::open(&archive_path, &native).map_err(|e| VolumeError::from_io_at(&e, &native))?;
                count(Arc::new(file))
            })
            .await;
        }
        let RemoteSource { source, lease, .. } = self.open_remote_source().await?;
        let counted = parse_blocking(&runtime, move || count(source)).await;
        lease.close().await;
        counted
    }

    /// What the probe finds in this volume's `.exe`: where an appended RAR archive starts
    /// (`offset`, `None` for a plain file) and what the look cost. `None` when the file
    /// can't be opened or stat'ed just now. The probe behind Enter on an
    /// `.exe`: scans at most [`SFX_SCAN_LIMIT`](crate::sfx::SFX_SCAN_LIMIT) bytes and needs
    /// the archive to parse from there ([`crate::sfx`]), then remembers the verdict in
    /// the host's cache by `(path, size, mtime)` (`known` is its lookup), so the next ask costs one stat.
    ///
    /// Reads through the same local `pread` or remote ranged-read source as a listing
    /// would, picked by `parent_is_local`, on the host's blocking pool.
    pub async fn sniff_sfx_offset(&self, known: crate::sfx::KnownVerdict) -> Option<crate::sfx::SfxSniff> {
        let archive_path = self.archive_path.clone();
        let runtime = self.host.runtime();
        let name = self.name.clone();
        if self.parent_is_local() {
            let native = self.native_backing().ok()?;
            return runtime
                .spawn_blocking(move || {
                    let meta = cmdr_fs::disk::metadata(&native).ok()?;
                    if !meta.is_file() {
                        return None;
                    }
                    let mtime = meta
                        .modified()
                        .ok()
                        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|since| since.as_nanos() as i128);
                    let open = || -> std::io::Result<Arc<dyn ArchiveByteSource>> {
                        Ok(Arc::new(LocalArchiveFile::open(&archive_path, &native)?))
                    };
                    crate::sfx::sniff(meta.len(), mtime, &name, &known, &open)
                })
                .await
                .ok()
                .flatten();
        }
        // A remote parent: `open_remote_source` is the one metadata round trip. A probe
        // volume has no offset yet, so its source is the plain remote one.
        debug_assert!(self.sfx_offset.is_none(), "probe an `.exe` through an unshifted volume");
        let RemoteSource {
            size,
            mtime_nanos,
            source,
            lease,
        } = self.open_remote_source_with(false, None).await.ok()?;
        let sniffed = runtime
            .spawn_blocking(move || {
                let open = || -> std::io::Result<Arc<dyn ArchiveByteSource>> { Ok(Arc::clone(&source)) };
                crate::sfx::sniff(size, mtime_nanos, &name, &known, &open)
            })
            .await
            .ok()
            .flatten();
        lease.close().await;
        sniffed
    }
}

/// A loaded archive: its index, a byte source, and the source's lease.
pub(super) type Loaded = (Arc<ArchiveIndex>, Arc<dyn ArchiveByteSource>, SourceLease);

/// What [`ArchiveVolume::open_remote_source`] builds.
pub(super) struct RemoteSource {
    size: u64,
    mtime_nanos: Option<i128>,
    source: Arc<dyn ArchiveByteSource>,
    lease: SourceLease,
}

/// `source` read from `offset` on when there is one, else as is.
pub(super) fn shifted_by(offset: Option<u64>, source: Arc<dyn ArchiveByteSource>) -> Arc<dyn ArchiveByteSource> {
    match offset {
        Some(offset) => Arc::new(crate::sfx::OffsetSource::new(source, offset)),
        None => source,
    }
}

/// Runs a blocking archive-parse closure on `runtime`'s blocking pool (the
/// host's, never an ambient one), mapping a `JoinError` — a PANIC inside the
/// closure — to a typed [`VolumeError`] instead of `expect`-aborting the whole
/// process.
///
/// This DELIBERATELY differs from the repo's usual expect-on-join idiom
/// (`spawn_blocking(...).await.expect("…the task is uncancelable")`): every path
/// here parses UNTRUSTED bytes, and a malformed archive can panic deep in the
/// zip decoder. That must surface as a handled error on the one path being read,
/// never take the app down. The closure is uncancelable, so the only `JoinError`
/// is a panic.
pub(super) async fn parse_blocking<T, F>(runtime: &Runtime, closure: F) -> Result<T, VolumeError>
where
    F: FnOnce() -> Result<T, VolumeError> + Send + 'static,
    T: Send + 'static,
{
    match runtime.spawn_blocking(closure).await {
        Ok(result) => result,
        Err(join_err) => Err(VolumeError::IoError {
            message: join_err.to_string().into(),
            raw_os_error: None,
        }),
    }
}

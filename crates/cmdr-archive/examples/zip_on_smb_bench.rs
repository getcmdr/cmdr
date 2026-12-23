//! How fast ONE entry comes out of a zip on an SMB share (a direct `SmbVolume`
//! parent), against the same zip on local disk, through the product's remote
//! byte source (`src/volume_remote_source.rs`). The numbers it produced:
//! `docs/notes/performance/zip-on-smb-extraction-bench.md`.
//!
//! ```text
//! SMB_PASSWORD=$(security find-internet-password -s <host> -w) \
//!   cargo run --release -p cmdr-archive --example zip_on_smb_bench -- \
//!   <host> <share> <user> <dir in share holding bench.zip> <local bench.zip> <entry>...
//! ```
//!
//! Read-only on the share. The parent is a counting wrapper around the SMB
//! volume, in one of two modes: handing out the share's held handle (what an
//! SMB parent does), or refusing one so every read goes by `read_range` (what
//! a parent without held handles gets, with the same read-ahead windows).

#![allow(
    clippy::disallowed_methods,
    reason = "a bench measures wall time; the crate-wide clock ban is about product code"
)]

use cmdr_archive::ArchiveVolume;
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{
    BatchScanResult, CopyScanResult, InMemoryVolume, ListingProgress, ScanBoundary, ScanConflict, SourceItemInfo,
    Volume, VolumeError, VolumeRandomReader,
};
use cmdr_smb::volume::{MountAnchor, SmbConnectionParams, connect_smb_volume};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const RUNS: usize = 5;
const MOUNT: &str = "/Volumes/zipbench";

fn say(line: &str) {
    std::io::Write::write_all(&mut std::io::stdout(), format!("{line}\n").as_bytes()).expect("stdout");
}

/// What the wrapper offers the archive.
#[derive(Clone, Copy)]
enum Mode {
    /// The inner volume's held handle (`open_random_reader`), as SMB offers.
    HeldHandle,
    /// No held handle: every backend read is a `read_range`.
    RangeOnly,
}

/// Every backend read the archive made, by either route.
#[derive(Default)]
struct Stats {
    opens: AtomicU64,
    closes: AtomicU64,
    sizes: Mutex<Vec<usize>>,
}

impl Stats {
    fn note(&self, len: usize) {
        self.sizes.lock().expect("lock").push(len);
    }

    fn reset(&self) {
        self.opens.store(0, Ordering::Relaxed);
        self.closes.store(0, Ordering::Relaxed);
        self.sizes.lock().expect("lock").clear();
    }
}

/// A parent volume that delegates to `inner` and counts every backend read.
struct BenchParent {
    inner: Arc<dyn Volume>,
    mode: Mode,
    stats: Arc<Stats>,
}

impl BenchParent {
    fn new(inner: Arc<dyn Volume>, mode: Mode) -> Self {
        Self {
            inner,
            mode,
            stats: Arc::new(Stats::default()),
        }
    }
}

/// The inner volume's held reader, counted.
struct CountingReader {
    inner: Box<dyn VolumeRandomReader>,
    stats: Arc<Stats>,
}

impl VolumeRandomReader for CountingReader {
    fn size(&self) -> u64 {
        self.inner.size()
    }
    fn read_at(&self, offset: u64, len: usize) -> Fut<'_, Result<Vec<u8>, VolumeError>> {
        self.stats.note(len);
        self.inner.read_at(offset, len)
    }
    fn close(self: Box<Self>) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send>> {
        self.stats.closes.fetch_add(1, Ordering::Relaxed);
        self.inner.close()
    }
}

type Fut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

impl Volume for BenchParent {
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn root(&self) -> &AppPath {
        self.inner.root()
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn supports_local_fs_access(&self) -> bool {
        self.inner.supports_local_fs_access()
    }
    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Fut<'a, Result<Vec<FileEntry>, VolumeError>> {
        self.inner.list_directory(path, on_progress)
    }
    fn get_metadata<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<FileEntry, VolumeError>> {
        self.inner.get_metadata(path)
    }
    fn exists<'a>(&'a self, path: &'a AppPath) -> Fut<'a, bool> {
        self.inner.exists(path)
    }
    fn is_directory<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<bool, VolumeError>> {
        self.inner.is_directory(path)
    }
    fn parent_for_dot_dot<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<AppPathBuf, VolumeError>> {
        self.inner.parent_for_dot_dot(path)
    }
    fn read_range<'a>(&'a self, path: &'a AppPath, offset: u64, len: usize) -> Fut<'a, Result<Vec<u8>, VolumeError>> {
        self.stats.note(len);
        self.inner.read_range(path, offset, len)
    }
    fn open_random_reader<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Fut<'a, Result<Box<dyn VolumeRandomReader>, VolumeError>> {
        Box::pin(async move {
            if matches!(self.mode, Mode::RangeOnly) {
                return Err(VolumeError::NotSupported);
            }
            let inner = self.inner.open_random_reader(path).await?;
            self.stats.opens.fetch_add(1, Ordering::Relaxed);
            Ok(Box::new(CountingReader {
                inner,
                stats: Arc::clone(&self.stats),
            }) as Box<dyn VolumeRandomReader>)
        })
    }
    fn scan_for_copy<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<CopyScanResult, VolumeError>> {
        self.inner.scan_for_copy(path)
    }
    fn scan_for_copy_batch_with_boundary<'a>(
        &'a self,
        paths: &'a [AppPathBuf],
        boundary: &'a ScanBoundary<'a>,
    ) -> Fut<'a, Result<BatchScanResult, VolumeError>> {
        self.inner.scan_for_copy_batch_with_boundary(paths, boundary)
    }
    fn scan_for_conflicts<'a>(
        &'a self,
        items: &'a [SourceItemInfo],
        dest: &'a AppPath,
    ) -> Fut<'a, Result<Vec<ScanConflict>, VolumeError>> {
        self.inner.scan_for_conflicts(items, dest)
    }
}

fn path(text: &str) -> AppPathBuf {
    AppPathBuf::from_native_row(std::path::Path::new(text)).expect("an app path")
}

/// One run: a fresh `ArchiveVolume` (so the parse is cold, as on a first Quick
/// Look), then the parse time and the drain time of `entry`'s read stream.
async fn one_run(parent: Arc<dyn Volume>, zip: &str, entry: &str) -> (Duration, Duration, u64) {
    let format = cmdr_archive::format_for_name(zip).expect("a zip");
    let volume = ArchiveVolume::new_at(parent, path(zip), format, VolumeHost::detached());
    let start = Instant::now();
    volume.index().await.expect("parse");
    let parsed = start.elapsed();
    let start = Instant::now();
    let mut stream = volume
        .open_read_stream(&path(&format!("{zip}/{entry}")))
        .await
        .expect("open entry");
    let mut bytes = 0u64;
    while let Some(chunk) = stream.next_chunk().await {
        bytes += chunk.expect("chunk").len() as u64;
    }
    (parsed, start.elapsed(), bytes)
}

fn stats(mut runs: Vec<Duration>) -> String {
    runs.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    format!(
        "median {:.0} ms (min {:.0}, max {:.0})",
        ms(runs[runs.len() / 2]),
        ms(runs[0]),
        ms(runs[runs.len() - 1])
    )
}

fn size_pattern(sizes: &[usize]) -> String {
    let mut buckets: Vec<(usize, usize)> = Vec::new();
    for &s in sizes {
        match buckets.iter_mut().find(|(size, _)| *size == s) {
            Some((_, n)) => *n += 1,
            None => buckets.push((s, 1)),
        }
    }
    buckets.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
    let top: Vec<String> = buckets.iter().take(6).map(|(s, n)| format!("{n}x{s}")).collect();
    let min = sizes.iter().min().copied().unwrap_or(0);
    let max = sizes.iter().max().copied().unwrap_or(0);
    format!("min {min}, max {max}, most common: {}", top.join(", "))
}

async fn bench(label: &str, parent: Arc<BenchParent>, zip: &str, entry: &str) {
    let (mut parse, mut drain) = (Vec::new(), Vec::new());
    let mut last = (0, 0, Vec::new(), 0);
    for _ in 0..RUNS {
        parent.stats.reset();
        let (p, d, bytes) = one_run(Arc::clone(&parent) as Arc<dyn Volume>, zip, entry).await;
        parse.push(p);
        drain.push(d);
        last = (
            parent.stats.opens.load(Ordering::Relaxed),
            parent.stats.closes.load(Ordering::Relaxed),
            parent.stats.sizes.lock().expect("lock").clone(),
            bytes,
        );
    }
    let total_ms = {
        let mut d = drain.clone();
        d.sort();
        d[d.len() / 2].as_secs_f64()
    };
    say(&format!(
        "{entry} | {label} | extract {} | {:.1} MB/s of entry | parse {}",
        stats(drain),
        last.3 as f64 / 1e6 / total_ms,
        stats(parse)
    ));
    if !last.2.is_empty() {
        say(&format!(
            "    handles opened {}, closed {}; backend reads {} ({} bytes); sizes: {}",
            last.0,
            last.1,
            last.2.len(),
            last.2.iter().sum::<usize>(),
            size_pattern(&last.2)
        ));
    }
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [host, share, user, dir, local_zip, entries @ ..] = args.as_slice() else {
        panic!("usage: <host> <share> <user> <dir in share> <local bench.zip> <entry>...");
    };
    let password = std::env::var("SMB_PASSWORD").expect("SMB_PASSWORD");
    let params = SmbConnectionParams::new(host, share, 445, Some(user), Some(&password));
    let id = cmdr_fs::volume::smb_volume_id(host, 445, share).into_unswept();
    let smb: Arc<dyn Volume> = Arc::new(
        connect_smb_volume(
            share,
            MountAnchor::at_share_root(MOUNT),
            &cmdr_fs::testing::test_volume_id(&id),
            params,
            VolumeHost::detached(),
        )
        .await
        .expect("connect"),
    );
    let local: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("local").with_local_fs_access());
    let smb_zip = format!("{MOUNT}/{dir}/bench.zip");

    // A warm-up so the first measured run doesn't pay the session's first open.
    one_run(Arc::clone(&smb), &smb_zip, &entries[0]).await;

    for entry in entries {
        bench(
            "local",
            Arc::new(BenchParent::new(Arc::clone(&local), Mode::HeldHandle)),
            local_zip,
            entry,
        )
        .await;
        for (label, mode) in [
            ("smb held handle (product)", Mode::HeldHandle),
            ("smb by range (no held handle)", Mode::RangeOnly),
        ] {
            bench(
                label,
                Arc::new(BenchParent::new(Arc::clone(&smb), mode)),
                &smb_zip,
                entry,
            )
            .await;
        }
    }
}

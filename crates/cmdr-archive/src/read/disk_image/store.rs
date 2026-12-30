//! Reading one item out of an opened image: a file's bytes, any item's attributes, and the
//! image's check.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use atlas_fs_core::fs::Stream;
use cmdr_fs::metadata::Xattr;
use cmdr_fs::rt::Runtime;

use super::super::error::ArchiveError;
use super::super::reader::{ArchiveEntryReader, CHUNK_SIZE, ChunkTx};
use super::super::source::ArchiveByteSource;
use super::check::{CheckProgress, Verdict};
use super::{Image, Member, damaged, facts, unsupported};

/// The read handles behind a disk image's tree.
pub(in crate::read) struct DiskImageStore {
    image: Arc<Image>,
    files: HashMap<Arc<str>, Member>,
    folders: HashMap<String, Member>,
}

impl DiskImageStore {
    pub(in crate::read) fn new(
        image: Image,
        folders: HashMap<String, Member>,
        files: HashMap<Arc<str>, Member>,
    ) -> Self {
        Self {
            image: Arc::new(image),
            files,
            folders,
        }
    }

    /// Opens a streaming reader over the file at `inner`, which the tree lists at `size`.
    ///
    /// Out of a file on this machine, nothing is handed over before the image was checked
    /// once, whoever reads. A copy checks first, with progress
    /// ([`check`](Self::check)), so its reads find the verdict there.
    pub(in crate::read) fn open_read(
        &self,
        inner: &str,
        size: Option<u64>,
        source: Arc<dyn ArchiveByteSource>,
        runtime: &Runtime,
    ) -> Result<ArchiveEntryReader, ArchiveError> {
        let member = self
            .files
            .get(inner)
            .copied()
            .ok_or_else(|| ArchiveError::NotFound(inner.to_string()))?;
        let image = Arc::clone(&self.image);
        Ok(ArchiveEntryReader::spawn_with(runtime, size, move |tx| {
            let tx = Arc::new(tx);
            if let Err(error) = image.send_file(member, size, &source, &tx) {
                tx.send_err(error);
            }
        }))
    }

    /// Whether `inner` may carry attributes: only a read says.
    pub(in crate::read) fn holds(&self, inner: &str) -> bool {
        self.files.contains_key(inner) || self.folders.contains_key(inner)
    }

    /// The attributes of the item at `inner`, read now. Dropping the future stops the read.
    pub(in crate::read) async fn xattrs(
        &self,
        inner: &str,
        source: Arc<dyn ArchiveByteSource>,
        runtime: &Runtime,
    ) -> Result<Vec<Xattr>, ArchiveError> {
        let Some(member) = self.files.get(inner).or_else(|| self.folders.get(inner)).copied() else {
            return Ok(Vec::new());
        };
        let image = Arc::clone(&self.image);
        let waiting = Arc::new(());
        let wanted = Arc::downgrade(&waiting);
        blocking(runtime, move || {
            let _bound = image.bytes.bind(source, still_held(wanted));
            let volume = image.volume(member)?;
            facts::xattrs(&image.bytes, volume.files.as_ref(), volume.kind, member.node)
        })
        .await
    }

    /// Compares the image with its own checksums, once: a later call answers what the first
    /// found. Dropping the future stops it.
    pub(in crate::read) async fn check(
        &self,
        source: Arc<dyn ArchiveByteSource>,
        runtime: &Runtime,
        report: impl Fn(CheckProgress) + Send + 'static,
    ) -> Result<Verdict, ArchiveError> {
        let image = Arc::clone(&self.image);
        let waiting = Arc::new(());
        let wanted = Arc::downgrade(&waiting);
        blocking(runtime, move || {
            image
                .checksums
                .check(&image.bytes, &source, still_held(wanted), &report)
        })
        .await
    }

    /// Whether it carries checksums, or could, and no check found every byte to match.
    pub(in crate::read) fn goes_unchecked(&self) -> bool {
        !self.image.checksums.found_whole() && !self.image.is_bare_disc()
    }
}

/// Runs `work` on the blocking pool. Its panics are ours, not the library's.
async fn blocking<T: Send + 'static>(
    runtime: &Runtime,
    work: impl FnOnce() -> Result<T, ArchiveError> + Send + 'static,
) -> Result<T, ArchiveError> {
    match runtime.spawn_blocking(work).await {
        Ok(answer) => answer,
        Err(_) => Err(damaged("reading it stopped")),
    }
}

/// Wanted as long as somebody holds the other end.
fn still_held(waiting: Weak<()>) -> Arc<dyn Fn() -> bool + Send + Sync> {
    Arc::new(move || waiting.strong_count() > 0)
}

impl Image {
    fn volume(&self, member: Member) -> Result<&super::ImageVolume, ArchiveError> {
        self.volumes
            .get(member.volume)
            .ok_or_else(|| damaged("an item of no volume"))
    }

    fn send_file(
        &self,
        member: Member,
        size: Option<u64>,
        source: &Arc<dyn ArchiveByteSource>,
        tx: &Arc<ChunkTx>,
    ) -> Result<(), ArchiveError> {
        let wanted = || {
            let tx = Arc::clone(tx);
            Arc::new(move || !tx.is_closed()) as Arc<dyn Fn() -> bool + Send + Sync>
        };
        if source.is_near() {
            self.checksums.check(&self.bytes, source, wanted(), &|_| {})?;
        }
        let _bound = self.bytes.bind(Arc::clone(source), wanted());
        let volume = self.volume(member)?;
        let content = self.bytes.call(|| volume.files.open(member.node, Stream::Data))?;
        // The library lists no size for a file it can't make sense of. ❌ Never whatever a
        // read of it happens to give.
        let size = size.ok_or_else(|| unsupported("a file of unknown size"))?;
        if content.len() != size {
            return Err(damaged(format!(
                "a file of {} bytes, listed with {size}",
                content.len()
            )));
        }
        let mut at = 0;
        while at < size {
            let step = usize::try_from(size - at).unwrap_or(usize::MAX).min(CHUNK_SIZE);
            let mut chunk = vec![0; step];
            self.bytes.call(|| content.read_at(at, &mut chunk))?;
            at += step as u64;
            if at == size {
                // Before the last bytes: whoever has them all takes the file for whole.
                source.still_as_opened()?;
            }
            if !tx.send(chunk) {
                return Ok(());
            }
        }
        Ok(())
    }
}

/// See [`super::fuzz`]. Budgets keep one input quick: what's fuzzed is the parsing.
#[cfg(feature = "fuzzing")]
pub(super) fn fuzz(data: &[u8]) {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::super::raw::TreeLimits;
    use super::super::source::BytesSource;

    const NODES: usize = 2_000;
    const READS: u64 = 20_000;

    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(resealed(data)));
    let limits = TreeLimits {
        nodes: NODES,
        path_bytes: 1024 * 1024,
    };
    let Ok(super::Parsed {
        entries,
        folders,
        image,
    }) = super::parse(Arc::clone(&source), limits)
    else {
        return;
    };
    for (entry, _) in &entries {
        // A name with a `/` of its own would put the item into a folder the image hasn't got.
        assert!(
            entry
                .name
                .rsplit_once('/')
                .is_none_or(|(folder, _)| folders.contains_key(folder))
                && !entry.name.split('/').any(|part| matches!(part, "" | "." | "..")),
            "an item's path leads elsewhere: {:?}",
            entry.name
        );
    }
    let reads = Arc::new(AtomicU64::new(0));
    let within = || {
        let reads = Arc::clone(&reads);
        Arc::new(move || reads.fetch_add(1, Ordering::Relaxed) < READS) as Arc<dyn Fn() -> bool + Send + Sync>
    };
    let _ = image.checksums.check(&image.bytes, &source, within(), &|_| {});
    let _bound = image.bytes.bind(Arc::clone(&source), within());
    for member in entries.iter().map(|(_, member)| member).chain(folders.values()) {
        let Ok(volume) = image.volume(*member) else { continue };
        let _ = facts::xattrs(&image.bytes, volume.files.as_ref(), volume.kind, member.node);
        let mut start = [0; 4096];
        let _ = image.bytes.call(|| {
            let content = volume.files.open(member.node, Stream::Data)?;
            let len = usize::try_from(content.len()).unwrap_or(usize::MAX).min(start.len());
            content.read_at(0, &mut start[..len])
        });
    }
}

/// `data` with the checksum of every APFS block and every UDF descriptor in it made right again.
/// The libraries refuse one whose checksum is off, so without this a changed byte would never
/// reach their parsers.
#[cfg(any(test, feature = "fuzzing"))]
pub(super) fn resealed(data: &[u8]) -> Vec<u8> {
    const BLOCK: usize = 4096;
    const MODULUS: u64 = 0xffff_ffff;

    let mut data = data.to_vec();
    reseal_udf(&mut data);
    let is_apfs = |block: &[u8; BLOCK]| block.get(32..36) == Some(b"NXSB");
    if !data.as_chunks().0.iter().any(is_apfs) {
        return data;
    }
    for block in data.as_chunks_mut::<BLOCK>().0 {
        let (sum, body) = block.split_at_mut(8);
        if sum.iter().all(|byte| *byte == 0) {
            continue;
        }
        let (mut low, mut high) = (0, 0);
        for word in body.as_chunks::<4>().0 {
            low = (low + u64::from(u32::from_le_bytes(*word))) % MODULUS;
            high = (high + low) % MODULUS;
        }
        let first = MODULUS - (low + high) % MODULUS;
        let second = MODULUS - (low + first) % MODULUS;
        sum.copy_from_slice(&(second << 32 | first).to_le_bytes());
    }
    data
}

/// A UDF descriptor starts with a tag of 16 bytes: what it is, a CRC of what follows, and a sum
/// of the tag itself.
#[cfg(any(test, feature = "fuzzing"))]
fn reseal_udf(data: &mut [u8]) {
    const TAG: usize = 16;
    const LONGEST: usize = 2048 - TAG;

    let is_udf = |sector: &[u8; 2048]| matches!(&sector[1..6], b"NSR02" | b"NSR03");
    if !data.as_chunks().0.iter().take(64).any(is_udf) {
        return;
    }
    // From the end, since a folder's entries can sit inside the folder's own descriptor.
    for at in (0..data.len().saturating_sub(TAG)).step_by(4).rev() {
        let (tag, rest) = data[at..].split_at_mut(TAG);
        let kind = u16::from_le_bytes([tag[0], tag[1]]);
        let len = usize::from(u16::from_le_bytes([tag[10], tag[11]]));
        let is_tag = matches!(kind, 1..=9 | 256..=266) && matches!(tag[2..4], [2 | 3, 0]) && tag[5] == 0;
        let Some(body) = rest.get(..len).filter(|_| is_tag && (1..=LONGEST).contains(&len)) else {
            continue;
        };
        let crc = body.iter().fold(0_u16, |crc, byte| {
            (0..8).fold(crc ^ u16::from(*byte) << 8, |crc, _| {
                if crc & 0x8000 == 0 { crc << 1 } else { crc << 1 ^ 0x1021 }
            })
        });
        tag[8..10].copy_from_slice(&crc.to_le_bytes());
        tag[4] = 0;
        tag[4] = tag.iter().fold(0, |sum: u8, byte| sum.wrapping_add(*byte));
    }
}

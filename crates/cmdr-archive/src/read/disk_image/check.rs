//! Checking an image against its own checksums, which the library doesn't do: with one byte
//! flipped, a stored or an LZFSE chunk comes out wrong without a word
//! (`docs/notes/disk-image-proof-2026-12.md`, rule 6).
//!
//! What `hdiutil verify` checks: each partition's CRC-32 over its unpacked bytes, and the
//! master CRC-32 over the partitions' checksums. A chunk marked "ignore" is in neither.
//! `container.rs` holds the tables' shape, which no checksum covers.
//!
//! The verdict is kept for the life of the opened image, so one image is checked once. A
//! check that was given up, whose reads failed, or whose file was written to meanwhile keeps
//! none. Another file under the image's name is another opened image (`read/cache.rs`).

use std::sync::{Arc, OnceLock};

use atlas_dmg::crc;
use atlas_fs_core::io::block::BlockSource;

use super::super::error::ArchiveError;
use super::super::source::ArchiveByteSource;
use super::bytes::{ImageBytes, StillWanted};
use super::container::SECTOR;
use super::damaged;

/// How much is unpacked between two looks at the progress.
const STEP: u64 = 1024 * 1024;

/// How far a check has come, in unpacked bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CheckProgress {
    pub(crate) done: u64,
    pub(crate) total: u64,
}

/// What a finished check found. A mismatch is an error instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::read) enum Verdict {
    /// Every byte matches the image's checksums.
    Whole,
    /// The image has no checksums to compare with.
    NothingToCompare,
}

/// A stored checksum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Checksum {
    /// None, or one of a kind `hdiutil` doesn't write.
    None,
    Crc32(u32),
}

/// Chunks as the check meets them, in order.
#[derive(Debug, Clone, Copy)]
pub(super) enum ChunkRun {
    /// Unpacked or stored bytes.
    Bytes { sectors: u64 },
    /// Zeros the table only claims, so never read: a few bytes can claim exabytes.
    Zeros { sectors: u64 },
    /// Free space nobody checks.
    Ignored { sectors: u64 },
}

/// One partition's chunks and checksum.
pub(super) struct ChunkTable {
    pub(super) first: u64,
    pub(super) sectors: u64,
    pub(super) runs: Vec<ChunkRun>,
    pub(super) checksum: Checksum,
}

/// An image's checksums, and the verdict once somebody asked.
pub(super) struct Checksums {
    tables: Vec<ChunkTable>,
    master: Checksum,
    disk_sectors: u64,
    disk: Option<Arc<dyn BlockSource>>,
    verdict: OnceLock<Result<Verdict, ArchiveError>>,
}

impl Checksums {
    /// The checksums of an image without a trailer, which has none.
    pub(super) fn none() -> Self {
        Self {
            tables: Vec::new(),
            master: Checksum::None,
            disk_sectors: 0,
            disk: None,
            verdict: OnceLock::new(),
        }
    }

    pub(super) fn of(tables: Vec<ChunkTable>, master: Checksum, disk_sectors: u64, disk: Arc<dyn BlockSource>) -> Self {
        Self {
            tables,
            master,
            disk_sectors,
            disk: Some(disk),
            verdict: OnceLock::new(),
        }
    }

    /// Whether the image has checksums to compare with. Says nothing about a match.
    fn can_compare(&self) -> bool {
        self.disk.is_some()
            && self
                .tables
                .iter()
                .all(|table| table.checksum != Checksum::None || table.reads_nothing())
    }

    /// Whether the disk is in a UDIF container, which is where checksums are.
    pub(super) fn has_a_container(&self) -> bool {
        self.disk.is_some()
    }

    /// Whether a check compared every byte and found no mismatch.
    pub(super) fn found_whole(&self) -> bool {
        matches!(self.verdict.get(), Some(Ok(Verdict::Whole)))
    }

    /// Compares the whole image with its checksums, or answers what the first check found.
    ///
    /// # Errors
    ///
    /// `Damaged` for a mismatch; a read's own error, the file written to during the check
    /// included, or once `wanted` says no.
    pub(super) fn check(
        &self,
        bytes: &Arc<ImageBytes>,
        source: &Arc<dyn ArchiveByteSource>,
        wanted: StillWanted,
        report: &dyn Fn(CheckProgress),
    ) -> Result<Verdict, ArchiveError> {
        if let Some(verdict) = self.verdict.get() {
            return verdict.clone();
        }
        let _bound = bytes.bind(Arc::clone(source), wanted);
        let verdict = self.compare(bytes, report);
        // What was found holds for a file nobody wrote to meanwhile, and for no other.
        source.still_as_opened()?;
        if matches!(verdict, Ok(_) | Err(ArchiveError::DiskImage { .. })) {
            // Two readers may have checked at once; they found the same.
            let _ = self.verdict.set(verdict.clone());
        }
        verdict
    }

    fn compare(&self, bytes: &ImageBytes, report: &dyn Fn(CheckProgress)) -> Result<Verdict, ArchiveError> {
        let Some(disk) = &self.disk else {
            return Ok(Verdict::NothingToCompare);
        };
        self.covers_the_disk()?;
        self.compare_master()?;
        let total = self
            .tables
            .iter()
            .map(ChunkTable::bytes_to_read)
            .fold(0, u64::saturating_add);
        let mut done = 0;
        report(CheckProgress { done, total });
        let mut buf = Vec::new();
        for table in &self.tables {
            let Checksum::Crc32(expected) = table.checksum else {
                continue;
            };
            let mut found = 0;
            let mut at = table.first.saturating_mul(SECTOR);
            for run in &table.runs {
                match *run {
                    ChunkRun::Ignored { sectors } => at += sectors.saturating_mul(SECTOR),
                    ChunkRun::Zeros { sectors } => {
                        let len = sectors.saturating_mul(SECTOR);
                        found = crc::combine(found, zeros(len), len);
                        at += len;
                    }
                    ChunkRun::Bytes { sectors } => {
                        let end = at + sectors.saturating_mul(SECTOR);
                        while at < end {
                            let step = STEP.min(end - at);
                            buf.resize(usize::try_from(step).unwrap_or(0), 0);
                            bytes.call(|| disk.read_at(at, &mut buf))?;
                            found = crc::combine(found, crc::crc32(&buf), step);
                            at += step;
                            done += step;
                            report(CheckProgress { done, total });
                        }
                    }
                }
            }
            if found != expected {
                return Err(damaged("a partition doesn't match its checksum"));
            }
        }
        Ok(if self.can_compare() {
            Verdict::Whole
        } else {
            Verdict::NothingToCompare
        })
    }

    /// The partitions' tables cover the disk, each sector once: one no table covers reads as
    /// zeros, and nothing would say so.
    fn covers_the_disk(&self) -> Result<(), ArchiveError> {
        let mut spans: Vec<(u64, u64)> = self.tables.iter().map(|table| (table.first, table.sectors)).collect();
        spans.sort_unstable();
        let mut next = 0;
        for (first, sectors) in spans {
            if first != next {
                return Err(damaged("chunk tables that don't cover the disk"));
            }
            next = first.saturating_add(sectors);
        }
        if next == self.disk_sectors {
            Ok(())
        } else {
            Err(damaged("chunk tables that stop before the disk does"))
        }
    }

    fn compare_master(&self) -> Result<(), ArchiveError> {
        let Checksum::Crc32(expected) = self.master else {
            return Ok(());
        };
        let mut all = Vec::with_capacity(self.tables.len() * 4);
        for table in &self.tables {
            if let Checksum::Crc32(checksum) = table.checksum {
                all.extend_from_slice(&checksum.to_be_bytes());
            }
        }
        if crc::crc32(&all) == expected {
            Ok(())
        } else {
            Err(damaged("the partitions' checksums don't match the image's"))
        }
    }
}

impl ChunkTable {
    fn bytes_to_read(&self) -> u64 {
        self.runs
            .iter()
            .map(|run| match run {
                ChunkRun::Bytes { sectors } => sectors.saturating_mul(SECTOR),
                ChunkRun::Zeros { .. } | ChunkRun::Ignored { .. } => 0,
            })
            .fold(0, u64::saturating_add)
    }

    fn reads_nothing(&self) -> bool {
        self.bytes_to_read() == 0
    }
}

/// The CRC-32 of `len` zero bytes, by doubling.
fn zeros(len: u64) -> u32 {
    let (mut sum, mut run) = (0, crc::crc32(&[0]));
    let mut run_len: u64 = 1;
    let mut left = len;
    while left > 0 {
        if left & 1 == 1 {
            sum = crc::combine(sum, run, run_len);
        }
        left >>= 1;
        if left > 0 {
            run = crc::combine(run, run, run_len);
            run_len <<= 1;
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_of_zeros_has_the_checksum_of_its_bytes() {
        for len in [0, 1, 2, 3, 511, 512, 4097, 100_000] {
            assert_eq!(zeros(len as u64), crc::crc32(&vec![0; len]), "{len}");
        }
        // Exabytes at once.
        let _ = zeros(u64::MAX);
    }
}

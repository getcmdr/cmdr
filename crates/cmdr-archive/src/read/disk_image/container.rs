//! What an image file is, and the volumes in it.
//!
//! A UDIF image says what it is in its LAST 512 bytes (`koly`), which name its property
//! list, which names each partition's chunks. All of that is checked and capped here before
//! the library reads it: the library allows a 256 MiB property list and, without a trailer
//! at the end, hunts for one through 512 MiB.

use std::sync::Arc;

use atlas_apfs as apfs;
use atlas_dmg::plist;
use atlas_dmg::udif::UdifSource;
use atlas_fs_core::fs::{FileSystem, JournalState, VolumeRole, VolumeState};
use atlas_fs_core::io::block::BlockSource;
use atlas_hfsplus as hfsplus;
use atlas_partition::{self as partition, TypeHint};
use cmdr_fs::volume::DiskImageFault;

use super::super::error::ArchiveError;
use super::bytes::ImageBytes;
use super::check::{Checksum, Checksums, ChunkRun, ChunkTable};
use super::disc;
use super::disk::{ApfsDisk, Disk};
use super::{ImageVolume, VolumeKind, damaged, disk_image, facts, unsupported};

/// The longest property list read. The biggest of 24 makers' images has 115 KB.
const MAX_PROPERTY_LIST_BYTES: u64 = 8 * 1024 * 1024;

/// The most one chunk may hold, packed or unpacked. Makers' images go up to 4 MiB, and
/// decoding one holds both in memory.
const MAX_CHUNK_BYTES: u64 = 32 * 1024 * 1024;

/// The most volumes one image may hold. A disk's own maps allow 128 partitions.
const MAX_VOLUMES: usize = 256;

pub(super) const SECTOR: u64 = 512;
const TRAILER: usize = 512;

const CHUNK_ZERO: u32 = 0;
const CHUNK_RAW: u32 = 1;
const CHUNK_IGNORE: u32 = 2;
const CHUNK_COMMENT: u32 = 0x7fff_fffe;
const CHUNK_END: u32 = 0xffff_ffff;

/// Opens the disk an image file holds, with what its checksums cover.
pub(super) fn open(bytes: &Arc<ImageBytes>) -> Result<(Arc<dyn BlockSource>, Checksums), ArchiveError> {
    let size = bytes.len();
    let mut head = [0; 8];
    let mut tail = [0; TRAILER];
    if size < TRAILER as u64 {
        return Err(damaged("too short for a disk image"));
    }
    bytes.call(|| {
        // The end first: a remote source fetches the property list along with it.
        bytes.read_at(size - TRAILER as u64, &mut tail)?;
        bytes.read_at(0, &mut head)
    })?;
    if head == *b"encrcdsa" || tail.ends_with(b"cdsaencr") {
        return Err(disk_image(DiskImageFault::Encrypted, "the image is encrypted"));
    }
    if head.starts_with(b"sprs") {
        return Err(unsupported("a sparse image"));
    }
    if head.starts_with(b"shdw") {
        return Err(unsupported("an ASIF image"));
    }
    if !tail.starts_with(b"koly") {
        // `hdiutil`'s read-write images (UDRW) are the disk itself, with no trailer and so
        // no checksums. The partition map or the volume header says whether this is one.
        let disk: Arc<dyn BlockSource> = Arc::clone(bytes) as Arc<dyn BlockSource>;
        return Ok((disk, Checksums::none()));
    }
    let trailer = Trailer::parse(&tail, size)?;
    let mut list = vec![0; trailer.list_len];
    bytes.call(|| bytes.read_at(trailer.list_offset, &mut list))?;
    let list = bytes.call(|| plist::parse(&list))?;
    let tables = chunk_tables(&list, &trailer)?;
    let file: Arc<dyn BlockSource> = Arc::clone(bytes) as Arc<dyn BlockSource>;
    let disk = Disk::of(bytes, Arc::new(bytes.call(|| UdifSource::new(file))?));
    let checksums = Checksums::of(tables, trailer.master, trailer.sectors, Arc::clone(&disk));
    Ok((disk, checksums))
}

/// What the trailer says, held to the file it's in.
struct Trailer {
    list_offset: u64,
    list_len: usize,
    sectors: u64,
    master: Checksum,
}

impl Trailer {
    fn parse(tail: &[u8; TRAILER], size: u64) -> Result<Self, ArchiveError> {
        let version = be32(tail, 4)?;
        if version != 4 || be32(tail, 8)? != TRAILER as u32 {
            return Err(unsupported(format!("disk image version {version}")));
        }
        if be32(tail, 60)? > 1 {
            return Err(unsupported("an image in several parts"));
        }
        let (list_offset, list_len) = (be64(tail, 216)?, be64(tail, 224)?);
        let inside = list_offset
            .checked_add(list_len)
            .is_some_and(|end| end <= size - TRAILER as u64);
        if list_len == 0 || !inside {
            return Err(damaged("the property list is outside the file"));
        }
        if list_len > MAX_PROPERTY_LIST_BYTES {
            return Err(ArchiveError::TooLarge(format!("a property list that takes {list_len}")));
        }
        Ok(Self {
            list_offset,
            list_len: usize::try_from(list_len).map_err(|_| damaged("the property list is too long"))?,
            sectors: be64(tail, 492)?,
            master: checksum(tail, 352)?,
        })
    }
}

/// The checksum record at `at`: its type, its length in bits, and its value.
fn checksum(bytes: &[u8], at: usize) -> Result<Checksum, ArchiveError> {
    let (kind, bits) = (be32(bytes, at)?, be32(bytes, at + 4)?);
    Ok(match (kind, bits) {
        (2, 32) => Checksum::Crc32(be32(bytes, at + 8)?),
        _ => Checksum::None,
    })
}

/// Every partition's chunk table, from the property list.
fn chunk_tables(list: &plist::Value, trailer: &Trailer) -> Result<Vec<ChunkTable>, ArchiveError> {
    let blocks = list
        .get("resource-fork")
        .and_then(|fork| fork.get("blkx"))
        .and_then(plist::Value::as_array)
        .ok_or_else(|| damaged("no chunk tables"))?;
    blocks
        .iter()
        .map(|block| {
            let table = block
                .get("Data")
                .and_then(plist::Value::as_data)
                .ok_or_else(|| damaged("a chunk table without data"))?;
            chunk_table(table, trailer.sectors)
        })
        .collect()
}

const TABLE_HEADER: usize = 204;
const TABLE_ENTRY: usize = 40;

/// One partition's table: what it covers, and its chunks in order.
fn chunk_table(table: &[u8], disk_sectors: u64) -> Result<ChunkTable, ArchiveError> {
    if !table.starts_with(b"mish") {
        return Err(damaged("a chunk table of another kind"));
    }
    let (first, sectors) = (be64(table, 8)?, be64(table, 16)?);
    if first.checked_add(sectors).is_none_or(|end| end > disk_sectors) {
        return Err(damaged("a chunk table past the disk's end"));
    }
    let count = usize::try_from(be32(table, 200)?).unwrap_or(usize::MAX);
    let entries = table.get(TABLE_HEADER..).unwrap_or_default();
    if count > entries.len() / TABLE_ENTRY {
        return Err(damaged("a chunk table cut short"));
    }
    let mut runs = Vec::with_capacity(count);
    let mut next = 0;
    for entry in entries.as_chunks::<TABLE_ENTRY>().0.iter().take(count) {
        let kind = be32(entry, 0)?;
        if matches!(kind, CHUNK_COMMENT | CHUNK_END) {
            continue;
        }
        let (sector, len, packed) = (be64(entry, 8)?, be64(entry, 16)?, be64(entry, 32)?);
        // A hole between chunks reads as zeros, and no checksum covers where a chunk sits:
        // a table is whole only when each one starts where the last ended.
        if sector != next {
            return Err(damaged("chunks that don't follow each other"));
        }
        next = sector
            .checked_add(len)
            .filter(|end| *end <= sectors)
            .ok_or_else(|| damaged("a chunk past its partition's end"))?;
        let unpacked = len.saturating_mul(SECTOR);
        match kind {
            CHUNK_ZERO | CHUNK_IGNORE => {}
            CHUNK_RAW if packed != unpacked => return Err(damaged("a stored chunk of another size")),
            CHUNK_RAW => {}
            _ if unpacked > MAX_CHUNK_BYTES || packed > MAX_CHUNK_BYTES => {
                return Err(ArchiveError::TooLarge(format!(
                    "a chunk that unpacks from {packed} to {unpacked}"
                )));
            }
            _ => {}
        }
        runs.push(match kind {
            CHUNK_IGNORE => ChunkRun::Ignored { sectors: len },
            CHUNK_ZERO => ChunkRun::Zeros { sectors: len },
            _ => ChunkRun::Bytes { sectors: len },
        });
    }
    if next != sectors {
        return Err(damaged("a chunk table that stops early"));
    }
    Ok(ChunkTable {
        first,
        sectors,
        runs,
        checksum: checksum(table, 64)?,
    })
}

/// The volumes on `disk` a person would see in the Finder, mounted.
///
/// A partition of another kind (the EFI one, free space, the map itself) is passed over.
/// One that says it's HFS+ or APFS and can't be read fails the image: ❌ never a list that
/// leaves out a volume without a word.
///
/// `is_bare`: `disk` is the file itself, with no container around it. A bare disc is read as one
/// whatever else it carries: a Linux installer has a partition map with a small HFS+ volume to
/// start a Mac from, and not a file anybody looks for in it.
pub(super) fn volumes(
    bytes: &Arc<ImageBytes>,
    disk: Arc<dyn BlockSource>,
    is_bare: bool,
) -> Result<Vec<ImageVolume>, ArchiveError> {
    let standard = disc::standard_of(bytes, disk.as_ref())?;
    if is_bare && let Some(standard) = standard {
        return Ok(vec![disc::mount(bytes, disk, standard)?]);
    }
    let whole = Arc::clone(&disk);
    let map = bytes.call(|| partition::read(disk.as_ref()))?;
    let mut volumes = Vec::new();
    match map {
        None if standard.is_some() => {}
        None => mount(bytes, disk, &mut volumes)?,
        Some(map) => {
            for part in &map.partitions {
                if !matches!(part.hint, TypeHint::Hfs | TypeHint::Apfs) {
                    continue;
                }
                if part.truncated {
                    return Err(damaged("a partition past the disk's end"));
                }
                let slice = bytes.call(|| part.slice(Arc::clone(&disk)))?;
                mount(bytes, Arc::new(slice), &mut volumes)?;
                if volumes.len() > MAX_VOLUMES {
                    return Err(ArchiveError::TooManyItems { max: MAX_VOLUMES });
                }
            }
        }
    }
    if volumes.is_empty() {
        if let Some(standard) = standard {
            return Ok(vec![disc::mount(bytes, whole, standard)?]);
        }
        return Err(unsupported("no volume of a kind that's read"));
    }
    Ok(volumes)
}

/// Mounts what `disk`, a partition or a whole unpartitioned disk, holds, by its own magic.
fn mount(
    bytes: &Arc<ImageBytes>,
    disk: Arc<dyn BlockSource>,
    volumes: &mut Vec<ImageVolume>,
) -> Result<(), ArchiveError> {
    let mut head = [0; 1536];
    if disk.len() < head.len() as u64 {
        return Err(damaged("a volume too short for its header"));
    }
    bytes.call(|| disk.read_at(0, &mut head))?;
    if &head[32..36] == b"NXSB" {
        return mount_apfs(bytes, ApfsDisk::of(bytes, disk, &head), volumes);
    }
    // An HFS+ volume may sit in a classic HFS wrapper (`BD`), which the library unwraps.
    if !matches!(&head[1024..1026], b"H+" | b"HX" | b"BD") {
        return Err(damaged("no volume where the image says one is"));
    }
    let volume = bytes.call(|| hfsplus::mount(disk))?;
    // A volume whose journal couldn't be replayed is in the middle of a change.
    if !matches!(
        volume.journal(),
        JournalState::Clean
            | JournalState::Replayed {
                stopped_early: false,
                ..
            }
    ) {
        return Err(damaged("a journal that can't be replayed"));
    }
    let files: Arc<dyn FileSystem> = Arc::new(volume);
    let name = bytes.call(|| Ok(files.info().name))?;
    volumes.push(ImageVolume {
        name: facts::volume_name(&name),
        kind: VolumeKind::HfsPlus,
        files,
        disc: None,
    });
    Ok(())
}

fn mount_apfs(
    bytes: &Arc<ImageBytes>,
    disk: Arc<dyn BlockSource>,
    volumes: &mut Vec<ImageVolume>,
) -> Result<(), ArchiveError> {
    for volume in bytes.call(|| apfs::mount(disk))? {
        // What a Mac keeps beside its system volume, which the Finder doesn't show either.
        if matches!(
            volume.role,
            Some(VolumeRole::Preboot | VolumeRole::Recovery | VolumeRole::Vm)
        ) {
            continue;
        }
        let files = match volume.state {
            VolumeState::Ready(files) => files,
            VolumeState::Locked(_) => {
                return Err(disk_image(DiskImageFault::Encrypted, "a volume in it is encrypted"));
            }
            VolumeState::Failed(error) => return Err(super::archive_error(error)),
            _ => return Err(unsupported("an APFS volume in an unknown state")),
        };
        volumes.push(ImageVolume {
            name: facts::volume_name(&volume.name),
            kind: VolumeKind::Apfs,
            files,
            disc: None,
        });
    }
    Ok(())
}

fn be32(bytes: &[u8], at: usize) -> Result<u32, ArchiveError> {
    let field = bytes.get(at..at + 4).and_then(|field| field.try_into().ok());
    field
        .map(u32::from_be_bytes)
        .ok_or_else(|| damaged("a record cut short"))
}

fn be64(bytes: &[u8], at: usize) -> Result<u64, ArchiveError> {
    let field = bytes.get(at..at + 8).and_then(|field| field.try_into().ok());
    field
        .map(u64::from_be_bytes)
        .ok_or_else(|| damaged("a record cut short"))
}

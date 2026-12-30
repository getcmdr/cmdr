//! Images for the tests: three small real ones, a UDIF writer whose every field a test can
//! get wrong, and a volume that answers whatever a test tells it to.

use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use atlas_fs_core::error::{Error, Result};
use atlas_fs_core::fs::{
    DirBatch, DirEntry, DirProgress, DirStream, EntryFlags, FileSystem, Metadata, NodeId, NodeKind, Stream, VolumeInfo,
    XattrInfo,
};
use atlas_fs_core::io::block::{BlockSource, check_range};
use flate2::Compression;
use flate2::write::ZlibEncoder;

use super::super::raw::TreeLimits;
use super::super::source::{ArchiveByteSource, BytesSource};
use super::bytes::ImageBytes;
use super::check::Checksums;
use super::walk::{self, Walked};
use super::{Image, ImageVolume, VolumeKind};
use crate::ArchiveError;
pub(super) use crate::test_fixtures::{DISK_IMAGE_APFS as APFS_LZFSE, DISK_IMAGE_HFS as HFS_LZFSE};

/// The rest are `test_fixtures`', and hold what this one does.
pub(super) const HFS_BZIP2: &[u8] = include_bytes!("fixtures/hfs-bzip2.dmg");
pub(super) const REAL: [(&str, &[u8]); 3] = [
    ("HFS+, bzip2", HFS_BZIP2),
    ("HFS+, LZFSE", HFS_LZFSE),
    ("APFS, LZFSE", APFS_LZFSE),
];

pub(super) fn near(bytes: &[u8]) -> Arc<dyn ArchiveByteSource> {
    Arc::new(BytesSource::new(bytes.to_vec()))
}

/// The disk inside `image`, unpacked.
pub(super) fn disk_of(image: &[u8]) -> Vec<u8> {
    try_disk_of(image).expect("unpacks")
}

pub(super) fn try_disk_of(image: &[u8]) -> std::result::Result<Vec<u8>, ArchiveError> {
    let bytes = Arc::new(ImageBytes::new(image.len() as u64));
    let _bound = bytes.bind(near(image), Arc::new(|| true));
    let (disk, _) = super::container::open(&bytes)?;
    let mut all = vec![0; disk.len() as usize];
    bytes.call(|| disk.read_at(0, &mut all))?;
    Ok(all)
}

/// A read-only source that counts, and says whether it's near.
pub(super) struct Counted {
    bytes: Vec<u8>,
    near: bool,
    pub(super) read: AtomicU64,
}

impl Counted {
    pub(super) fn new(bytes: &[u8], near: bool) -> Arc<Self> {
        Arc::new(Self {
            bytes: bytes.to_vec(),
            near,
            read: AtomicU64::new(0),
        })
    }

    pub(super) fn taken(&self) -> u64 {
        self.read.swap(0, Ordering::Relaxed)
    }
}

impl ArchiveByteSource for Counted {
    fn size(&self) -> u64 {
        self.bytes.len() as u64
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let from = self.bytes.get(offset as usize..).unwrap_or_default();
        let len = from.len().min(buf.len());
        buf[..len].copy_from_slice(&from[..len]);
        self.read.fetch_add(len as u64, Ordering::Relaxed);
        Ok(len)
    }

    fn is_near(&self) -> bool {
        self.near
    }
}

// ── A UDIF writer ───────────────────────────────────────────────────────────

pub(super) const ZERO: u32 = 0;
pub(super) const RAW: u32 = 1;
pub(super) const IGNORE: u32 = 2;
pub(super) const ZLIB: u32 = 0x8000_0005;
pub(super) const END: u32 = 0xffff_ffff;

#[derive(Clone)]
pub(super) struct Chunk {
    pub(super) kind: u32,
    pub(super) sector: u64,
    pub(super) sectors: u64,
    pub(super) offset: u64,
    pub(super) len: u64,
}

#[derive(Clone)]
pub(super) struct Table {
    pub(super) first: u64,
    pub(super) sectors: u64,
    pub(super) crc: Option<u32>,
    pub(super) chunks: Vec<Chunk>,
}

/// An image to be written. [`stored`](Self::stored) is a sound one; a test then spoils a field.
#[derive(Clone)]
pub(super) struct Udif {
    pub(super) data: Vec<u8>,
    pub(super) tables: Vec<Table>,
    pub(super) sectors: u64,
    pub(super) master: Option<u32>,
    pub(super) version: u32,
    pub(super) segments: u32,
    /// What the trailer claims about the property list, when not the truth.
    pub(super) list_claim: Option<(u64, u64)>,
}

impl Udif {
    /// `disk` in stored chunks of 64 sectors, checksums and all.
    pub(super) fn stored(disk: &[u8]) -> Self {
        let sectors = (disk.len() / 512) as u64;
        let mut chunks: Vec<Chunk> = (0..sectors)
            .step_by(64)
            .map(|sector| Chunk {
                kind: RAW,
                sector,
                sectors: 64.min(sectors - sector),
                offset: sector * 512,
                len: 64.min(sectors - sector) * 512,
            })
            .collect();
        chunks.push(Chunk {
            kind: END,
            sector: sectors,
            sectors: 0,
            offset: disk.len() as u64,
            len: 0,
        });
        let crc = atlas_dmg::crc::crc32(disk);
        Self {
            data: disk.to_vec(),
            tables: vec![Table {
                first: 0,
                sectors,
                crc: Some(crc),
                chunks,
            }],
            sectors,
            master: Some(atlas_dmg::crc::crc32(&crc.to_be_bytes())),
            version: 4,
            segments: 1,
            list_claim: None,
        }
    }

    /// The same disk with its chunks compressed. The library keeps such a chunk once it's
    /// unpacked, where a stored one is read from the file each time.
    pub(super) fn zlib(disk: &[u8]) -> Self {
        let mut image = Self::stored(disk);
        image.data.clear();
        for chunk in &mut image.tables[0].chunks {
            let plain = &disk[chunk.offset as usize..][..chunk.len as usize];
            chunk.offset = image.data.len() as u64;
            if chunk.kind == RAW {
                let mut packer = ZlibEncoder::new(&mut image.data, Compression::default());
                packer.write_all(plain).expect("packs");
                packer.finish().expect("packs");
                chunk.kind = ZLIB;
            }
            chunk.len = image.data.len() as u64 - chunk.offset;
        }
        image
    }

    pub(super) fn build(&self) -> Vec<u8> {
        let mut image = self.data.clone();
        let list_offset = image.len() as u64;
        let mut list = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>resource-fork</key><dict><key>blkx</key><array>",
        );
        for table in &self.tables {
            list += &format!(
                "<dict><key>Attributes</key><string>0x0050</string><key>Data</key><data>{}</data><key>ID</key><string>0</string><key>Name</key><string>disk</string></dict>",
                base64(&table.bytes())
            );
        }
        list += "</array></dict></dict></plist>\n";
        image.extend_from_slice(list.as_bytes());
        let (claimed_at, claimed_len) = self.list_claim.unwrap_or((list_offset, list.len() as u64));

        let mut trailer = [0; 512];
        trailer[..4].copy_from_slice(b"koly");
        put32(&mut trailer, 4, self.version);
        put32(&mut trailer, 8, 512);
        put32(&mut trailer, 12, 1);
        put64(&mut trailer, 32, self.data.len() as u64);
        put32(&mut trailer, 56, 1);
        put32(&mut trailer, 60, self.segments);
        put64(&mut trailer, 216, claimed_at);
        put64(&mut trailer, 224, claimed_len);
        put_crc(&mut trailer, 352, self.master);
        put32(&mut trailer, 488, 1);
        put64(&mut trailer, 492, self.sectors);
        image.extend_from_slice(&trailer);
        image
    }
}

impl Table {
    fn bytes(&self) -> Vec<u8> {
        let mut table = vec![0; 204];
        table[..4].copy_from_slice(b"mish");
        put32(&mut table, 4, 1);
        put64(&mut table, 8, self.first);
        put64(&mut table, 16, self.sectors);
        put32(&mut table, 32, 2056);
        put_crc(&mut table, 64, self.crc);
        put32(&mut table, 200, self.chunks.len() as u32);
        for chunk in &self.chunks {
            let mut entry = [0; 40];
            put32(&mut entry, 0, chunk.kind);
            put64(&mut entry, 8, chunk.sector);
            put64(&mut entry, 16, chunk.sectors);
            put64(&mut entry, 24, chunk.offset);
            put64(&mut entry, 32, chunk.len);
            table.extend_from_slice(&entry);
        }
        table
    }
}

fn put32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_be_bytes());
}

fn put64(bytes: &mut [u8], at: usize, value: u64) {
    bytes[at..at + 8].copy_from_slice(&value.to_be_bytes());
}

fn put_crc(bytes: &mut [u8], at: usize, crc: Option<u32>) {
    if let Some(crc) = crc {
        put32(bytes, at, 2);
        put32(bytes, at + 4, 32);
        put32(bytes, at + 8, crc);
    }
}

fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for three in bytes.chunks(3) {
        let bits = three.iter().fold(0, |bits, byte| bits << 8 | u32::from(*byte)) << (8 * (3 - three.len()));
        for place in 0..4 {
            text.push(if place <= three.len() {
                char::from(LETTERS[(bits >> (18 - 6 * place)) as usize & 63])
            } else {
                '='
            });
        }
    }
    text
}

// ── A volume that says what it's told ───────────────────────────────────────

/// An item of a [`FakeVolume`].
#[derive(Clone)]
pub(super) struct FakeItem {
    pub(super) metadata: Metadata,
    pub(super) children: Vec<(String, u64)>,
    /// What opening the file gives, when not a refusal.
    pub(super) data: Option<Vec<u8>>,
    pub(super) resource_fork: Vec<u8>,
    /// An attribute's name, the size listed for it, and its value.
    pub(super) xattrs: Vec<(String, u64, Option<Vec<u8>>)>,
}

/// The root is node 1.
#[derive(Default)]
pub(super) struct FakeVolume {
    pub(super) items: HashMap<u64, FakeItem>,
    /// A folder whose listing never ends.
    pub(super) endless: Option<u64>,
    /// An item the library panics on.
    pub(super) panics_on: Option<u64>,
}

pub(super) fn item(node: u64, kind: NodeKind) -> FakeItem {
    FakeItem {
        metadata: Metadata {
            node: NodeId(node),
            kind,
            size: (kind == NodeKind::File).then_some(0),
            resource_size: None,
            created: None,
            modified: None,
            accessed: None,
            flags: EntryFlags::EMPTY,
            link_target: None,
            finder_codes: None,
            owner: None,
            attributes: None,
            finder_info: None,
        },
        children: Vec::new(),
        data: None,
        resource_fork: Vec::new(),
        xattrs: Vec::new(),
    }
}

impl FakeVolume {
    /// A root holding `items`, by name.
    pub(super) fn of(items: Vec<(&str, FakeItem)>) -> Self {
        let mut root = item(1, NodeKind::Directory);
        let mut volume = Self::default();
        for (name, item) in items {
            let node = item.metadata.node.0;
            root.children.push((name.to_string(), node));
            volume.items.insert(node, item);
        }
        volume.items.insert(1, root);
        volume
    }

    fn item(&self, node: NodeId) -> Result<&FakeItem> {
        self.items.get(&node.0).ok_or(Error::NotFound { node: node.0 })
    }
}

impl FileSystem for FakeVolume {
    fn info(&self) -> VolumeInfo {
        VolumeInfo::new("Fake")
    }

    fn root(&self) -> NodeId {
        NodeId(1)
    }

    fn metadata(&self, node: NodeId) -> Result<Metadata> {
        assert_ne!(self.panics_on, Some(node.0), "a bug in the library");
        Ok(self.item(node)?.metadata.clone())
    }

    fn lookup(&self, _dir: NodeId, _name: &str) -> Result<Option<NodeId>> {
        Ok(None)
    }

    fn read_dir(&self, dir: NodeId) -> Result<Box<dyn DirStream>> {
        let children = self.item(dir)?.children.iter();
        Ok(Box::new(FakeDir {
            left: children
                .map(|(name, node)| {
                    let kind = self.items.get(node).map_or(NodeKind::File, |item| item.metadata.kind);
                    (name.clone(), *node, kind)
                })
                .rev()
                .collect(),
            endless: self.endless == Some(dir.0),
        }))
    }

    fn open(&self, node: NodeId, stream: Stream) -> Result<Arc<dyn BlockSource>> {
        let item = self.item(node)?;
        let bytes = match stream {
            Stream::Data => item.data.clone().ok_or(Error::Unsupported("LZBITMAP".into()))?,
            Stream::Resource => item.resource_fork.clone(),
        };
        Ok(Arc::new(Content(bytes)))
    }

    fn xattrs(&self, node: NodeId) -> Result<Vec<XattrInfo>> {
        let listed = self.item(node)?.xattrs.iter();
        Ok(listed
            .map(|(name, size, _)| XattrInfo {
                name: name.clone(),
                size: *size,
            })
            .collect())
    }

    fn read_xattr(&self, node: NodeId, name: &str, _max: usize) -> Result<Option<Vec<u8>>> {
        let mut held = self.item(node)?.xattrs.iter();
        Ok(held
            .find(|(held, ..)| held == name)
            .and_then(|(.., value)| value.clone()))
    }
}

struct FakeDir {
    left: Vec<(String, u64, NodeKind)>,
    endless: bool,
}

impl DirStream for FakeDir {
    fn next_batch(&mut self, out: &mut DirBatch, max: usize) -> Result<DirProgress> {
        for _ in 0..max {
            let Some((name, node, kind)) = self.left.pop() else {
                break;
            };
            out.push(DirEntry {
                node: NodeId(node),
                name: &name,
                kind,
                size: None,
                resource_size: None,
                modified: None,
                flags: EntryFlags::EMPTY,
            });
        }
        Ok(if self.endless || !self.left.is_empty() {
            DirProgress::More
        } else {
            DirProgress::Done
        })
    }
}

/// A file's content.
struct Content(Vec<u8>);

impl BlockSource for Content {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }

    fn sector_size(&self) -> u32 {
        512
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<()> {
        check_range(offset, buf.len(), self.len())?;
        let at = offset as usize;
        buf.copy_from_slice(&self.0[at..at + buf.len()]);
        Ok(())
    }
}

/// `volumes` as an opened image without checksums, over no file at all.
pub(super) fn image_of(volumes: Vec<(&str, VolumeKind, FakeVolume)>) -> Image {
    Image {
        bytes: Arc::new(ImageBytes::new(0)),
        volumes: volumes
            .into_iter()
            .map(|(name, kind, files)| ImageVolume {
                name: super::facts::volume_name(name),
                kind,
                files: Arc::new(files),
                disc: None,
            })
            .collect(),
        checksums: Checksums::none(),
    }
}

/// What walking `image` finds, within `limits`.
pub(super) fn walked(image: &Image, limits: TreeLimits) -> std::result::Result<Walked, ArchiveError> {
    let _bound = image.bytes.bind(near(&[]), Arc::new(|| true));
    walk::walk(&image.bytes, &image.volumes, limits)
}

pub(super) fn paths(walked: &Walked) -> Vec<&str> {
    let mut paths: Vec<&str> = walked.entries.iter().map(|(entry, _)| entry.name.as_str()).collect();
    paths.sort_unstable();
    paths
}

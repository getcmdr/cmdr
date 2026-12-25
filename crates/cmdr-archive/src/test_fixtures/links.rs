//! Archives holding links, in every format that has them, for the reading tests here
//! and the host's extract tests: hostile ones above all, so an entry keeps its place
//! in the archive, and names and targets go in as given. Re-exported from [`super`].

use std::io::Cursor;

use super::{build_zip, with_unix_mode};

/// One entry of a [`links_archive`], written in the order given.
#[derive(Debug, Clone)]
pub enum LinkItem<'a> {
    /// A folder.
    Dir(&'a str),
    /// A file and its contents.
    File(&'a str, &'a [u8]),
    /// A symlink and its target.
    Link(&'a str, &'a [u8]),
}

/// A format that holds links, with how it keeps their targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinksFormat {
    /// The target is the entry's data.
    Zip,
    /// In the header, a long one in a pax record.
    Tar,
    /// The same tar, which only reads front to back.
    TarGz,
    /// The target is the entry's data, in one solid block with the files'.
    SevenZ,
    /// In a redirection record of RAR 5.
    Rar,
    /// Behind a `|` in the name.
    Lha,
}

impl LinksFormat {
    /// Every format with links.
    pub const ALL: [Self; 6] = [Self::Zip, Self::Tar, Self::TarGz, Self::SevenZ, Self::Rar, Self::Lha];

    /// A file name for an archive of it.
    pub fn file_name(self) -> &'static str {
        match self {
            Self::Zip => "links.zip",
            Self::Tar => "links.tar",
            Self::TarGz => "links.tar.gz",
            Self::SevenZ => "links.7z",
            Self::Rar => "links.rar",
            Self::Lha => "links.lzh",
        }
    }
}

/// An archive of `items` in `format`.
pub fn links_archive(format: LinksFormat, items: &[LinkItem<'_>]) -> Vec<u8> {
    match format {
        LinksFormat::Zip => zip(items),
        LinksFormat::Tar => tar(items),
        LinksFormat::TarGz => super::gzipped(&tar(items)),
        LinksFormat::SevenZ => sevenz(items),
        LinksFormat::Rar => rar5(items),
        LinksFormat::Lha => lha(items),
    }
}

const LINK_MODE: u32 = 0o120_777;
/// The date of every entry of a tar, a RAR, and an LZH.
const ARCHIVED: u32 = 1_704_164_640;

fn zip(items: &[LinkItem<'_>]) -> Vec<u8> {
    let entries: Vec<_> = items
        .iter()
        .map(|item| match item {
            LinkItem::Dir(name) => super::dir(format!("{name}/")),
            LinkItem::File(name, data) => with_unix_mode(*name, *data, 0o100_644),
            LinkItem::Link(name, target) => with_unix_mode(*name, *target, 0o644),
        })
        .collect();
    let mut bytes = build_zip(&entries);
    // The writer has no name for a link's mode, so it goes into the central directory by
    // hand: the high half of the external attributes, 38 bytes into each record.
    let mut at = 0;
    let mut items = items.iter();
    while let Some(found) = bytes[at..].windows(4).position(|w| w == b"PK\x01\x02") {
        let record = at + found;
        if let Some(LinkItem::Link(..)) = items.next() {
            bytes[record + 38..record + 42].copy_from_slice(&(LINK_MODE << 16).to_le_bytes());
        }
        at = record + 46;
    }
    bytes
}

fn tar(items: &[LinkItem<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    for item in items {
        let (kind, name, target, data): (u8, &str, &[u8], &[u8]) = match item {
            LinkItem::Dir(name) => (b'5', name, b"", b""),
            LinkItem::File(name, data) => (b'0', name, b"", data),
            LinkItem::Link(name, target) => (b'2', name, target, b""),
        };
        let mut records = Vec::new();
        for (key, value) in [("path", name.as_bytes()), ("linkpath", target)] {
            if value.len() > 100 {
                records.extend(pax_record(key, value));
            }
        }
        if !records.is_empty() {
            tar_member(&mut out, b'x', b"pax", b"", &records);
        }
        tar_member(&mut out, kind, name.as_bytes(), target, data);
    }
    out.resize(out.len() + 1024, 0);
    out
}

fn tar_member(out: &mut Vec<u8>, kind: u8, name: &[u8], target: &[u8], data: &[u8]) {
    let mut header = tar::Header::new_ustar();
    let (name, target) = (&name[..name.len().min(100)], &target[..target.len().min(100)]);
    header.as_old_mut().name[..name.len()].copy_from_slice(name);
    header.as_old_mut().linkname[..target.len()].copy_from_slice(target);
    header.set_entry_type(tar::EntryType::new(kind));
    header.set_mode(if kind == b'5' { 0o755 } else { 0o644 });
    header.set_mtime(u64::from(ARCHIVED));
    header.set_size(data.len() as u64);
    header.set_cksum();
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(data);
    out.resize(out.len().next_multiple_of(512), 0);
}

fn pax_record(key: &str, value: &[u8]) -> Vec<u8> {
    let rest = key.len() + value.len() + 3;
    let mut len = rest + 1;
    while rest + len.to_string().len() != len {
        len = rest + len.to_string().len();
    }
    [format!("{len} {key}=").as_bytes(), value, b"\n"].concat()
}

fn sevenz(items: &[LinkItem<'_>]) -> Vec<u8> {
    /// p7zip's mark for a Unix mode in the high half of the attributes.
    const UNIX_EXTENSION: u32 = 0x8000;
    let mut writer = sevenz_rust2::ArchiveWriter::new(Cursor::new(Vec::new())).expect("7z writer");
    let mut entries = Vec::new();
    let mut readers: Vec<sevenz_rust2::SourceReader<&[u8]>> = Vec::new();
    for item in items {
        let (name, mode, data): (&str, u32, &[u8]) = match item {
            LinkItem::Dir(name) => {
                writer
                    .push_archive_entry::<&[u8]>(sevenz_rust2::ArchiveEntry::new_directory(name), None)
                    .expect("push a folder");
                continue;
            }
            LinkItem::File(name, data) => (name, 0o100_644, data),
            LinkItem::Link(name, target) => (name, LINK_MODE, target),
        };
        let mut entry = sevenz_rust2::ArchiveEntry::new_file(name);
        entry.has_windows_attributes = true;
        entry.windows_attributes = (mode << 16) | UNIX_EXTENSION;
        entries.push(entry);
        readers.push(data.into());
    }
    if !entries.is_empty() {
        writer.push_archive_entries(entries, readers).expect("push solid");
    }
    writer.finish().expect("finish 7z").into_inner()
}

fn rar5(items: &[LinkItem<'_>]) -> Vec<u8> {
    use crate::read::rar_test_builder::{Builder, File, vint};
    let mut builder = Builder::new();
    for item in items {
        match item {
            LinkItem::Dir(name) => {
                let mut folder = File::stored(name, b"");
                folder.is_dir = true;
                folder.mode = 0o755;
                folder.mtime = ARCHIVED;
                builder.file(&folder);
            }
            LinkItem::File(name, data) => {
                let mut file = File::stored(name, data);
                file.mtime = ARCHIVED;
                builder.file(&file);
            }
            LinkItem::Link(name, target) => {
                // Extra record 5: a redirection of type 1 (a Unix symlink), no flags.
                let mut record = [vint(5), vint(1), vint(0), vint(target.len() as u64)].concat();
                record.extend_from_slice(target);
                let mut link = File::stored(name, b"");
                link.mode = LINK_MODE;
                link.mtime = ARCHIVED;
                link.extra = [vint(record.len() as u64), record].concat();
                builder.file(&link);
            }
        }
    }
    builder.end().build()
}

/// Level 0 headers with LHa for UNIX's block, which holds the mode.
fn lha(items: &[LinkItem<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    for item in items {
        let (name, mode, method, data): (Vec<u8>, u16, &[u8; 5], &[u8]) = match item {
            LinkItem::Dir(name) => (format!("{name}/").into_bytes(), 0o040_755, b"-lhd-", b""),
            LinkItem::File(name, data) => (name.as_bytes().to_vec(), 0o100_644, b"-lh0-", data),
            LinkItem::Link(name, target) => ([name.as_bytes(), b"|", target].concat(), 0o120_777, b"-lhd-", b""),
        };
        let size = u32::try_from(data.len()).expect("a small file").to_le_bytes();
        let mut header = Vec::new();
        header.extend_from_slice(method);
        header.extend_from_slice(&size);
        header.extend_from_slice(&size);
        header.extend_from_slice(&[0; 4]); // The DOS time, which the block's replaces.
        header.extend_from_slice(&[0x20, 0]); // The attribute, and level 0.
        header.push(u8::try_from(name.len()).expect("a level 0 name fits a byte"));
        header.extend_from_slice(&name);
        header.extend_from_slice(&crc16(data).to_le_bytes());
        header.extend_from_slice(b"U\0");
        header.extend_from_slice(&ARCHIVED.to_le_bytes());
        header.extend_from_slice(&mode.to_le_bytes());
        header.extend_from_slice(&[0; 4]);
        out.push(u8::try_from(header.len()).expect("a level 0 header fits a byte"));
        out.push(header.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)));
        out.extend_from_slice(&header);
        out.extend_from_slice(data);
    }
    out.push(0);
    out
}

/// LHA's CRC-16 (reflected 0x8005, from zero).
fn crc16(data: &[u8]) -> u16 {
    data.iter().fold(0, |crc, byte| {
        (0..8).fold(crc ^ u16::from(*byte), |crc, _| {
            if crc & 1 == 1 { (crc >> 1) ^ 0xa001 } else { crc >> 1 }
        })
    })
}

//! Tars written block by block for the tar tests, and what reading one gives: the
//! `tar` crate's builder won't write most of what those cases need.

use std::io::Write;
use std::sync::Arc;

use cmdr_fs::rt::Runtime;

use super::source::{ArchiveByteSource, BytesSource};
use super::{ArchiveError, ArchiveFormat, ArchiveIndex, TarCodec};

/// A plain tar (random access) and one forward stream.
pub(super) const CODECS: [TarCodec; 2] = [TarCodec::Plain, TarCodec::Gzip];

pub(super) const FILE: u8 = b'0';
pub(super) const LINK: u8 = b'1';
pub(super) const SYMLINK: u8 = b'2';
pub(super) const FOLDER: u8 = b'5';
/// A pax header for the member after it, and one for every member after it.
pub(super) const PAX: u8 = b'x';
pub(super) const GLOBAL_PAX: u8 = b'g';

/// One member.
pub(super) struct Member {
    pub(super) kind: u8,
    pub(super) name: Vec<u8>,
    pub(super) target: Vec<u8>,
    pub(super) data: Vec<u8>,
    /// The size its header claims, when that isn't its data's.
    pub(super) claims: Option<u64>,
    /// The size field itself, for one no number spells.
    pub(super) size_field: Option<[u8; 12]>,
    /// What the pax header in front of it holds, if one is.
    pub(super) records: Vec<u8>,
}

pub(super) fn member(kind: u8, name: impl AsRef<[u8]>, target: impl AsRef<[u8]>, data: impl AsRef<[u8]>) -> Member {
    Member {
        kind,
        name: name.as_ref().to_vec(),
        target: target.as_ref().to_vec(),
        data: data.as_ref().to_vec(),
        claims: None,
        size_field: None,
        records: Vec::new(),
    }
}

pub(super) fn file(name: impl AsRef<[u8]>, data: impl AsRef<[u8]>) -> Member {
    member(FILE, name, "", data)
}

pub(super) fn link(name: impl AsRef<[u8]>, target: impl AsRef<[u8]>) -> Member {
    member(LINK, name, target, "")
}

impl Member {
    /// With a pax header in front of it that says nothing about it.
    pub(super) fn pax(self) -> Self {
        self.records(&[("comment", b"x")])
    }

    /// With a pax header of `records` in front of it.
    pub(super) fn records(self, records: &[(&str, &[u8])]) -> Self {
        self.raw_records(pax_records(records))
    }

    /// With a pax header holding `bytes` in front of it, well formed or not.
    pub(super) fn raw_records(self, bytes: impl Into<Vec<u8>>) -> Self {
        Self {
            records: bytes.into(),
            ..self
        }
    }

    pub(super) fn claims(self, size: u64) -> Self {
        Self {
            claims: Some(size),
            ..self
        }
    }
}

/// `records` as a pax header spells them: `<length> <key>=<value>\n`, the length
/// counting itself.
pub(super) fn pax_records(records: &[(&str, &[u8])]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (key, value) in records {
        let rest = key.len() + value.len() + 3;
        let mut len = rest + 1;
        while rest + len.to_string().len() != len {
            len = rest + len.to_string().len();
        }
        bytes.extend_from_slice(format!("{len} {key}=").as_bytes());
        bytes.extend_from_slice(value);
        bytes.push(b'\n');
    }
    bytes
}

/// One header and its padded data.
pub(super) fn push(tar: &mut Vec<u8>, member: &Member) {
    let mut header = ::tar::Header::new_ustar();
    header.as_old_mut().name[..member.name.len()].copy_from_slice(&member.name);
    header.as_old_mut().linkname[..member.target.len()].copy_from_slice(&member.target);
    header.set_entry_type(::tar::EntryType::new(member.kind));
    header.set_mode(0o644);
    header.set_mtime(1_704_164_640);
    header.set_size(member.claims.unwrap_or(member.data.len() as u64));
    if let Some(field) = member.size_field {
        header.as_old_mut().size = field;
    }
    header.set_cksum();
    tar.extend_from_slice(header.as_bytes());
    tar.extend_from_slice(&member.data);
    tar.resize(tar.len().next_multiple_of(512), 0);
}

/// Makes the checksum of `header` hold again after a change to it.
pub(super) fn seal(header: &mut [u8]) {
    header[148..156].fill(b' ');
    let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
    header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
}

pub(super) fn tar_of(members: &[Member]) -> Vec<u8> {
    let mut tar = Vec::new();
    for each in members {
        if !each.records.is_empty() {
            push(&mut tar, &member(PAX, "pax", "", &each.records));
        }
        push(&mut tar, each);
    }
    tar.resize(tar.len() + 1024, 0);
    tar
}

pub(super) fn packed(codec: TarCodec, tar: &[u8]) -> Vec<u8> {
    match codec {
        TarCodec::Plain => tar.to_vec(),
        TarCodec::Gzip => {
            let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            gz.write_all(tar).expect("gzip");
            gz.finish().expect("gzip")
        }
        other => unreachable!("no case builds a {other:?} tar"),
    }
}

pub(super) fn parse(codec: TarCodec, tar: &[u8]) -> Result<ArchiveIndex, ArchiveError> {
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(packed(codec, tar)));
    ArchiveIndex::parse(source, ArchiveFormat::Tar(codec), None)
}

/// A parsed archive and its bytes.
pub(super) struct Opened {
    pub(super) index: ArchiveIndex,
    pub(super) source: Arc<dyn ArchiveByteSource>,
}

pub(super) fn open(codec: TarCodec, tar: &[u8]) -> Opened {
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(packed(codec, tar)));
    let index = ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::Tar(codec), None).expect("parse the tar");
    Opened { index, source }
}

impl Opened {
    /// What reading `inner` alone gives, held to the size the listing shows.
    pub(super) async fn read(&self, inner: &str) -> Result<Vec<u8>, ArchiveError> {
        let mut reader = self
            .index
            .open_read(inner, Arc::clone(&self.source), None, &Runtime::current())?;
        let mut bytes = Vec::new();
        while let Some(chunk) = reader.next_chunk().await {
            bytes.extend_from_slice(&chunk?);
        }
        let node = self.index.get(inner).expect("a node");
        assert_eq!(
            node.size,
            Some(bytes.len() as u64),
            "the listed and the read size: {inner}"
        );
        Ok(bytes)
    }

    /// Every file a one-pass extract of `roots` delivers, in order, with its bytes.
    pub(super) async fn extract(&self, roots: &[&str]) -> Vec<(String, Vec<u8>)> {
        let mut extract = self
            .index
            .open_members_extract(roots, Arc::clone(&self.source), None, &Runtime::current());
        let mut got = Vec::new();
        while let Some(member) = extract.next_member().await.expect("a member") {
            let mut bytes = Vec::new();
            while let Some(chunk) = extract.next_chunk().await.expect("a chunk") {
                bytes.extend_from_slice(&chunk);
            }
            got.push((member.inner_path, bytes));
        }
        got
    }

    /// `inner` is listed, and nothing passes for its contents, an empty file least of all.
    pub(super) fn assert_unreadable(&self, inner: &str) {
        let node = self.index.get(inner).expect("it is listed");
        assert_eq!(node.size, None, "{inner} shows no size, rather than 0 bytes");
        let opened = self
            .index
            .open_read(inner, Arc::clone(&self.source), None, &Runtime::current());
        assert!(
            matches!(opened, Err(ArchiveError::Corrupt(_))),
            "the read fails: {inner}"
        );
    }
}

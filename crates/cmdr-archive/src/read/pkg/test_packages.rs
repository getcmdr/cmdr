//! Packages for the tests: a xar writer whose every field a test can get wrong.

use std::fmt::Write as _;
use std::io::Write as _;

use flate2::Compression;
use sha1::Digest as _;

pub(super) use super::pack::{with_document, zlib};

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut hex, byte| {
        write!(hex, "{byte:02x}").expect("writes");
        hex
    })
}

/// A package under construction: its list as XML, and its heap.
pub(super) struct Package {
    pub(super) list: String,
    pub(super) heap: Vec<u8>,
}

impl Package {
    pub(super) fn new() -> Self {
        Self {
            list: String::new(),
            heap: vec![0; 20],
        }
    }

    /// Adds the file `name`, holding `bytes` as they are.
    pub(super) fn file(mut self, name: &str, bytes: &[u8]) -> Self {
        let sum = hex(&sha1::Sha1::digest(bytes));
        let list = format!(
            "<file><name>{name}</name><type>file</type><mode>0644</mode><data><offset>{}</offset>\
             <length>{len}</length><size>{len}</size><encoding style=\"application/octet-stream\"/>\
             <extracted-checksum style=\"sha1\">{sum}</extracted-checksum></data></file>",
            self.heap.len(),
            len = bytes.len(),
        );
        self.list.push_str(&list);
        self.heap.extend_from_slice(bytes);
        self
    }

    /// Adds `xml` to the list as it is.
    pub(super) fn raw(mut self, xml: &str) -> Self {
        self.list.push_str(xml);
        self
    }

    pub(super) fn build(&self) -> Vec<u8> {
        let document = format!("<?xml version=\"1.0\"?><xar><toc>{}</toc></xar>", self.list);
        with_document(document.as_bytes(), document.len() as u64, &self.heap)
    }
}

/// A cpio list under construction, in the form macOS uses.
pub(super) struct Cpio(pub(super) Vec<u8>);

impl Cpio {
    /// A list that starts with the folder itself, as `pkgbuild` writes one.
    pub(super) fn new() -> Self {
        Self(Vec::new()).item(b".", 0o040_755, b"")
    }

    /// Adds one item, whatever `mode` says it is.
    pub(super) fn item(self, name: &[u8], mode: u32, content: &[u8]) -> Self {
        self.claiming(name, mode, content.len() as u64, content)
    }

    pub(super) fn file(self, name: &str, content: &[u8]) -> Self {
        self.item(name.as_bytes(), 0o100_644, content)
    }

    /// Adds an item whose header says its content is `size` bytes.
    pub(super) fn claiming(mut self, name: &[u8], mode: u32, size: u64, content: &[u8]) -> Self {
        let header = format!(
            "070707{0:06o}{0:06o}{mode:06o}{0:06o}{0:06o}{1:06o}{0:06o}{2:011o}{3:06o}{size:011o}",
            0,
            1,
            1_700_000_000,
            name.len() + 1,
        );
        self.0.extend_from_slice(header.as_bytes());
        self.0.extend_from_slice(name);
        self.0.push(0);
        self.0.extend_from_slice(content);
        self
    }

    /// The whole list, with its end and the zeros after it.
    pub(super) fn done(self) -> Vec<u8> {
        let mut list = self.item(b"TRAILER!!!", 0, b"").0;
        list.resize(list.len().next_multiple_of(512), 0);
        list
    }
}

pub(super) fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).expect("packs");
    encoder.finish().expect("packs")
}

/// A pbzx stream of `chunks`: what each says it unpacks to, and its stored bytes.
pub(super) fn pbzx(chunks: &[(u64, &[u8])]) -> Vec<u8> {
    let mut stream = b"pbzx".to_vec();
    stream.extend(0x0100_0000_u64.to_be_bytes());
    for (unpacked, stored) in chunks {
        stream.extend(unpacked.to_be_bytes());
        stream.extend((stored.len() as u64).to_be_bytes());
        stream.extend_from_slice(stored);
    }
    stream
}

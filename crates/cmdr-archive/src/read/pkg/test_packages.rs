//! Packages for the tests: a xar writer whose every field a test can get wrong.

use std::fmt::Write as _;
use std::io::Write as _;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use sha1::Digest as _;

pub(super) fn zlib(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).expect("packs");
    encoder.finish().expect("packs")
}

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

/// A package with `document` for a list, whose header says it unpacks to `claimed` bytes.
pub(super) fn with_document(document: &[u8], claimed: u64, heap: &[u8]) -> Vec<u8> {
    let packed = zlib(document);
    let mut package = b"xar!\0\x1c\0\x01".to_vec();
    package.extend((packed.len() as u64).to_be_bytes());
    package.extend(claimed.to_be_bytes());
    package.extend(1_u32.to_be_bytes());
    package.extend(packed);
    package.extend_from_slice(heap);
    package
}

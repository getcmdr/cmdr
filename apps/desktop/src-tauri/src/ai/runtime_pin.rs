//! The one llama.cpp runtime this app downloads and runs, pinned to the byte.
//!
//! `src-tauri/llama-runtime.json` names the archive a release published (URL, size, SHA-256) and every
//! file in it (name, size, SHA-256). It's compiled in, so what may run is decided by the signed app and
//! never by a server. While it holds `null` the app carries its runtime in the bundle instead
//! (`extract.rs`). `ai/DETAILS.md` § The downloaded runtime.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::LazyLock;

use cmdr_fs::durable::sync_to_drive;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::runtime_files::{LLAMA_SERVER_BINARY, REQUIRED_DYLIB, is_runtime_file};

/// Where a runtime may come from: our own host, over HTTPS.
const HOST: &str = "https://download.getcmdr.com/";

/// Compiled in from `llama-runtime.json`; `None` while the app carries its runtime.
static PINNED: LazyLock<Option<PinnedRuntime>> =
    LazyLock::new(|| parse(include_str!("../../llama-runtime.json")).expect("a test parses the compiled-in pin"));

/// The runtime this app downloads, `None` while it carries one.
pub(super) fn pinned() -> Option<&'static PinnedRuntime> {
    PINNED.as_ref()
}

/// llama.cpp b7815 as upstream published it. Cmdr 0.5.0 installed these files before its releases signed
/// them, and no update replaced an installed runtime for a year, so they're still out there.
const FILES_FROM_BEFORE_SIGNING: [&str; 9] = [
    "034aefed854718721eb9eec5528db920b88c3dc19d6b1d3edf61ceaf3836303b", // llama-server
    "30d11337969d0790d72891012c771966a51a4e35ab56533ab42db9bc32621efd", // libggml-base
    "140b7ab61b70a360cb70671989de241f03bd4624f98bdcd40ec17b8ae5bba343", // libggml-blas
    "1422da7a83891a310fc250b52d46443b817a70e1a29d2bd80eb0d47402cf758f", // libggml-cpu
    "a46594d1762521554e76c62f0c6c811e3dff9c0c1780f3ed0408d17dd2d01fde", // libggml-metal
    "a5b13bed597fff03c075cf8689827cf1aeb1d45d07afbe130ca827e903d22ef1", // libggml-rpc
    "86505589ce8dcdb040b68351455e46628480f46b033c273ace0ab7070d8cb5c9", // libggml
    "f39e3e5bb213d41e8c3b4d70cfb85daa80db59130a1b340d74a1d9f3a46b7787", // libllama
    "726b3a5dec6b8db65fd595577e6ba70f4d5eaf5a440e2a3c9a3a5aed1838180d", // libmtmd
];

/// Whether an earlier Cmdr installed `file`: our Developer ID signed it, or it's one of the known files
/// from before we did. A file that can't be read is neither.
pub(super) fn is_from_an_earlier_cmdr(file: &Path) -> bool {
    super::platform::is_signed_by_cmdr(file)
        || hash_file(file).is_ok_and(|hash| FILES_FROM_BEFORE_SIGNING.contains(&hash.as_str()))
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PinnedRuntime {
    /// The llama.cpp release, like `b7815`.
    pub(super) release: String,
    pub(super) url: String,
    pub(super) size_bytes: u64,
    pub(super) sha256: String,
    pub(super) files: Vec<PinnedFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PinnedFile {
    pub(super) name: String,
    pub(super) size_bytes: u64,
    pub(super) sha256: String,
}

/// Why an archive isn't the pinned one, or couldn't be unpacked.
#[derive(Debug, thiserror::Error)]
pub(super) enum UnpackError {
    #[error("the download isn't the runtime this app expects")]
    WrongArchive,
    #[error("the archive holds something other than the runtime's files")]
    WrongContents,
    #[error("couldn't unpack the runtime: {0}")]
    Io(#[from] io::Error),
}

impl PinnedRuntime {
    /// Names this exact runtime in the install's record. Two archives of one llama.cpp release differ.
    pub(super) fn id(&self) -> String {
        format!("{} {}", self.release, self.sha256)
    }

    /// Unpacks `archive` into `into`, which must be empty.
    ///
    /// Nothing is read from the archive before its SHA-256 matches. Even then only the pinned names
    /// are ever created, as plain files directly in `into`, and each must hold the pinned bytes.
    pub(super) fn unpack(&self, archive: &[u8], into: &Path) -> Result<(), UnpackError> {
        if archive.len() as u64 != self.size_bytes || hex(&Sha256::digest(archive)) != self.sha256 {
            return Err(UnpackError::WrongArchive);
        }
        let mut left: HashSet<&str> = self.files.iter().map(|file| file.name.as_str()).collect();
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
        for entry in tar.entries()? {
            let mut entry = entry?;
            let file = self
                .files
                .iter()
                .find(|file| entry.path_bytes().as_ref() == file.name.as_bytes())
                .ok_or(UnpackError::WrongContents)?;
            let expected = entry.header().entry_type() == tar::EntryType::Regular && entry.size() == file.size_bytes;
            if !expected || !left.remove(file.name.as_str()) {
                return Err(UnpackError::WrongContents);
            }
            if write_hashed(&mut entry, &into.join(&file.name))? != file.sha256 {
                return Err(UnpackError::WrongContents);
            }
        }
        if left.is_empty() {
            Ok(())
        } else {
            Err(UnpackError::WrongContents)
        }
    }

    /// Whether `dir` holds exactly the pinned bytes, as plain files. Reads all of them (about 15 MB).
    pub(super) fn matches(&self, dir: &Path) -> bool {
        self.files.iter().all(|file| {
            let path = dir.join(&file.name);
            fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && m.len() == file.size_bytes)
                && hash_file(&path).is_ok_and(|hash| hash == file.sha256)
        })
    }
}

/// Parses a pin, `None` for `null`. Refuses one that could reach past the runtime's folder, another
/// host, or a runtime that can't start.
fn parse(json: &str) -> Result<Option<PinnedRuntime>, String> {
    let Some(pin) = serde_json::from_str::<Option<PinnedRuntime>>(json).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    if !pin.url.starts_with(HOST) {
        return Err(format!("the runtime must come from {HOST}"));
    }
    let mut names = HashSet::new();
    for file in &pin.files {
        if !is_runtime_file(&file.name) || !names.insert(file.name.as_str()) {
            return Err(format!("{:?} can't be a runtime file's name here", file.name));
        }
    }
    if !names.contains(LLAMA_SERVER_BINARY) || !names.contains(REQUIRED_DYLIB) {
        return Err(String::from("the runtime lacks a file it can't start without"));
    }
    let hashes = pin.files.iter().map(|file| &file.sha256).chain([&pin.sha256]);
    for hash in hashes {
        if hash.len() != 64 || !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(format!("{hash:?} isn't a lowercase SHA-256"));
        }
    }
    Ok(Some(pin))
}

/// Writes a new file and hands it to the drive, answering the SHA-256 of what was written.
fn write_hashed(from: &mut impl Read, to: &Path) -> io::Result<String> {
    let mut file = fs::File::create_new(to)?;
    let hash = copy_hashed(from, &mut file)?;
    sync_to_drive(&file)?;
    Ok(hash)
}

fn hash_file(path: &Path) -> io::Result<String> {
    copy_hashed(&mut fs::File::open(path)?, &mut io::sink())
}

fn copy_hashed(from: &mut impl Read, to: &mut impl Write) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let read = from.read(&mut buffer)?;
        if read == 0 {
            return Ok(hex(&hasher.finalize()));
        }
        hasher.update(&buffer[..read]);
        to.write_all(&buffer[..read])?;
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
pub(super) mod testing {
    //! Pins and archives of made-up runtimes.

    use super::*;

    /// One tar entry, as an attacker could write it.
    pub(in crate::ai) struct Entry<'a> {
        pub(in crate::ai) name: &'a str,
        pub(in crate::ai) kind: tar::EntryType,
        pub(in crate::ai) content: &'a [u8],
    }

    pub(in crate::ai) fn file<'a>(name: &'a str, content: &'a [u8]) -> Entry<'a> {
        Entry {
            name,
            kind: tar::EntryType::Regular,
            content,
        }
    }

    /// Writes names straight into the header: `tar::Builder` refuses the unsafe ones itself.
    pub(in crate::ai) fn archive(entries: &[Entry<'_>]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut builder = tar::Builder::new(gz);
        for entry in entries {
            let mut header = tar::Header::new_gnu();
            header.as_old_mut().name[..entry.name.len()].copy_from_slice(entry.name.as_bytes());
            header.set_entry_type(entry.kind);
            header.set_mode(0o4777);
            if entry.kind != tar::EntryType::Regular {
                header.set_link_name("/etc/hosts").expect("set the link's target");
            }
            header.set_size(entry.content.len() as u64);
            header.set_cksum();
            builder.append(&header, entry.content).expect("append an entry");
        }
        builder
            .into_inner()
            .expect("finish the tar")
            .finish()
            .expect("finish the gzip")
    }

    /// A pin for `archive` whose files are `files`. The archive needn't hold them.
    pub(in crate::ai) fn pin_for(archive: &[u8], files: &[(&str, &[u8])]) -> PinnedRuntime {
        PinnedRuntime {
            release: String::from("b2"),
            url: format!("{HOST}v9.9.9/runtime.tar.gz"),
            size_bytes: archive.len() as u64,
            sha256: hex(&Sha256::digest(archive)),
            files: files
                .iter()
                .map(|(name, content)| PinnedFile {
                    name: (*name).to_string(),
                    size_bytes: content.len() as u64,
                    sha256: hex(&Sha256::digest(content)),
                })
                .collect(),
        }
    }

    /// An intact runtime, every file holding `content`, and its pin.
    pub(in crate::ai) fn runtime(content: &str) -> (PinnedRuntime, Vec<u8>) {
        let bytes = content.as_bytes();
        let archive = archive(&[file(LLAMA_SERVER_BINARY, bytes), file(REQUIRED_DYLIB, bytes)]);
        let pin = pin_for(&archive, &[(LLAMA_SERVER_BINARY, bytes), (REQUIRED_DYLIB, bytes)]);
        (pin, archive)
    }
}

#[cfg(test)]
#[path = "runtime_pin_test.rs"]
mod tests;

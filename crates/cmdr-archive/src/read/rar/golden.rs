//! Test-only: loads the RAR fixtures and their golden manifests (schema in
//! `DETAILS.md` § Goldens), and names an `ArchiveError` the way a golden does.
//! Shared by every RAR test that holds the reader to the goldens.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::super::error::ArchiveError;
use super::super::source::{ArchiveByteSource, BytesSource};

pub(super) const FIXTURE_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/test-fixtures/rar");

/// A fixture file's bytes.
pub(super) fn fixture_bytes(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(FIXTURE_DIR).join(name)).unwrap_or_else(|e| panic!("read fixture {name}: {e}"))
}

/// A fixture as an in-memory byte source whose siblings are the other fixture
/// files, so a multi-volume set's first part opens the rest the way a folder
/// on disk would.
pub(super) fn fixture_source(name: &str) -> Arc<dyn ArchiveByteSource> {
    Arc::new(FixtureFile::new(name, &[]))
}

/// A fixture file whose siblings are the other files in the fixture folder,
/// apart from those `changed` overrides: `None` is a part deleted from the set,
/// `Some(bytes)` a part replaced (patched, or another part under its name).
pub(super) struct FixtureFile {
    bytes: BytesSource,
    changed: Arc<HashMap<String, Option<Vec<u8>>>>,
}

impl FixtureFile {
    /// `name`, with the parts in `hidden` gone.
    pub(super) fn new(name: &str, hidden: &[&str]) -> Self {
        let changed = hidden.iter().map(|name| ((*name).to_string(), None)).collect();
        Self::changed(name, changed)
    }

    /// `name`, with its siblings changed as `changed` says.
    pub(super) fn changed(name: &str, changed: HashMap<String, Option<Vec<u8>>>) -> Self {
        Self::at(name, &Arc::new(changed))
    }

    fn at(name: &str, changed: &Arc<HashMap<String, Option<Vec<u8>>>>) -> Self {
        let bytes = match changed.get(name) {
            Some(Some(bytes)) => bytes.clone(),
            _ => fixture_bytes(name),
        };
        Self {
            bytes: BytesSource::new(bytes),
            changed: Arc::clone(changed),
        }
    }
}

impl ArchiveByteSource for FixtureFile {
    fn size(&self) -> u64 {
        self.bytes.size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        self.bytes.read_at(offset, buf)
    }

    fn sibling(&self, name: &str) -> std::io::Result<Option<Arc<dyn ArchiveByteSource>>> {
        let present = match self.changed.get(name) {
            Some(change) => change.is_some(),
            None => Path::new(FIXTURE_DIR).join(name).is_file(),
        };
        Ok(present.then(|| Arc::new(FixtureFile::at(name, &self.changed)) as Arc<dyn ArchiveByteSource>))
    }
}

/// A golden's `size` field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GoldenSize {
    /// No `size` key: a directory.
    Absent,
    /// `null`: the header says the unpacked size is unknown.
    Unknown,
    Known(u64),
}

/// One entry of a golden, in archive order.
#[derive(Debug, Clone)]
pub(super) struct GoldenEntry {
    /// The RAW stored name, before `sanitize_entry_name`.
    pub path: String,
    pub is_dir: bool,
    pub is_symlink: bool,
    /// Where the link points, where the tool the golden is from says so.
    pub symlink_target: Option<String>,
    pub encrypted: bool,
    pub size: GoldenSize,
    pub mtime: Option<i64>,
    pub mode: Option<u32>,
    pub sha256: Option<String>,
    /// The `ArchiveError` variant reading this entry must fail with.
    pub error: Option<String>,
}

/// One fixture set's golden.
#[derive(Debug, Clone)]
pub(super) struct Golden {
    /// The set's first volume, the file Cmdr opens.
    pub fixture: String,
    /// `rar5` or `rar4`.
    pub format: String,
    /// The `ArchiveError` variant the whole archive must fail with.
    pub error: Option<String>,
    pub password: Option<String>,
    /// Every part's file name, for a multi-volume set.
    pub volumes: Vec<String>,
    pub entries: Vec<GoldenEntry>,
}

/// Every golden in the fixture dir, sorted by fixture.
pub(super) fn all_goldens() -> Vec<Golden> {
    let mut names: Vec<String> = cmdr_fs::dir_read::read_dir(FIXTURE_DIR)
        .expect("fixture dir exists")
        .filter_map(|entry| entry.expect("readable dir entry").file_name().into_string().ok())
        .filter(|name| name.ends_with(".expected.json"))
        .collect();
    names.sort();
    names.iter().map(|name| read_golden(name)).collect()
}

fn read_golden(file: &str) -> Golden {
    let text = std::fs::read_to_string(Path::new(FIXTURE_DIR).join(file)).expect("read golden");
    let json: Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("parse {file}: {e}"));
    let stem = file.strip_suffix(".expected.json").expect("golden suffix");
    let text_of = |key: &str| json.get(key).and_then(Value::as_str).map(str::to_owned);
    Golden {
        fixture: format!("{stem}.rar"),
        format: text_of("format").expect("a golden names its format"),
        error: text_of("error"),
        password: text_of("password"),
        volumes: json
            .get("volumes")
            .and_then(Value::as_array)
            .map(|parts| parts.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default(),
        entries: json
            .get("entries")
            .and_then(Value::as_array)
            .map(|entries| entries.iter().map(golden_entry).collect())
            .unwrap_or_default(),
    }
}

fn golden_entry(e: &Value) -> GoldenEntry {
    let flag = |key: &str| e.get(key).and_then(Value::as_bool).unwrap_or(false);
    let text = |key: &str| e.get(key).and_then(Value::as_str).map(str::to_owned);
    GoldenEntry {
        path: text("path").expect("an entry has a path"),
        is_dir: flag("is_dir"),
        is_symlink: flag("is_symlink"),
        symlink_target: text("symlink_target"),
        encrypted: flag("encrypted"),
        size: match e.get("size") {
            None => GoldenSize::Absent,
            Some(Value::Null) => GoldenSize::Unknown,
            Some(size) => GoldenSize::Known(size.as_u64().expect("a numeric size")),
        },
        mtime: e.get("mtime").and_then(Value::as_i64),
        mode: e.get("mode").and_then(Value::as_u64).map(|m| m as u32),
        sha256: text("sha256"),
        error: text("error"),
    }
}

/// The variant name a golden uses for `err`.
pub(super) fn error_kind(err: &ArchiveError) -> &'static str {
    match err {
        ArchiveError::NotAnArchive => "NotAnArchive",
        ArchiveError::Corrupt(_) => "Corrupt",
        ArchiveError::Encrypted => "Encrypted",
        ArchiveError::WrongPassword => "WrongPassword",
        ArchiveError::Unsupported(_) => "Unsupported",
        ArchiveError::TooLarge(_) => "TooLarge",
        ArchiveError::TooManyItems { .. } => "TooManyItems",
        ArchiveError::PathsTooLong { .. } => "PathsTooLong",
        ArchiveError::NotFound(_) => "NotFound",
        ArchiveError::IsADirectory(_) => "IsADirectory",
        ArchiveError::MissingVolume(_) => "MissingVolume",
        ArchiveError::IsALink(_) => "IsALink",
        ArchiveError::Io { .. } => "Io",
    }
}

/// The repo formatter's (oxfmt's) line width, which `golden_text` lays a
/// golden out to.
const PRINT_WIDTH: usize = 120;

/// A golden's file text, laid out exactly as the commit hook's formatter
/// (oxfmt, `.oxfmtrc.json`) leaves it, so a regenerate over committed goldens
/// changes nothing. serde's pretty printer already matches it except for one
/// thing: an array of scalars that fits on one line goes on one line (the
/// multi-volume sets' `volumes`).
pub(super) fn golden_text(golden: &Value) -> String {
    let pretty = serde_json::to_string_pretty(golden).expect("golden serializes");
    let mut out = Vec::new();
    let mut lines = pretty.lines();
    while let Some(line) = lines.next() {
        let Some(head) = line.strip_suffix('[') else {
            out.push(line.to_string());
            continue;
        };
        // The array's lines up to its closing bracket, if they're all scalars.
        let mut items = Vec::new();
        let mut close = None;
        let mut probe = lines.clone();
        for item in probe.by_ref() {
            let item = item.trim();
            if item.starts_with(']') {
                close = Some(item);
                break;
            }
            if item.ends_with('[') || item.ends_with('{') {
                break;
            }
            items.push(item.trim_end_matches(','));
        }
        let one_line = close.map(|close| format!("{head}[{}{close}", items.join(", ")));
        match one_line {
            Some(one_line) if one_line.chars().count() <= PRINT_WIDTH => {
                out.push(one_line);
                lines = probe;
            }
            _ => out.push(line.to_string()),
        }
    }
    out.join("\n") + "\n"
}

/// Lowercase hex SHA-256, as goldens store content hashes.
pub(super) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

//! Random zips, and what a reader shows of each: the model `mutator_random_zips_test.rs`
//! holds the code to. ❌ It never asks the reader, apart from [`check_the_reader`], which
//! holds that one to the model too.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::super::*;
use crate::{ArchiveFormat, ArchiveIndex, LocalFileSource};

/// xorshift64*, so every run tries the same zips.
pub(super) struct Dice(pub(super) u64);

impl Dice {
    pub(super) fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % sides
    }

    pub(super) fn one_in(&mut self, sides: usize) -> bool {
        self.roll(sides) == 0
    }

    pub(super) fn pick<'a, T>(&mut self, from: &'a [T]) -> &'a T {
        &from[self.roll(from.len())]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    File,
    Link,
    Folder,
}

/// An entry of a zip.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Entry {
    /// Its name as a reader decodes it.
    pub(super) name: String,
    /// Its name as stored.
    pub(super) raw: Vec<u8>,
    pub(super) kind: Kind,
    /// Unique in the zip for a file or a link, nothing for a folder.
    pub(super) body: String,
}

impl std::fmt::Debug for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // 250 folders deep reads better counted.
        let name = self.name.replace(DEEP, "<deep>/");
        let old = if self.raw == self.name.as_bytes() {
            ""
        } else {
            " (old encoding)"
        };
        write!(f, "{:?} {name:?} {:?}{old}", self.kind, self.body)
    }
}

/// 254 folders, so that what's in there is up to 257 levels deep.
pub(super) const DEEP: &str = concat!(
    "d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/",
    "d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/",
    "d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/",
    "d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/d/",
);

/// `é` as one character and as `e` with an accent are two names, as `a` and `A` are.
pub(super) const PARTS: [&str; 7] = ["a", "a", "b", "A", "é", "e\u{301}", "mimetype"];

/// The names of a Shift-JIS zip: `表` ends in a `\` byte there.
pub(super) const SHIFT_JIS_PARTS: [&str; 6] = ["a", "a", "b", "表", "写真表", "mimetype"];
/// Tells a reader the encoding, whatever an edit takes. No edit picks it.
pub(super) const SHIFT_JIS_ANCHOR: &str = "写真表写真写真表写真";

pub(super) fn in_shift_jis(name: &str) -> Vec<u8> {
    let encoded = |c: char| match c {
        '表' => vec![0x95, 0x5C],
        '写' => vec![0x8E, 0xCA],
        '真' => vec![0x90, 0x5E],
        ascii => vec![ascii as u8],
    };
    name.chars().flat_map(encoded).collect()
}

/// A few entries under few names, so that most zips hold a clash.
pub(super) fn random_zip(dice: &mut Dice) -> Vec<Entry> {
    let is_shift_jis = dice.one_in(4);
    let names: &[&str] = if is_shift_jis { &SHIFT_JIS_PARTS } else { &PARTS };
    let mut entries: Vec<Entry> = Vec::new();
    for at in 0..2 + dice.roll(7) {
        let parts = 1 + dice.roll(3);
        let mut name = String::from(*dice.pick(&["", "", "", "", "./", "/", r".\"]));
        let in_macosx = dice.one_in(4);
        if in_macosx {
            name.push_str(dice.pick(&["__MACOSX/", r"__MACOSX\"]));
        }
        if dice.one_in(25) {
            name.push_str(DEEP);
        }
        // Mostly sidecars, and a real file or Finder's own now and then.
        let is_sidecar = in_macosx && !dice.one_in(5);
        for part in 0..parts {
            let is_last = part + 1 == parts;
            if is_sidecar && is_last {
                name.push_str("._");
            }
            name.push_str(match dice.roll(25) {
                0 => "..",
                1 if in_macosx && is_last => ".DS_Store",
                _ => dice.pick(names),
            });
            if !is_last {
                name.push_str(dice.pick(&["/", "/", r"\", r"\", "//", "/./"]));
            }
        }
        let kind = match dice.roll(if is_sidecar { 60 } else { 18 }) {
            0..3 => Kind::Folder,
            3 => Kind::Link,
            _ => Kind::File,
        };
        if kind == Kind::Folder {
            // By its name, as most tools say it, or by its mode alone.
            name.push_str(dice.pick(&["/", "/", "/", r"\", ""]));
        } else if dice.one_in(40) {
            name.push('\\');
        }
        if entries.iter().any(|taken| taken.name == name) {
            continue;
        }
        entries.push(Entry {
            raw: if is_shift_jis {
                in_shift_jis(&name)
            } else {
                name.clone().into_bytes()
            },
            name,
            kind,
            body: if kind == Kind::Folder {
                String::new()
            } else {
                format!("#{at}")
            },
        });
    }
    if is_shift_jis {
        entries.push(Entry {
            name: SHIFT_JIS_ANCHOR.to_string(),
            raw: in_shift_jis(SHIFT_JIS_ANCHOR),
            kind: Kind::File,
            body: "anchor".to_string(),
        });
    }
    entries
}

pub(super) fn cleaned(name: &str) -> String {
    let parts = name.split(['/', '\\']).filter(|part| !matches!(*part, "" | "."));
    parts.collect::<Vec<_>>().join("/")
}

/// Whether a reader refuses the name, so nobody ever sees it and no edit touches it (#2240).
pub(super) fn is_refused(name: &str) -> bool {
    let path = cleaned(name);
    path.is_empty() || path.split('/').any(|part| part == "..") || path.split('/').count() > 256
}

pub(super) fn in_macosx(name: &str) -> bool {
    cleaned(name).split('/').next() == Some("__MACOSX")
}

pub(super) fn is_under(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

pub(super) fn is_at_or_under(path: &str, folder: &str) -> bool {
    path == folder || is_under(path, folder)
}

/// Where the sidecar of the item at `path` goes.
pub(super) fn sidecar_path(path: &str) -> String {
    match path.rsplit_once('/') {
        Some((parent, name)) => format!("__MACOSX/{parent}/._{name}"),
        None => format!("__MACOSX/._{path}"),
    }
}

/// The files and links (each by its place in the zip) and the folders a reader shows for
/// `entries`. The first of a file and a folder at one path wins, the last of two files.
#[derive(Debug, Default)]
pub(super) struct Shown {
    pub(super) files: BTreeMap<String, usize>,
    pub(super) folders: BTreeSet<String>,
}

pub(super) fn shown(entries: &[Entry]) -> Shown {
    let mut files = BTreeMap::new();
    let mut folders = BTreeSet::new();
    for (at, entry) in entries.iter().enumerate() {
        if in_macosx(&entry.name) || is_refused(&entry.name) {
            continue;
        }
        let path = cleaned(&entry.name);
        let mut parents: Vec<&str> = path.match_indices('/').map(|(at, _)| &path[..at]).collect();
        if entry.kind == Kind::Folder {
            parents.push(&path);
        }
        if parents.iter().any(|parent| files.contains_key(*parent)) {
            continue;
        }
        folders.extend(parents.into_iter().map(str::to_string));
        if !folders.contains(&path) {
            files.insert(path, at);
        }
    }
    Shown { files, folders }
}

impl Shown {
    pub(super) fn has(&self, path: &str) -> bool {
        self.files.contains_key(path) || self.folders.contains(path)
    }

    pub(super) fn items(&self) -> Vec<&String> {
        let items = self.files.keys().chain(&self.folders);
        items.filter(|path| *path != SHIFT_JIS_ANCHOR).collect()
    }

    /// Whether nothing shows the file `entry` holds, or the sidecar's file, and no newer version of
    /// it either: a refused name, one beneath a file, one at a folder's path, a real file in
    /// `__MACOSX`. The pane counts those as not listed, so no edit touches one (#2240).
    pub(super) fn leaves_out(&self, entry: &Entry) -> bool {
        if is_refused(&entry.name) {
            return true;
        }
        if entry.kind == Kind::Folder {
            return false;
        }
        let path = cleaned(&entry.name);
        let beneath_a_file = |path: &str| {
            path.match_indices('/')
                .any(|(at, _)| self.files.contains_key(&path[..at]))
        };
        if !in_macosx(&path) {
            return beneath_a_file(&path) || self.folders.contains(&path);
        }
        let leaf = path.rsplit('/').next().unwrap_or_default();
        match leaf.strip_prefix("._") {
            // The sidecar of nothing.
            Some("" | "." | "..") => false,
            Some(_) => beneath_a_file(&path.trim_start_matches("__MACOSX/").replacen("._", "", 1)),
            None => leaf != ".DS_Store",
        }
    }
}

/// How many files the pane says the zip holds that it doesn't list.
pub(super) fn count_left_out(entries: &[Entry]) -> usize {
    let shown = shown(entries);
    let mut counted: BTreeSet<String> = BTreeSet::new();
    for entry in entries.iter().filter(|entry| entry.kind != Kind::Folder) {
        let path = cleaned(&entry.name);
        if is_refused(&entry.name) {
            // It has no path, so it's counted by the name.
            counted.insert(entry.name.clone());
        } else if shown.leaves_out(entry) && !(in_macosx(&path) && path.contains("/._")) {
            counted.insert(path);
        }
    }
    counted.len()
}

/// The place of the sidecar the item at `path` wears: the last one there.
pub(super) fn worn(entries: &[Entry], path: &str) -> Option<usize> {
    let sidecar = sidecar_path(path);
    entries
        .iter()
        .rposition(|entry| entry.kind == Kind::File && !is_refused(&entry.name) && cleaned(&entry.name) == sidecar)
}

pub(super) fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    crc.sum()
}

/// A zip of `entries` made on a Unix, each stored as is.
pub(super) fn zip_of(entries: &[Entry]) -> Vec<u8> {
    let (mut zip, mut directory) = (Vec::new(), Vec::new());
    for entry in entries {
        let name = &entry.raw;
        let flags: u16 = if *name == entry.name.as_bytes() { 1 << 11 } else { 0 };
        let mode: u32 = match entry.kind {
            Kind::File => 0o100_644,
            Kind::Link => 0o120_777,
            Kind::Folder => 0o040_755,
        };
        // What both headers hold: version needed, flags, stored, 1980-01-01 00:00, CRC, sizes, name length.
        let mut facts = 20u16.to_le_bytes().to_vec();
        facts.extend(flags.to_le_bytes());
        facts.extend([0, 0, 0, 0, 0x21, 0]);
        facts.extend(crc32(entry.body.as_bytes()).to_le_bytes());
        facts.extend((entry.body.len() as u32).to_le_bytes());
        facts.extend((entry.body.len() as u32).to_le_bytes());
        facts.extend((name.len() as u16).to_le_bytes());

        directory.extend(b"PK\x01\x02\x14\x03");
        directory.extend(&facts);
        // No extra field, comment, second disk, or internal attributes.
        directory.extend([0; 8]);
        directory.extend((mode << 16).to_le_bytes());
        directory.extend((zip.len() as u32).to_le_bytes());
        directory.extend(name);

        zip.extend(b"PK\x03\x04");
        zip.extend(&facts);
        zip.extend([0; 2]);
        zip.extend(name);
        zip.extend(entry.body.as_bytes());
    }
    let start = zip.len() as u32;
    let count = (entries.len() as u16).to_le_bytes();
    zip.extend(&directory);
    zip.extend(b"PK\x05\x06\0\0\0\0");
    zip.extend(count);
    zip.extend(count);
    zip.extend((directory.len() as u32).to_le_bytes());
    zip.extend(start.to_le_bytes());
    zip.extend([0; 2]);
    zip
}

/// Each entry's stored name, kind, and contents.
pub(super) fn read(path: &Path) -> Vec<(String, Kind, String)> {
    let mut archive = ZipArchive::new(File::open(path).expect("open the zip")).expect("the zip parses");
    (0..archive.len())
        .map(|at| {
            let mut entry = archive.by_index(at).expect("an entry");
            let mut body = String::new();
            entry.read_to_string(&mut body).expect("read the entry");
            let kind = match entry.unix_mode().unwrap_or_default() & 0o170_000 {
                0o120_000 => Kind::Link,
                0o040_000 => Kind::Folder,
                // A Windows host records no such mode for a new folder.
                _ if entry.name_raw().ends_with(b"/") => Kind::Folder,
                _ => Kind::File,
            };
            (entry.name_raw().escape_ascii().to_string(), kind, body)
        })
        .collect()
}

pub(super) fn index(path: &Path) -> ArchiveIndex {
    let source = std::sync::Arc::new(LocalFileSource::open(path).expect("open the zip"));
    ArchiveIndex::parse(source, ArchiveFormat::Zip, None).expect("the zip browses")
}

/// Holds the app's reader to what the zip of `entries` at `path` shows, and to the count of what
/// it doesn't.
pub(super) fn check_the_reader(path: &Path, entries: &[Entry]) {
    let index = index(path);
    let (mut files, mut folders) = (Vec::new(), BTreeSet::new());
    let mut pending = vec![String::new()];
    while let Some(folder) = pending.pop() {
        for node in index.list(&folder).expect("a folder lists") {
            if node.is_dir {
                pending.push(node.path.clone());
                folders.insert(node.path);
            } else {
                files.push(node.path);
            }
        }
    }
    files.sort_unstable();
    let shown = shown(entries);
    assert_eq!(files, shown.files.into_keys().collect::<Vec<_>>(), "{entries:?}");
    assert_eq!(folders, shown.folders, "{entries:?}");
    assert_eq!(index.unlisted_files(), count_left_out(entries), "{entries:?}");
}

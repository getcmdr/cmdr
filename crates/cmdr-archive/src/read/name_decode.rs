//! Decodes the member names a tar or a cabinet records as bytes, with no
//! reliable say on their encoding: all of them in one encoding they share, once
//! the parser has seen every name. `DETAILS.md` § "Filename encoding".
//!
//! Decoding can give two files one path: a name that was UTF-8 all along may
//! spell what another's bytes decode to, and Shift_JIS, GBK, Big5, and EUC-JP
//! each hold characters with two spellings. The tree keeps one row per path, so
//! one of the two would vanish from the listing and from what an extract writes.
//! [`keep_apart`] numbers it instead.

use std::collections::HashMap;
use std::hash::{BuildHasher, Hash, Hasher, RandomState};

use cmdr_fs::numbered_names::{numbered_name, split_extension, split_sequence};

use super::error::ArchiveError;
use super::link_target::LinkTarget;
use super::name::{SanitizedName, sanitize_entry_name};
use super::name_detect;
use super::name_encoding::ByteEncoding;
use super::raw::{MAX_TREE_NODES, RawEntry};

/// A member name still in the archive's own bytes.
pub(super) struct UndecodedName {
    /// The index of its entry in the parse's output.
    pub(super) entry: usize,
    pub(super) bytes: Vec<u8>,
}

/// Decodes `undecoded` in one encoding they share, into their entries' names.
/// Only they vote on it. A file whose path another one has by then is numbered,
/// a name of `entries` that was text already keeping its own.
pub(super) fn decode_names<H>(entries: &mut [(RawEntry, H)], undecoded: &[UndecodedName]) -> Result<(), ArchiveError> {
    if undecoded.is_empty() {
        decode_targets(entries, None);
        return Ok(());
    }
    let encoding = shared_encoding(undecoded.iter().map(|name| &name.bytes));
    for name in undecoded {
        entries[name.entry].0.name = encoding.decode(&name.bytes);
    }
    let numbered_any = keep_apart(entries, undecoded)?;
    decode_targets(entries, (!numbered_any).then_some(encoding));
    Ok(())
}

/// Reads the links' targets that aren't text in `encoding`, the one the names were in, so
/// that a link still says what its file is called now. Without one (no name to tell it by,
/// or a name that was numbered, so a target may mean either file) such a link is
/// unreadable, ❌ never a guess that leads nowhere.
fn decode_targets<H>(entries: &mut [(RawEntry, H)], encoding: Option<ByteEncoding>) {
    for (entry, _) in entries {
        if let Some(link) = entry.link.take_if(|link| matches!(link, LinkTarget::Undecoded(_))) {
            entry.link = Some(link.decoded(encoding));
        }
    }
}

/// The encoding `names` read in. Shift_JIS needs one name only it explains, since
/// most accented names decode as it too; another encoding has to be recognized;
/// and Windows-1252 is the answer when unsure.
fn shared_encoding<B: AsRef<[u8]>>(names: impl Iterator<Item = B> + Clone) -> ByteEncoding {
    ByteEncoding::plainly_shared_by(names.clone())
        .or_else(|| name_detect::detect(names).map(ByteEncoding::Detected))
        .unwrap_or(ByteEncoding::Windows1252)
}

/// Numbers (`photo (1).jpg`) each file whose path another file, or a folder, has
/// under a name of different bytes. The same bytes twice stay one path: that's a
/// tar holding two versions of a file, and the later one wins.
///
/// Folders whose names decode alike stay one folder, which loses nothing. Only
/// paths outside ASCII are looked at: an ASCII one has one spelling. Answers whether it
/// numbered any.
fn keep_apart<H>(entries: &mut [(RawEntry, H)], undecoded: &[UndecodedName]) -> Result<bool, ArchiveError> {
    let mut raw: Vec<Option<&[u8]>> = vec![None; entries.len()];
    for name in undecoded {
        raw[name.entry] = Some(&name.bytes);
    }
    let mut claims = Claims::default();
    // Names that were text already claim before the decoded ones, so they keep
    // their paths; and folders before files, so it's a file that's numbered.
    for was_text in [true, false] {
        for (index, (entry, _)) in entries.iter().enumerate() {
            if raw[index].is_none() == was_text
                && let Some(path) = path_to_check(&entry.name)
            {
                claims.claim_folders(&path, entry.is_dir, was_text)?;
            }
        }
    }
    let mut numbered_any = false;
    for was_text in [true, false] {
        for (index, (entry, _)) in entries.iter_mut().enumerate() {
            if raw[index].is_none() == was_text
                && !entry.is_dir
                && let Some(path) = path_to_check(&entry.name)
            {
                let bytes = raw[index].unwrap_or(entry.name.as_bytes());
                if let Some(numbered) = claims.claim_file(&path, bytes, was_text)? {
                    entry.name = numbered;
                    numbered_any = true;
                }
            }
        }
    }
    Ok(numbered_any)
}

/// The path the tree will hold `name` at, when another name could spell it too.
fn path_to_check(name: &str) -> Option<String> {
    if name.is_ascii() {
        return None;
    }
    match sanitize_entry_name(name) {
        SanitizedName::Accepted(path) => Some(path),
        SanitizedName::Quarantined(_) => None,
    }
}

/// Who has a path.
#[derive(Clone, Copy)]
enum Claim {
    /// A folder, and whether some name that was text already puts it there.
    Folder { was_text: bool },
    /// A file, by the hash of its name's own bytes.
    File { bytes: u64 },
}

/// The paths taken so far. By hash, so a big archive's paths aren't all copied
/// once more; the hasher is seeded per archive, so no archive can aim for two
/// paths with one hash.
// DEFAULT-OK: no path is taken before the first name.
#[derive(Default)]
struct Claims {
    hasher: RandomState,
    by_path: HashMap<u64, Claim>,
    /// The files numbered so far, by path and bytes, so a file held twice gets one
    /// number.
    numbered: HashMap<(u64, u64), String>,
    /// How many numbers a path has used up.
    used: HashMap<u64, u32>,
}

impl Claims {
    /// Claims every folder on the way to `path`, and `path` itself when `is_dir`.
    fn claim_folders(&mut self, path: &str, is_dir: bool, was_text: bool) -> Result<(), ArchiveError> {
        // One running hash, so a path many folders deep is still read once.
        let mut hasher = self.hasher.build_hasher();
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            part.hash(&mut hasher);
            if parts.peek().is_none() && !is_dir {
                break;
            }
            self.by_path
                .entry(hasher.finish())
                .or_insert(Claim::Folder { was_text });
        }
        self.check_size()
    }

    /// Claims `path` for a file whose name is `bytes`, or answers the numbered path
    /// it takes instead.
    fn claim_file(&mut self, path: &str, bytes: &[u8], was_text: bool) -> Result<Option<String>, ArchiveError> {
        let at = self.path_hash(path);
        let bytes = self.bytes_hash(bytes);
        let free = match self.by_path.get(&at) {
            None => true,
            Some(Claim::File { bytes: theirs }) => *theirs == bytes,
            // Two names that were text already clash in the archive itself, which
            // the tree settles.
            Some(Claim::Folder { was_text: theirs }) => *theirs && was_text,
        };
        if free {
            self.by_path.entry(at).or_insert(Claim::File { bytes });
            self.check_size()?;
            return Ok(None);
        }
        if let Some(numbered) = self.numbered.get(&(at, bytes)) {
            return Ok(Some(numbered.clone()));
        }
        loop {
            let used = self.used.entry(at).or_insert(0);
            let candidate = numbered_path(path, *used);
            *used += 1;
            let candidate_at = self.path_hash(&candidate);
            if self.by_path.contains_key(&candidate_at) {
                continue;
            }
            self.by_path.insert(candidate_at, Claim::File { bytes });
            self.numbered.insert((at, bytes), candidate.clone());
            self.check_size()?;
            return Ok(Some(candidate));
        }
    }

    fn path_hash(&self, path: &str) -> u64 {
        let mut hasher = self.hasher.build_hasher();
        path.split('/').for_each(|part| part.hash(&mut hasher));
        hasher.finish()
    }

    /// The hash of a name's own bytes, `./photo.jpg` and `photo.jpg` being one.
    fn bytes_hash(&self, bytes: &[u8]) -> u64 {
        let mut hasher = self.hasher.build_hasher();
        bytes
            .split(|byte| *byte == b'/')
            .filter(|part| !part.is_empty() && *part != b".")
            .for_each(|part| part.hash(&mut hasher));
        hasher.finish()
    }

    /// Every path here is one the tree has to hold too, so its cap holds here.
    fn check_size(&self) -> Result<(), ArchiveError> {
        if self.by_path.len() > MAX_TREE_NODES {
            return Err(ArchiveError::TooLarge(format!(
                "its paths outside ASCII exceed the {MAX_TREE_NODES}-node limit"
            )));
        }
        Ok(())
    }
}

/// `path` with the number a file takes once `used` others are used up:
/// `a/photo (1).jpg`, and `photo (1).jpg` goes on at `photo (2).jpg`.
fn numbered_path(path: &str, used: u32) -> String {
    let (folder, leaf) = path
        .rsplit_once('/')
        .map_or((None, path), |(folder, leaf)| (Some(folder), leaf));
    let (stem, extension) = split_extension(leaf);
    let (base, first) = split_sequence(stem);
    let leaf = match first.checked_add(used) {
        Some(number) => numbered_name(base, extension, number),
        // A number too big to go on from is part of the name.
        None => numbered_name(stem, extension, used + 1),
    };
    folder.map_or_else(|| leaf.clone(), |folder| format!("{folder}/{leaf}"))
}

#[cfg(test)]
#[path = "name_decode_test.rs"]
mod name_decode_test;

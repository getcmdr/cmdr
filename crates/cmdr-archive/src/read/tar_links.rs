//! A tar's hard links: which contents each name has, and how a one-pass extract
//! serves contents several wanted names share. `DETAILS.md` § "Hard links in a
//! tar".
//!
//! A tar stores a file's data once, under its first name; every other name is an
//! entry that only says "the same as that one". [`resolve`] plays the archive
//! through the way `tar -x` would, by names alone, and gives each entry the data
//! its name ends up with. ❌ Nothing here makes a link on disk: an extract writes
//! each name as a file of its own (`docs/threat-model.md`).

use std::collections::{BTreeMap, HashMap, HashSet};

use super::name::{MAX_ENTRY_PATH_BYTES, SanitizedName, sanitize_entry_name};
use super::name_decode::UndecodedName;
use super::raw::{RawEntry, XattrBudget};
use super::tar::{Stored, TarMember, Unreadable};

/// An entry that is another entry's file.
pub(super) struct HardLink {
    /// The index of its entry in the parse's output.
    entry: usize,
    /// The name it gives for its target, in the archive's own bytes. Empty when
    /// it gives none, or one too long to be an entry's.
    target: Vec<u8>,
}

impl HardLink {
    pub(super) fn new(entry: usize, target: Option<&[u8]>) -> Self {
        let target = target.filter(|name| name.len() <= MAX_ENTRY_PATH_BYTES);
        Self {
            entry,
            target: target.unwrap_or_default().to_vec(),
        }
    }

    pub(super) fn target_len(&self) -> usize {
        self.target.len()
    }
}

/// The contents one or more names share, as an inode has them.
struct Contents {
    data: Result<Stored, Unreadable>,
    size: Option<u64>,
    /// What the archive holds of them, less than their size for a sparse file.
    stored: u64,
    is_symlink: bool,
    /// The entry that brought them in, whose xattrs are theirs.
    entry: usize,
}

/// Gives every hard link of `entries` its target's contents: the size it lists,
/// where its data is, and that it's a symlink when the target is one. A link
/// whose target isn't an EARLIER file or symlink of the archive has no data
/// ([`Unreadable::LeadsNowhere`]) and no size, so it lists as a file of unknown
/// size and its read fails, ❌ never as an empty file. One whose own records are
/// damaged is as unreadable as any entry, and leaves its target alone.
///
/// A name means what it meant at that point in the archive, so a target a later
/// entry replaces keeps its old contents under the link. A link that carries data
/// of its own (pax tars may) gives it to every name it shares, unless the file
/// already has as much.
///
/// Names compare as the archive spells them, cleaned like every entry's: ❗ in
/// their own bytes, before they're decoded, since two files whose names decode
/// alike are told apart only there, and one of them is numbered afterwards. So
/// this runs BEFORE `decode_names`.
pub(super) fn resolve(
    entries: &mut [(RawEntry, TarMember)],
    undecoded: &[UndecodedName],
    links: &[HardLink],
    xattrs: &mut XattrBudget,
) {
    if links.is_empty() {
        return;
    }
    let targets: Vec<Option<Vec<u8>>> = links.iter().map(|link| path_key(&link.target)).collect();
    // Only these are looked up, so only these are held.
    let targeted: HashSet<&[u8]> = targets.iter().flatten().map(Vec::as_slice).collect();
    let mut undecoded = undecoded.iter().peekable();
    let mut links = links.iter().zip(&targets).peekable();

    let mut contents: Vec<Contents> = Vec::new();
    let mut by_name: HashMap<&[u8], usize> = HashMap::new();
    let mut found: Vec<(usize, Option<usize>)> = Vec::new();
    for (index, (entry, member)) in entries.iter().enumerate() {
        let raw = undecoded.next_if(|name| name.entry == index);
        let link = links.next_if(|(link, _)| link.entry == index);
        if entry.is_dir {
            continue;
        }
        let name = raw.map_or(entry.name.as_bytes(), |raw| &raw.bytes);
        let name = path_key(name).and_then(|key| targeted.get(key.as_slice()).copied());
        if link.is_none() && name.is_none() {
            continue;
        }
        let own = Contents {
            data: member.data.clone(),
            size: entry.size,
            stored: entry.compressed_size,
            is_symlink: entry.is_symlink,
            entry: index,
        };
        let target = link
            .and_then(|(_, target)| target.as_deref())
            .and_then(|target| by_name.get(target).copied());
        let has_data = link.is_none() || entry.size != Some(0);
        let at = match target {
            // The file's own data again, or a size with none behind it that
            // passed for data: the file's stays, which is right either way.
            Some(at) if contents[at].data.is_ok() && contents[at].size == own.size => Some(at),
            Some(at) if has_data && own.data.is_ok() && !contents[at].is_symlink => {
                contents[at].data = own.data;
                contents[at].size = own.size;
                contents[at].stored = own.stored;
                Some(at)
            }
            _ if has_data => {
                contents.push(own);
                Some(contents.len() - 1)
            }
            target => target,
        };
        match (name, at) {
            (Some(name), Some(at)) => {
                by_name.insert(name, at);
            }
            (Some(name), None) => {
                by_name.remove(name);
            }
            (None, _) => {}
        }
        found.push((index, at));
    }

    for (index, at) in found {
        let shared = at.map(|at| &contents[at]);
        let borrowed = match shared {
            Some(shared) if shared.entry != index && entries[index].0.xattrs.is_empty() => {
                // GNU tar records a file's xattrs on its first name alone.
                let of = &entries[shared.entry].0.xattrs;
                of.iter()
                    .filter(|xattr| xattrs.take(xattr.name.len(), xattr.value.len()))
                    .cloned()
                    .collect()
            }
            _ => Vec::new(),
        };
        let (entry, member) = &mut entries[index];
        entry.xattrs.extend(borrowed);
        entry.size = shared.and_then(|shared| shared.size);
        entry.compressed_size = shared.map_or(0, |shared| shared.stored);
        entry.is_symlink = shared.is_some_and(|shared| shared.is_symlink);
        member.data = shared.map_or(Err(Unreadable::LeadsNowhere), |shared| shared.data.clone());
    }
}

/// What `name` compares as: the path the tree cleans it to, or `None` when it
/// takes no such name. One that isn't UTF-8 stays in its own bytes, without the
/// parts that name no folder (`./photo.jpg` is `photo.jpg`). The two kinds never
/// meet: cleaning leaves bytes that aren't UTF-8 as such.
fn path_key(name: &[u8]) -> Option<Vec<u8>> {
    match std::str::from_utf8(name) {
        Ok(text) => accepted(text).map(String::into_bytes),
        Err(_) => {
            accepted(&String::from_utf8_lossy(name))?;
            let parts: Vec<&[u8]> = name
                .split(|byte| *byte == b'/')
                .filter(|part| !part.is_empty() && *part != b".")
                .collect();
            Some(parts.join(&b'/'))
        }
    }
}

fn accepted(name: &str) -> Option<String> {
    match sanitize_entry_name(name) {
        SanitizedName::Accepted(path) => Some(path),
        SanitizedName::Quarantined(_) => None,
    }
}

/// The biggest file a one-pass extract holds in memory to hand out under more
/// than one name (one such file at a time). A bigger one is decoded again for
/// each further name ([`passes`]).
pub(super) const MAX_REPEATED_BYTES: u64 = 4 * 1024 * 1024;

/// One decode through the stream: what each member's data, by its offset, goes
/// out as.
pub(super) type Pass<T> = BTreeMap<u64, Vec<T>>;

/// One wanted file of a one-pass extract.
pub(super) struct WantedFile<T> {
    pub(super) data_offset: u64,
    pub(super) size: u64,
    pub(super) file: T,
}

/// How a one-pass extract serves `files`: the first decode takes everything, up
/// to [`MAX_REPEATED_BYTES`] under all its wanted names at once, and each further
/// name of a bigger file waits for a decode of its own. So a folder whose big
/// files each have two names in it takes two decodes, however many files there
/// are, and one without its links' targets takes one.
///
/// Names of one file go in the order `files` has them.
pub(super) fn passes<T>(files: impl IntoIterator<Item = WantedFile<T>>) -> Vec<Pass<T>> {
    let mut names_so_far: HashMap<u64, usize> = HashMap::new();
    let mut passes: Vec<Pass<T>> = Vec::new();
    for wanted in files {
        let pass = if wanted.size <= MAX_REPEATED_BYTES {
            0
        } else {
            let names = names_so_far.entry(wanted.data_offset).or_insert(0);
            *names += 1;
            *names - 1
        };
        if passes.len() <= pass {
            passes.resize_with(pass + 1, Pass::new);
        }
        passes[pass].entry(wanted.data_offset).or_default().push(wanted.file);
    }
    passes
}

#[cfg(test)]
#[path = "tar_links_test.rs"]
mod tar_links_test;

//! Planning an edit: which original entries a [`Changeset`] keeps, and under
//! what name. Pure bookkeeping over the source archive's central directory; the
//! temp+rename write that follows lives in [`super::mutator`].

use cmdr_fs::log_private::LogPrivate;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::Read;

use zip::ZipArchive;
use zip::read::ZipFile;

use super::changeset::{Changeset, MutationError};
use super::original::HeldZip;
use super::pick::{ByHeaderOffset, Fate, Listing, Picks, Seen, picks_anything, unreadable};
use crate::apple_double;
use crate::read::{SanitizedName, ZipListing, cleaned_entry_name, names_a_folder, sanitize_entry_name};

/// One original entry kept in the rewrite, with its post-edit name.
pub(super) struct RetainedEntry {
    /// The entry's index in the source `ZipArchive`.
    pub(super) index: usize,
    /// `None` keeps the stored name bytes as they are.
    pub(super) new_name: Option<String>,
    pub(super) compressed_size: u64,
}

/// An entry of the zip as the edit leaves it, for [`refuse_what_wouldnt_show`].
struct Outcome<'a> {
    /// Its path, cleaned as the reader cleans it.
    path: Cow<'a, str>,
    is_dir: bool,
    standing: Standing,
}

/// What the list has to do with an entry the edit leaves in the zip.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// The edit writes it.
    New,
    /// The edit writes it in the place of a file that showed.
    Replacing,
    /// It stays, under a new name or not, and the list shows it.
    Shows,
    /// It stays, and the list doesn't show it.
    Hidden,
    /// It stays, and nobody asked the list: an edit that only adds.
    Unasked,
}

impl Standing {
    fn is_written(self) -> bool {
        matches!(self, Self::New | Self::Replacing)
    }
}

/// What an edit keeps of the original archive.
pub(super) struct RetainedPlan {
    /// How many bytes precede the zip data (a self-extractor stub), copied to
    /// the start of the new archive verbatim. 0 for a plain zip.
    pub(super) prefix_len: u64,
    pub(super) entries: Vec<RetainedEntry>,
    /// The prefix and the kept entries' compressed bytes, for the progress total.
    pub(super) bytes: u64,
    /// Original items (sidecars aside) the edit drops or renames, for the
    /// user-facing affected-item tally (`entries_changed`), NOT the
    /// retained-rewrite total.
    pub(super) deleted_count: usize,
    pub(super) renamed_count: usize,
    /// The added files that replace one the edit drops, by inner path.
    pub(super) replacements: BTreeMap<String, Replacement>,
}

/// Where an added file goes that replaces a file of the archive: into the
/// dropped one's place in the entry order, where it shows exactly as that one
/// did. ❌ Not behind the kept entries: of a file and a folder at one path the
/// first wins, so behind an entry stored beneath its name the new file would
/// never show.
pub(super) struct Replacement {
    /// The index in [`RetainedPlan::entries`] it's written ahead of.
    pub(super) before: usize,
    /// The dropped entry's place in the central directory.
    pub(super) dropped: usize,
    /// The stored name it takes instead of its inner path: see
    /// [`name_replacements`]. Nearly always `None`.
    pub(super) stored_name: Option<String>,
}

/// Plans the retained set: for each original entry, whether it stays and under
/// what name. One raw lookup per entry reads the name + compressed size together.
///
/// What a delete, a rename, or an Overwrite picks is looked up in the reader's
/// tree, the list the person picked it from (`pick.rs`), and an item that isn't
/// there refuses the whole edit.
pub(super) fn plan_retained(
    src: &mut ZipArchive<File>,
    original: &HeldZip,
    changeset: &Changeset,
) -> Result<RetainedPlan, MutationError> {
    let listing = Listing::read(original, changeset);
    refuse_a_folded_duplicate(src, listing.as_ref().map_or(&[], |listing| &listing.entries))?;
    let listing = match listing {
        Ok(listing) => listing,
        // Without the tree there's no telling what a pick meant, so the edit
        // stops, the archive untouched. An edit that only adds picks nothing.
        Err(err) if picks_anything(changeset) => return Err(unreadable(err)),
        Err(err) => {
            log::warn!(target: "archive_mutator", "Couldn't read {}'s entry names the way the reader shows them, so the edit goes by the zip crate's: {err}", LogPrivate::path(original.path()));
            Listing::unread()
        }
    };
    let mut picks = Picks::find(&listing, changeset)?;
    let written = changeset.adds.iter().map(|add| &add.inner_path);
    for name in written.chain(&changeset.mkdirs) {
        refuse_a_name_nobody_would_see(name)?;
    }
    let mut by_offset = ByHeaderOffset::new(&listing.entries);

    let prefix_len = leading_bytes_len(src);
    let mut plan = RetainedPlan {
        prefix_len,
        entries: Vec::with_capacity(src.len()),
        bytes: prefix_len,
        deleted_count: 0,
        renamed_count: 0,
        replacements: BTreeMap::new(),
    };
    let mut kept: Vec<Outcome<'_>> = Vec::with_capacity(src.len());
    // The root `mimetype` goes ahead of every kept entry, whatever it replaces.
    let added: HashSet<&str> = changeset
        .adds
        .iter()
        .filter(|add| !super::mutator::is_root_mimetype(add))
        .map(|add| add.inner_path.trim_matches('/'))
        .collect();
    for index in 0..src.len() {
        let file = src.by_index_raw(index).map_err(MutationError::Zip)?;
        let at = by_offset.take(file.header_start());
        let listed = at.map(|at| &listing.entries[at]);
        // The `zip` crate's own reading of the name is the fallback, for an
        // entry the reader didn't list.
        let unlisted = match listed {
            Some(_) => String::new(),
            None => file.name().map_err(MutationError::Zip)?.into_owned(),
        };
        // A folder by its name or by its recorded mode (a Unix `S_IFDIR` or the DOS
        // directory bit), as the reader decides. ❌ Not `ZipFile::is_dir`: it looks at
        // the raw name's last byte, and `表` ends in a `\` byte in Shift-JIS.
        let is_dir = listed.map_or_else(
            || {
                names_a_folder(&unlisted, file.size())
                    || file.unix_mode().is_some_and(|mode| mode & 0o170000 == 0o040000)
            },
            |listed| listed.is_dir,
        );
        let entry = match listed {
            Some(listed) => Seen::new(&listing, &listed.name, is_dir, listed.shown_at.as_deref()),
            None => Seen::new(&listing, &unlisted, is_dir, None),
        };
        let compressed_size = file.compressed_size();
        let new_name = match picks.fate(at, &entry) {
            Fate::Goes => {
                plan.deleted_count += usize::from(!entry.is_sidecar);
                if let Some(dropped) = at
                    && let Some(path) = picks.picked_file(dropped).filter(|path| added.contains(path))
                {
                    let replacement = Replacement {
                        before: plan.entries.len(),
                        dropped,
                        stored_name: None,
                    };
                    plan.replacements.insert(path.to_string(), replacement);
                    kept.push(Outcome {
                        path: Cow::Owned(path.to_string()),
                        is_dir: false,
                        standing: Standing::Replacing,
                    });
                }
                continue;
            }
            Fate::Stays => None,
            Fate::Renamed(new_name) => {
                plan.renamed_count += usize::from(!entry.is_sidecar);
                if entry.shown_at.is_some() {
                    refuse_a_name_nobody_would_see(&new_name)?;
                }
                Some(new_name)
            }
        };
        // Refuse before creating any temp: keeping an encrypted entry whose
        // scheme the raw copy can't carry could leave it undecryptable.
        // Bailing here keeps the original untouched.
        if !carries_its_encryption(&file) {
            return Err(MutationError::EncryptedEntryRetained {
                name: entry.name.to_string(),
            });
        }
        // A refused name has no place in the tree, so nothing the edit writes clashes with it.
        if !entry.refused {
            kept.push(Outcome {
                path: match &new_name {
                    Some(new_name) => Cow::Owned(cleaned_entry_name(new_name).into_owned()),
                    None => Cow::Owned(entry.cleaned.into_owned()),
                },
                is_dir,
                standing: match entry.shown_at {
                    Some(_) => Standing::Shows,
                    None if picks_anything(changeset) => Standing::Hidden,
                    None => Standing::Unasked,
                },
            });
        }
        plan.entries.push(RetainedEntry {
            index,
            new_name,
            compressed_size,
        });
        plan.bytes += compressed_size;
    }
    name_replacements(src, &plan.entries, &mut plan.replacements, &listing.entries, changeset)?;
    picks.check_all_met()?;
    refuse_what_wouldnt_show(&in_written_order(kept, changeset, &plan.replacements))?;
    Ok(plan)
}

/// Gives a replacing file another stored name than its inner path when an entry
/// the edit keeps has that one, since no two entries here can share a name.
///
/// A name can be taken with nothing listed under it: of `dir/a.txt` and
/// `dir\a.txt` in one zip, the list shows the later one. A file replacing that
/// one then takes the name it had, so it shows in its place and the hidden one
/// stays as it was. With that name taken too, or with a renamed folder bringing
/// two spellings of a path down to one name, the edit is refused: writing it
/// would mean dropping an entry nobody saw. An edit that writes a name the list
/// DOES show is the caller's mistake, refused here too.
fn name_replacements(
    src: &ZipArchive<File>,
    entries: &[RetainedEntry],
    replacements: &mut BTreeMap<String, Replacement>,
    listed: &[ZipListing],
    changeset: &Changeset,
) -> Result<(), MutationError> {
    let taken = |name: &str| MutationError::DuplicateEntryName {
        name: Some(cleaned_entry_name(name).into_owned()),
    };
    let mut written: HashSet<&str> = HashSet::new();
    for name in entries.iter().filter_map(|entry| entry.new_name.as_deref()) {
        if !written.insert(name) {
            return Err(taken(name));
        }
    }
    // Whether an entry keeps `name` as its stored name. `entries` are in order.
    let is_kept = |name: &str| {
        let index = src.index_for_name_raw(name.as_bytes());
        let kept = index.and_then(|index| entries.binary_search_by_key(&index, |entry| entry.index).ok());
        kept.is_some_and(|at| entries[at].new_name.is_none())
    };
    // A new item can meet an entry nobody saw at its very name: a folder that replaces
    // a file, a folder entry that file hid.
    let files = changeset.adds.iter().map(|add| add.inner_path.trim_matches('/'));
    let files = files
        .filter(|path| !replacements.contains_key(*path))
        .map(Cow::Borrowed);
    let folders = changeset.mkdirs.iter().map(|dir| dir.trim_matches('/'));
    let folders = folders.map(|dir| Cow::Owned(format!("{dir}/")));
    if let Some(name) = files.chain(folders).find(|name| is_kept(name)) {
        return Err(taken(&name));
    }
    for (path, replacement) in replacements.iter_mut().filter(|(path, _)| is_kept(path)) {
        let instead = listed[replacement.dropped].name.as_str();
        if is_kept(instead) || !written.insert(instead) {
            return Err(taken(path));
        }
        replacement.stored_name = Some(instead.to_string());
    }
    Ok(())
}

/// Refuses to write an entry named `name` when the reader refuses it, so it would
/// be in the zip and in no list. A move into the zip would then remove an original
/// nobody could get at anymore.
fn refuse_a_name_nobody_would_see(name: &str) -> Result<(), MutationError> {
    match sanitize_entry_name(name) {
        SanitizedName::Accepted(_) => Ok(()),
        SanitizedName::Quarantined(reason) => Err(MutationError::EntryNameRefused {
            name: name.to_string(),
            reason,
        }),
    }
}

/// General-purpose bit 6: PKWARE Strong Encryption.
const STRONG_ENCRYPTION_FLAG: u16 = 1 << 6;
/// General-purpose bit 13: the local header's values are masked (an encrypted
/// central directory).
const MASKED_HEADER_FLAG: u16 = 1 << 13;

/// Whether a raw copy keeps `file` decryptable with its password: always for
/// an unencrypted entry; for WinZip AES, whose framing (salt, verifier, MAC)
/// sits in the stored bytes and whose extra field the copy rewrites as read;
/// for ZipCrypto, whose 12-byte header is in the stored bytes and whose flags,
/// CRC, and DOS time the copy keeps (`zip` 9.5.1+), except under
/// bit 3 with a DOS time the `zip` crate couldn't parse: the password's check
/// byte is that time's, and the crate keeps no raw copy of it to write back.
/// PKWARE Strong Encryption and masked headers carry state the `zip` crate
/// doesn't model, so nothing vouches for a copy of those.
fn carries_its_encryption<R: Read>(file: &ZipFile<'_, R>) -> bool {
    use zip::read::HasZipMetadata as _;
    if !file.encrypted() {
        return true;
    }
    let flags = file.flags();
    if flags.as_u16() & (STRONG_ENCRYPTION_FLAG | MASKED_HEADER_FLAG) != 0 {
        return false;
    }
    let aes = file.get_metadata().aes_settings().is_some();
    aes || !flags.is_using_data_descriptor() || file.last_modified().is_some()
}

/// Every entry the edit leaves in the zip, in the order the writer writes them:
/// the archive-root `mimetype`, what's `kept` (a replacing file in its place),
/// the new folders, then the new files.
fn in_written_order<'a>(
    kept: Vec<Outcome<'a>>,
    changeset: &'a Changeset,
    replacements: &BTreeMap<String, Replacement>,
) -> Vec<Outcome<'a>> {
    let new = |path: &'a str, is_dir| Outcome {
        path: cleaned_entry_name(path),
        is_dir,
        standing: Standing::New,
    };
    let (leading, adds): (Vec<_>, Vec<_>) = changeset
        .adds
        .iter()
        .partition(|add| super::mutator::is_root_mimetype(add));
    let adds = adds
        .into_iter()
        .filter(|add| !replacements.contains_key(add.inner_path.trim_matches('/')));
    let leading = leading.into_iter().map(|add| new(&add.inner_path, false));
    leading
        .chain(kept)
        .chain(changeset.mkdirs.iter().map(|dir| new(dir, true)))
        .chain(adds.map(|add| new(&add.inner_path, false)))
        .collect()
}

/// Refuses an edit after which something would be in the zip and nowhere to be
/// seen, which is how a move into one once lost the files it "added": whatever
/// the edit writes has to show, whatever showed and stays has to show still, and
/// a new file never lands on one that's out of sight, which would then read as
/// its older version. The copy-into planner asks about most of these clashes
/// first, so this is the backstop for any route that didn't.
///
/// It walks `outcomes` the way the reader's tree fills up (`read/index.rs`): of a
/// file and a folder at one path the first wins, the last of two files. So of
/// `a/x`, a file `a`, and `a/y`, the list shows the folder with both, and takes
/// new items in it. With `a/x` gone, the file comes first, and `a/y`, which
/// nobody picked, would vanish from every list. What was out of sight may stay
/// there, so a zip that holds such an entry stays editable. Sidecars live in
/// their own tree and never count.
fn refuse_what_wouldnt_show(outcomes: &[Outcome<'_>]) -> Result<(), MutationError> {
    enum Holder<'a> {
        File(&'a Outcome<'a>),
        /// The folder, by the first entry that's in it, or is it.
        Folder(&'a Outcome<'a>),
    }
    let twice = |outcome: &Outcome<'_>| MutationError::DuplicateEntryName {
        name: Some(outcome.path.to_string()),
    };
    let under = |entry: &str, file: &str| MutationError::EntryUnderFile {
        entry: entry.to_string(),
        file: file.to_string(),
    };
    // Whether the edit may leave `outcome` out of sight behind `holder`.
    let may_hide = |outcome: &Outcome<'_>, holder: &Outcome<'_>| match outcome.standing {
        Standing::New | Standing::Replacing | Standing::Shows => false,
        Standing::Hidden => true,
        Standing::Unasked => !holder.standing.is_written(),
    };
    let mut at: HashMap<&str, Holder<'_>> = HashMap::new();
    'outcomes: for outcome in outcomes {
        let path = &*outcome.path;
        if apple_double::is_in_macosx_folder(path) {
            continue;
        }
        for (slash, _) in path.match_indices('/') {
            if let Holder::File(file) = at.entry(&path[..slash]).or_insert(Holder::Folder(outcome)) {
                if may_hide(outcome, file) {
                    continue 'outcomes;
                }
                return Err(under(path, &file.path));
            }
        }
        match at.get(path) {
            Some(Holder::Folder(first)) => {
                if !outcome.is_dir && !may_hide(outcome, first) {
                    return Err(match first.path.len() == path.len() {
                        true => twice(outcome),
                        false => under(&first.path, path),
                    });
                }
            }
            Some(Holder::File(file)) if outcome.is_dir => {
                if !may_hide(outcome, file) {
                    return Err(twice(outcome));
                }
            }
            Some(Holder::File(file)) => {
                // The later file shows, and the earlier one reads as its older version.
                if !may_hide(file, outcome) || outcome.standing == Standing::New {
                    return Err(twice(outcome));
                }
                at.insert(path, Holder::File(outcome));
            }
            None => {
                let holder = if outcome.is_dir { Holder::Folder } else { Holder::File };
                at.insert(path, holder(outcome));
            }
        }
    }
    Ok(())
}

/// Refuses an archive in which two entries share a name. The `zip` crate keeps
/// one entry per raw name (the later one's data, in the earlier one's slot),
/// and the rewrite copies through it, so the other copy would silently vanish.
/// The `zip` crate's own check (`has_duplicate_names`: its central-directory
/// record count beating its entry count) is exactly that fold, so the refusal
/// holds even when the reader can't parse the archive. `listed`, the reader's names,
/// only says which name, and is empty in that case.
pub(super) fn refuse_a_folded_duplicate(src: &ZipArchive<File>, listed: &[ZipListing]) -> Result<(), MutationError> {
    if !src.has_duplicate_names() {
        return Ok(());
    }
    let mut seen = HashSet::new();
    let name = listed
        .iter()
        .map(|entry| &entry.name)
        .find(|name| !seen.insert(*name))
        .cloned();
    Err(MutationError::DuplicateEntryName { name })
}

/// How many bytes sit before the zip data: everything ahead of the first local
/// header, or ahead of the central directory in an archive with no entries.
/// A self-extractor's stub lives there, and so does whatever else a tool
/// prepended; the rewrite keeps all of it.
fn leading_bytes_len(src: &ZipArchive<File>) -> u64 {
    (0..src.len())
        .filter_map(|index| src.by_index_data(index).ok().map(|entry| entry.header_start()))
        .min()
        .unwrap_or_else(|| src.central_directory_start())
}

//! Planning an edit: which original entries a [`Changeset`] keeps, and under
//! what name. Pure bookkeeping over the source archive's central directory; the
//! temp+rename write that follows lives in [`super::mutator`].

use cmdr_fs::log_private::LogPrivate;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;

use zip::ZipArchive;
use zip::read::ZipFile;

use super::changeset::{Changeset, MutationError};
use super::pick::{ByHeaderOffset, Fate, Listing, Picks, Seen, picks_anything, unreadable, with_parents};
use crate::apple_double;
use crate::read::{ZipListing, cleaned_entry_name, names_a_folder};

/// One original entry kept in the rewrite, with its post-edit name.
pub(super) struct RetainedEntry {
    /// The entry's index in the source `ZipArchive`.
    pub(super) index: usize,
    /// `None` keeps the stored name bytes as they are.
    pub(super) new_name: Option<String>,
    pub(super) compressed_size: u64,
}

/// A kept entry's post-edit path, cleaned as the reader cleans it, for
/// [`refuse_an_entry_under_a_file`].
struct KeptName {
    name: String,
    is_dir: bool,
    /// Whether the edit renamed it, which makes it an entry the edit writes.
    renamed: bool,
    /// Whether the list shows it, as it is before the edit.
    shows: bool,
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
    dropped: usize,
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
    archive_path: &Path,
    changeset: &Changeset,
) -> Result<RetainedPlan, MutationError> {
    let listing = Listing::read(archive_path, changeset);
    refuse_a_folded_duplicate(src, listing.as_ref().map_or(&[], |listing| &listing.entries))?;
    let listing = match listing {
        Ok(listing) => listing,
        // Without the tree there's no telling what a pick meant, so the edit
        // stops, the archive untouched. An edit that only adds picks nothing.
        Err(err) if picks_anything(changeset) => return Err(unreadable(err)),
        Err(err) => {
            log::warn!(target: "archive_mutator", "Couldn't read {}'s entry names the way the reader shows them, so the edit goes by the zip crate's: {err}", LogPrivate::path(archive_path));
            Listing::unread()
        }
    };
    let mut picks = Picks::find(&listing, changeset)?;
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
    let mut kept: Vec<KeptName> = Vec::with_capacity(src.len());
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
                    kept.push(KeptName {
                        name: path.to_string(),
                        is_dir: false,
                        renamed: false,
                        shows: true,
                    });
                }
                continue;
            }
            Fate::Stays => None,
            Fate::Renamed(new_name) => {
                plan.renamed_count += usize::from(!entry.is_sidecar);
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
        // A file that replaces a folder can meet one kept out of sight at its own path. The
        // person hears why not, ❌ never gets a file that hides the other one uncounted.
        if entry.left_out
            && !entry.refused
            && adds_a_file_at(changeset, &entry.cleaned)
            && !picks.picks_file_at(&entry.cleaned)
        {
            return Err(MutationError::DuplicateEntryName {
                name: Some(entry.cleaned.into_owned()),
            });
        }
        // A refused name has no place in the tree, so nothing the edit writes clashes with it.
        let refused = entry.refused;
        let kept_name = KeptName {
            name: match &new_name {
                Some(new_name) => cleaned_entry_name(new_name).into_owned(),
                None => entry.cleaned.into_owned(),
            },
            is_dir,
            renamed: new_name.is_some(),
            shows: entry.shown_at.is_some(),
        };
        if !refused {
            kept.push(kept_name);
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
    refuse_a_shadowed_item(&kept, changeset)?;
    refuse_an_entry_under_a_file(&kept, changeset)?;
    refuse_to_hide_what_shows(&kept)?;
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
/// DOES show is the caller's mistake, which the `zip` writer refuses.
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
    // A folder replacing a file can meet a folder entry that file hid.
    if let Some(dir) = changeset
        .mkdirs
        .iter()
        .map(|dir| dir.trim_matches('/'))
        .find(|dir| is_kept(&format!("{dir}/")))
    {
        return Err(taken(dir));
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

/// Whether `changeset` adds a file at `path`.
fn adds_a_file_at(changeset: &Changeset, path: &str) -> bool {
    changeset
        .adds
        .iter()
        .any(|add| add.inner_path.trim_matches('/') == path)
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

/// Refuses an edit whose new item a kept FILE at the same path would outrank in
/// the list: a folder, which gives way to a file, and the archive-root
/// `mimetype`, which goes first where the later of two files shows. That takes a
/// file with another hidden behind it (`dir/notes` and `dir\notes`), replaced.
fn refuse_a_shadowed_item(kept: &[KeptName], changeset: &Changeset) -> Result<(), MutationError> {
    let mimetype = changeset
        .adds
        .iter()
        .filter(|add| super::mutator::is_root_mimetype(add));
    let outranked: HashSet<&str> = mimetype
        .map(|add| &add.inner_path)
        .chain(&changeset.mkdirs)
        .map(|path| path.trim_matches('/'))
        .collect();
    if outranked.is_empty() {
        return Ok(());
    }
    match kept.iter().find(|kept| !kept.is_dir && outranked.contains(&*kept.name)) {
        Some(kept) => Err(MutationError::DuplicateEntryName {
            name: Some(kept.name.clone()),
        }),
        None => Ok(()),
    }
}

/// Refuses an edit that would write an entry under a FILE entry: an add or
/// mkdir under a file the archive keeps or adds, or a file added where kept
/// entries sit beneath its name. Kept entries beneath a REPLACED file don't
/// count against the file replacing it, which takes its place in the order: they
/// were under a file already, and stay exactly as hidden as they were
/// (`replaced_files`). ❗ They do count against a new file deeper in: it's written
/// behind them, so the folder they imply would win and the file show nowhere. Every reader drops
/// such an entry (a file can't be a folder too), so it would sit in the zip unseen and unextractable, which
/// is how a move once lost the files it "added". The planner above resolves
/// that clash with the user first; this is the backstop for any route that
/// didn't.
///
/// Only entries the edit WRITES (adds, mkdirs, and renamed kept entries) are
/// checked, so a zip that already holds such an entry stays editable, deletes
/// included. Sidecars live in their own tree and never count.
fn refuse_an_entry_under_a_file(kept: &[KeptName], changeset: &Changeset) -> Result<(), MutationError> {
    struct Name<'a> {
        name: &'a str,
        is_dir: bool,
        written: bool,
    }
    let kept = kept.iter().map(|k| Name {
        name: k.name.trim_end_matches('/'),
        is_dir: k.is_dir,
        written: k.renamed,
    });
    let mkdirs = changeset.mkdirs.iter().map(|dir| Name {
        name: dir.trim_matches('/'),
        is_dir: true,
        written: true,
    });
    let adds = changeset.adds.iter().map(|add| Name {
        name: add.inner_path.trim_matches('/'),
        is_dir: false,
        written: true,
    });
    let names: Vec<Name<'_>> = kept
        .chain(mkdirs)
        .chain(adds)
        .filter(|n| !n.name.is_empty() && !apple_double::is_in_macosx_folder(n.name))
        .collect();
    if !names.iter().any(|n| n.written) {
        return Ok(());
    }

    let files: HashSet<&str> = names.iter().filter(|n| !n.is_dir).map(|n| n.name).collect();
    let replaced_files: HashSet<&str> = changeset
        .replaced_files
        .iter()
        .map(|file| file.trim_matches('/'))
        .collect();
    // Each folder path any entry implies, with one entry beneath it.
    let mut beneath: HashMap<&str, &str> = HashMap::new();
    for n in &names {
        for (slash, _) in n.name.match_indices('/') {
            let folder = &n.name[..slash];
            if n.written || !replaced_files.contains(folder) {
                beneath.entry(folder).or_insert(n.name);
            }
        }
    }
    let refuse = |entry: &str, file: &str| MutationError::EntryUnderFile {
        entry: entry.to_string(),
        file: file.to_string(),
    };
    for n in names.iter().filter(|n| n.written) {
        if let Some((slash, _)) = n
            .name
            .match_indices('/')
            .find(|(slash, _)| files.contains(&n.name[..*slash]))
        {
            return Err(refuse(n.name, &n.name[..slash]));
        }
        if !n.is_dir
            && let Some(entry) = beneath.get(n.name)
        {
            return Err(refuse(entry, n.name));
        }
    }
    Ok(())
}

/// Refuses an edit that would hide an item the list shows, and that nobody picked.
/// Of a file and a folder at one path the first in the zip wins, so of `a/x`, a
/// file `a`, and `a/y`, the list shows the folder with both. With `a/x` gone, the
/// file comes first, and `a/y` would show nowhere.
fn refuse_to_hide_what_shows(kept: &[KeptName]) -> Result<(), MutationError> {
    let hidden_files = kept
        .iter()
        .filter(|kept| !kept.shows && !kept.is_dir && !apple_double::is_in_macosx_folder(&kept.name));
    let mut file_leads: HashMap<&str, Option<bool>> = hidden_files.map(|kept| (kept.name.as_str(), None)).collect();
    if file_leads.is_empty() {
        return Ok(());
    }
    for entry in kept {
        for path in with_parents(&entry.name) {
            let Some(leads) = file_leads.get_mut(path) else {
                continue;
            };
            let is_the_file = !entry.is_dir && path.len() == entry.name.len();
            if *leads.get_or_insert(is_the_file) && entry.shows && !is_the_file {
                return Err(MutationError::EntryUnderFile {
                    entry: entry.name.clone(),
                    file: path.to_string(),
                });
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

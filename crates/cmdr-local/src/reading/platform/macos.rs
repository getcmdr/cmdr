//! macOS: `getattrlistbulk` on APFS and HFS+ (`reading/bulk.rs`), `read_dir` elsewhere, the
//! added date wherever the folder is bulk-eligible, and `UF_HIDDEN`.

use std::collections::HashSet;
use std::fs::Metadata;
use std::io;
use std::path::Path;

use cmdr_fs::entry::FileEntry;
use cmdr_fs::file_identity::FileId;
use cmdr_fs::metadata::{ListedFlags, UserFlags};
use cmdr_fs::volume::UnicodeForms;

use super::super::{ListingDir, ListingTally, Pick, bulk};
use super::OsFields;

pub(crate) use super::unix::{app_spelling_of, located, lstat, mode_of, named_exactly, read_dir, stat, text_child};

/// The user flags a POSIX entry's `st_flags` carries (`UF_HIDDEN` is what `chflags hidden` sets).
/// Reads a field the `lstat` that produced `metadata` already fetched, so it costs no syscall.
fn user_flags_of(metadata: &Metadata) -> UserFlags {
    use std::os::macos::fs::MetadataExt as _;
    UserFlags::from_st_flags(metadata.st_flags())
}

pub(crate) fn os_fields(metadata: &Metadata) -> OsFields {
    let flags = user_flags_of(metadata);
    OsFields {
        // A file's alone: a folder can be where another volume is mounted, whose number says
        // nothing about this folder's (`withhold_unlisted_nodes`).
        node: metadata
            .is_file()
            .then(|| FileId::of(metadata))
            .flatten()
            .and_then(FileId::node_u64),
        ..super::unix::posix_fields(
            metadata,
            flags.contains(UserFlags::HIDDEN),
            ListedFlags::from_user(flags),
        )
    }
}

/// `entries` of a folder on `fs_type`, without the node numbers only a share's listing may name:
/// they're the server's own there, which is what tells a file listed under one Unicode form and
/// reported under the other from a look-alike. ❌ Not FAT, which numbers every empty file alike.
fn withhold_unlisted_nodes<'e>(fs_type: Option<&str>, entries: impl IntoIterator<Item = &'e mut FileEntry>) {
    if fs_type != Some("smbfs") {
        entries.into_iter().for_each(|entry| entry.node_id = None);
    }
}

/// macOS picks the lister (`bulk::read_entries`).
pub(crate) fn read_entries(
    dir: &ListingDir<'_>,
    dot_hidden: &HashSet<String>,
    tally: Option<&ListingTally>,
    pick: Pick,
) -> io::Result<Vec<FileEntry>> {
    let mut entries = bulk::read_entries(dir, dot_hidden, tally, pick)?;
    withhold_unlisted_nodes(crate::statfs::fs_type_of(dir.os()).as_deref(), &mut entries);
    Ok(entries)
}

pub(crate) fn finish_single_entry(path: &Path, mut entry: FileEntry) -> FileEntry {
    if bulk::parent_is_bulk_eligible(path) {
        return FileEntry {
            added_at: bulk::added_at_by_path(path),
            node_id: None,
            ..entry
        };
    }
    entry.added_at = None;
    if entry.node_id.is_some() {
        withhold_unlisted_nodes(crate::statfs::fs_type_of(path).as_deref(), [&mut entry]);
    }
    entry
}

pub(crate) fn added_is_supported(dir: &Path) -> bool {
    bulk::dir_is_bulk_eligible(dir)
}

pub(crate) fn unicode_forms_of(dir: &Path) -> UnicodeForms {
    crate::statfs::fs_type_of(dir).map_or(UnicodeForms::CantTell, |fs_type| forms_on(&fs_type))
}

/// What macOS's driver for `fs_type` (`f_fstypename`) does with two forms of one name.
///
/// Every answer was tried with 20 pairs, from `é` to Kirat Rai, by creating one form beside the
/// other (macOS 27.0, `O_EXCL` on disk images and on a Samba 4.23 share, 2026-12-23). Only APFS,
/// case-sensitive or not, refused all 20. The others refuse `é` but took other pairs as two files,
/// and an SMB server or a stick written elsewhere holds any pair.
fn forms_on(fs_type: &str) -> UnicodeForms {
    match fs_type {
        "apfs" => UnicodeForms::OneName,
        "smbfs" | "hfs" | "exfat" | "msdos" => UnicodeForms::FoundByEither,
        _ => UnicodeForms::CantTell,
    }
}

/// Everywhere but APFS, which keeps a name's spelling and holds one of two forms.
pub(crate) fn lists_names_respelled(dir: &Path) -> bool {
    unicode_forms_of(dir) != UnicodeForms::OneName
}

#[cfg(any(test, feature = "testing"))]
pub(crate) fn added_at_by_path(path: &Path) -> Option<u64> {
    bulk::added_at_by_path(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_apfs_is_trusted_to_hold_one_of_two_forms() {
        assert_eq!(forms_on("apfs"), UnicodeForms::OneName);
        for mounted in ["smbfs", "hfs", "exfat", "msdos"] {
            assert_eq!(forms_on(mounted), UnicodeForms::FoundByEither, "{mounted}");
        }
        for unknown in ["nfs", "webdav", "macfuse", "osxfuse", "afpfs", "ntfs", "APFS", ""] {
            assert_eq!(forms_on(unknown), UnicodeForms::CantTell, "{unknown}");
        }
    }

    #[test]
    fn only_a_shares_rows_name_their_nodes() {
        let named = |fs_type| {
            let mut row = FileEntry::test_row("a.txt", "/a.txt", false, false);
            row.node_id = Some(cmdr_fs::entry::ListedNode::InFolder(7));
            withhold_unlisted_nodes(fs_type, [&mut row]);
            row.node_id.is_some()
        };
        assert!(named(Some("smbfs")));
        for other in [
            Some("apfs"),
            Some("msdos"),
            Some("exfat"),
            Some("hfs"),
            Some("nfs"),
            None,
        ] {
            assert!(!named(other), "{other:?}");
        }
    }

    #[test]
    fn a_folder_answers_for_the_disk_it_is_on_and_a_missing_one_cant_tell() {
        let dir = cmdr_fs::testing::TestDir::new("unicode_forms_of");
        assert_eq!(
            unicode_forms_of(&dir),
            UnicodeForms::OneName,
            "a Mac's own disk is APFS"
        );
        assert_eq!(unicode_forms_of(&dir.join("gone")), UnicodeForms::CantTell);
    }
}

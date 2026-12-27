//! What a share's top folder looked like, so a share that comes back can be told from another one
//! under the same name (`smb_share_back.rs`).
//!
//! A Samba server's GUID is only its name, so two servers can answer alike. What they can't share
//! is the numbers their file systems gave the top folder and what's in it, and those outlast a
//! restart of the server. They also tell a share whose disk isn't mounted yet, which serves the
//! empty folder underneath.

use std::collections::HashMap;

use cmdr_fs::entry::ListedNode;
use cmdr_fs::volume::Volume;
use cmdr_fs::volume::host::same_place::PlaceLook;
use cmdr_smb::volume::SmbVolume;

/// Below this, a top folder's number says nothing: every file system gives its own root the same
/// low one (2 on ext4 and APFS, 5 on NTFS, 34 on ZFS, 128 on XFS, 256 on Btrfs, each Synology
/// share included).
const FIRST_TELLING_NUMBER: u64 = 1024;

/// A share's top folder: its own number, and the number behind each name in it. No `Debug`: the
/// names are the person's.
#[derive(Clone, Default)]
pub(super) struct TopFolder {
    own: Option<u64>,
    entries: HashMap<String, u64>,
}

/// How a top folder compares with an earlier look at it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Likeness {
    /// The same folder.
    Same,
    /// Nothing speaks against it, and nothing proves it: it was empty, and its own number is one
    /// that many file systems give.
    Unproven,
    /// Another folder, or a server that numbers nothing.
    Different,
}

impl TopFolder {
    /// Compares a later look, `now`, with this one. Names that came or went say nothing, since
    /// other people go on working in a share, and `now` may be the start of a long listing. A name
    /// that's there both times has to have its number still, most of the time: saving a file can
    /// give it a new one.
    pub(super) fn compare(&self, now: &Self) -> Likeness {
        if self.own.is_none() || self.own != now.own {
            return Likeness::Different;
        }
        if self.entries.is_empty() {
            let telling = self.own >= Some(FIRST_TELLING_NUMBER);
            return if telling { Likeness::Same } else { Likeness::Unproven };
        }
        let there_both_times = || {
            let numbers = |(name, number)| now.entries.get(name).map(|now| now == number);
            self.entries.iter().filter_map(numbers)
        };
        let kept = there_both_times().filter(|same| *same).count();
        if kept > 0 && kept * 2 >= there_both_times().count() {
            Likeness::Same
        } else {
            Likeness::Different
        }
    }

    /// Whether the folder's own number is known, which every comparison starts with.
    pub(super) fn is_whole(&self) -> bool {
        self.own.is_some()
    }

    /// The top folder of `share`, over the session it has. `None` when it won't list.
    pub(super) async fn of(share: &SmbVolume) -> Option<Self> {
        let rows = share.list_directory(share.root(), None).await.ok()?;
        let own = share.reached_node(share.root()).await;
        let number = |node| match node {
            ListedNode::InFolder(number) => Some(number),
            ListedNode::Whole(_) => None,
        };
        Some(Self {
            own: own.and_then(|node| node.node_u64()),
            entries: rows
                .into_iter()
                .filter_map(|row| Some((row.name.wire().into_owned(), row.node_id.and_then(number)?)))
                .collect(),
        })
    }

    /// The top folder as a session looked at it.
    pub(super) fn of_look(look: &PlaceLook) -> Self {
        Self {
            own: look.own,
            entries: look.entries.clone(),
        }
    }

    /// The top folder a listing starts with, as `cmdr_smb::try_open_share` answers it.
    pub(super) fn of_rows(rows: Vec<smb2::DirectoryEntry>) -> Self {
        let mut top = Self::default();
        for row in rows {
            let Some(number) = row.index_number else {
                continue;
            };
            match row.name.as_str() {
                "." => top.own = Some(number),
                ".." => {}
                _ => {
                    top.entries.insert(row.name, number);
                }
            }
        }
        top
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn top(own: u64, entries: &[(&str, u64)]) -> TopFolder {
        TopFolder {
            own: Some(own),
            entries: entries
                .iter()
                .map(|(name, number)| ((*name).to_string(), *number))
                .collect(),
        }
    }

    #[test]
    fn a_share_people_went_on_working_in_is_the_same() {
        let before = top(256, &[("docs", 257), ("gone", 258), ("saved.txt", 300)]);
        let now = top(256, &[("docs", 257), ("new", 301), ("saved.txt", 302)]);
        assert_eq!(before.compare(&now), Likeness::Same);
    }

    #[test]
    fn another_folder_is_different_however_much_is_named_alike() {
        let before = top(256, &[("docs", 257), ("photos", 258)]);
        // Another disk with the same folders on it: same names, other numbers.
        let other_disk = top(256, &[("docs", 900), ("photos", 901)]);
        assert_eq!(before.compare(&other_disk), Likeness::Different);
        // The disk isn't mounted yet: the empty folder underneath.
        assert_eq!(before.compare(&top(131_073, &[])), Likeness::Different);
        assert_eq!(before.compare(&top(256, &[])), Likeness::Different);
    }

    #[test]
    fn an_empty_folder_is_told_only_by_a_number_of_its_own() {
        assert_eq!(top(256, &[]).compare(&top(256, &[])), Likeness::Unproven);
        let ordinary = top(131_073, &[]);
        assert_eq!(ordinary.compare(&top(131_073, &[("new", 9)])), Likeness::Same);
        assert_eq!(ordinary.compare(&top(131_074, &[])), Likeness::Different);
    }

    #[test]
    fn a_server_that_numbers_nothing_proves_nothing() {
        let silent = TopFolder::default();
        assert_eq!(silent.compare(&silent), Likeness::Different);
    }
}

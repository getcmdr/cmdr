//! Telling the items of a folder's listing that no path reaches.
//!
//! A mounted share (or an exFAT or FAT stick) can list two items under ONE spelling, and every
//! lookup of it opens the same one of them. It can also list an item its own lookup finds nothing
//! for. A walk that turns rows into paths then reads, copies, or deletes the first item twice and
//! never the second. What the filesystems do: `DETAILS.md` § "Two Unicode forms of one name".
//!
//! Both are told from a listing alone, ❌ never from a `stat`, which answers for the item that
//! opens. An ASCII name has one spelling, so it's never asked about.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::Path;

/// The names of ONE folder's listing, as its rows go by. See the module docs.
// DEFAULT-OK: no row has gone by yet.
#[derive(Default)]
pub struct ListedOnce {
    seen: HashSet<OsString>,
}

impl ListedOnce {
    /// Whether an earlier row had this very spelling, so this row is an item no path reaches.
    /// Costs nothing for an ASCII name.
    pub fn repeats(&mut self, name: &OsStr) -> bool {
        !name.is_ascii() && !self.seen.insert(name.to_os_string())
    }

    /// [`Self::repeats`] for a volume's row, by its name's text.
    pub fn repeats_text(&mut self, name: &str) -> bool {
        self.repeats(OsStr::new(name)) // allowed-native-text: compared with other rows, never a path
    }
}

/// Whether the folder holding `path` lists its name, for a caller whose lookup of `path` just
/// found nothing: then the item is there and no path reaches it, where an item that vanished
/// isn't listed either. Reads the folder, so ask it only then. `false` for an ASCII name, and for
/// a folder that can't be read.
pub fn is_listed(path: &Path) -> bool {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name().filter(|name| !name.is_ascii())) else {
        return false;
    };
    crate::dir_read::read_dir(folder).is_ok_and(|entries| entries.flatten().any(|entry| entry.file_name_ref() == name))
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use crate::testing::{PlayedTwin, TestDir};

    const ROW: &str = "cafe\u{301}.txt";

    #[test]
    fn only_a_second_row_of_one_spelling_repeats() {
        let mut rows = ListedOnce::default();
        assert!(!rows.repeats(OsStr::new(ROW)));
        assert!(
            !rows.repeats(OsStr::new("caf\u{e9}.txt")),
            "the other form is its own row"
        );
        assert!(rows.repeats(OsStr::new(ROW)));
        assert!(!rows.repeats(OsStr::new("a.txt")) && !rows.repeats(OsStr::new("a.txt")));
    }

    #[test]
    fn an_item_nothing_opens_is_listed_and_one_that_vanished_is_not() {
        let dir = TestDir::new("listed-once");
        std::fs::write(dir.join("other"), b"x").expect("a file");
        assert!(!is_listed(&dir.join(ROW)), "nothing of that name");
        let _played = PlayedTwin::of(&dir, "other", ROW);
        assert!(std::fs::symlink_metadata(dir.join(ROW)).is_err(), "no lookup finds it");
        assert!(is_listed(&dir.join(ROW)));
    }
}

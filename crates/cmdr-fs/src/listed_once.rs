//! Telling the items of a folder's listing that no path reaches.
//!
//! A mounted share (or an exFAT or FAT stick) can list two items under ONE spelling, and every
//! lookup of it opens the same one of them. It can also list an item its own lookup finds nothing
//! for. A walk that turns rows into paths then reads, copies, or deletes the first item twice and
//! never the second. What the filesystems do: `DETAILS.md` § "Two Unicode forms of one name".
//!
//! Both are told from a listing alone, ❌ never from a `stat`, which answers for the item that
//! opens. An ASCII name has one spelling, so it's never asked about.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind};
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

/// Those of `repeated`, the names of `folder`'s rows that repeated an earlier one, that a second
/// listing repeats too. A file replaced while its folder is being read can show up twice, once
/// before and once after, and that's one item its first row already stands for. Costs a listing
/// when anything repeated, else nothing. A folder that doesn't answer leaves them all: ❌ never
/// drop a row over it without a word.
pub fn still_repeated(folder: &Path, repeated: Vec<OsString>) -> Vec<OsString> {
    if repeated.is_empty() {
        return repeated;
    }
    let Ok(entries) = crate::dir_read::read_dir(folder) else {
        return repeated;
    };
    let mut rows = ListedOnce::default();
    let mut extra: HashMap<OsString, usize> = HashMap::new();
    for entry in entries {
        match entry {
            Ok(entry) if rows.repeats(entry.file_name_ref()) => {
                *extra.entry(entry.file_name()).or_default() += 1;
            }
            Ok(_) => {}
            Err(_) => return repeated,
        }
    }
    let mut confirmed = repeated;
    confirmed.retain(|name| match extra.get_mut(name) {
        Some(left) if *left > 0 => {
            *left -= 1;
            true
        }
        _ => false,
    });
    confirmed
}

/// Whether `path`, which a lookup just didn't find, is an item no path reaches: its folder lists
/// the name, and a second lookup still finds nothing, so an item that vanished or came back in
/// between isn't one. Reads the folder, so ask it only after a miss. `Ok(false)` for an ASCII name,
/// and for a folder that's gone or may not be listed.
///
/// # Errors
///
/// Why the folder couldn't be read, or the second lookup answered nothing: ❌ never "it's gone" or
/// "it's out of reach" then.
pub fn out_of_reach(path: &Path) -> io::Result<bool> {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name().filter(|name| !name.is_ascii())) else {
        return Ok(false);
    };
    let nothing_to_read = |error: io::Error| match error.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::PermissionDenied => Ok(false),
        _ => Err(error),
    };
    let entries = match crate::dir_read::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => return nothing_to_read(error),
    };
    for entry in entries {
        match entry {
            Ok(entry) if entry.file_name_ref() == name => {
                // As its row names it: on Windows a plain path drops a name's last dot or space, and
                // such an item isn't out of reach, only out of the caller's.
                return match crate::dir_read::as_listed(path).symlink_metadata() {
                    Ok(_) => Ok(false),
                    Err(error) if error.kind() == ErrorKind::NotFound => Ok(true),
                    Err(error) => Err(error),
                };
            }
            Ok(_) => {}
            Err(error) => return nothing_to_read(error),
        }
    }
    Ok(false)
}

/// [`out_of_reach`] for a caller that stops on `refusal`, what its lookup of `path` answered,
/// unless the item is proven to be one. Any other refusal, and any doubt, is `false`: the refusal
/// stands.
pub fn is_out_of_reach(path: &Path, refusal: &io::Error) -> bool {
    refusal.kind() == ErrorKind::NotFound && matches!(out_of_reach(path), Ok(true))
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

    /// An app that saves by replacing its file can make one listing show it twice.
    #[test]
    fn a_row_one_listing_repeated_by_chance_is_no_second_item() {
        let dir = TestDir::new("listed-once-again");
        std::fs::write(dir.join(ROW), b"x").expect("a file");
        std::fs::write(dir.join("other"), b"x").expect("a file");
        assert!(still_repeated(&dir, vec![ROW.into()]).is_empty(), "one file");
        let _played = PlayedTwin::of(&dir, "other", ROW);
        assert_eq!(still_repeated(&dir, vec![ROW.into(), ROW.into()]), [ROW], "two of them");
        let gone = dir.join("gone");
        assert_eq!(still_repeated(&gone, vec![ROW.into()]), [ROW], "nothing says otherwise");
    }

    #[test]
    fn an_item_nothing_opens_is_listed_and_one_that_vanished_is_not() {
        let dir = TestDir::new("listed-once");
        std::fs::write(dir.join("other"), b"x").expect("a file");
        let gone = ErrorKind::NotFound.into();
        assert!(!is_out_of_reach(&dir.join(ROW), &gone), "nothing of that name");
        let _played = PlayedTwin::of(&dir, "other", ROW);
        assert!(std::fs::symlink_metadata(dir.join(ROW)).is_err(), "no lookup finds it");
        assert!(is_out_of_reach(&dir.join(ROW), &gone));
        let refused = ErrorKind::PermissionDenied.into();
        assert!(!is_out_of_reach(&dir.join(ROW), &refused), "a refusal proves nothing");
    }

    /// An app that saves by replacing its file takes the name away for a moment.
    #[test]
    fn an_item_that_came_back_is_in_reach() {
        let dir = TestDir::new("listed-once-back");
        std::fs::write(dir.join(ROW), b"x").expect("a file");
        assert!(!is_out_of_reach(&dir.join(ROW), &ErrorKind::NotFound.into()));
    }

    /// Win32 drops a name's last dot off a plain path, so its lookup finds nothing, and the item is
    /// one the caller has to stop at (#1842), ❌ not a look-alike.
    #[cfg(windows)]
    #[test]
    fn a_name_ending_in_a_dot_is_in_reach() {
        let dir = TestDir::new("listed-once-dot");
        let verbatim = std::fs::canonicalize(&*dir).expect("the verbatim form");
        std::fs::write(verbatim.join("caf\u{e9}."), b"x").expect("a file");
        let refusal = std::fs::symlink_metadata(dir.join("caf\u{e9}.")).expect_err("the plain path misses it");
        assert!(!is_out_of_reach(&dir.join("caf\u{e9}."), &refusal));
        std::fs::remove_file(verbatim.join("caf\u{e9}.")).expect("clean up");
    }

    #[test]
    fn a_folder_that_left_with_its_item_holds_nothing_out_of_reach() {
        let dir = TestDir::new("listed-once-left");
        assert!(matches!(out_of_reach(&dir.join("gone").join(ROW)), Ok(false)));
    }

    /// A folder that didn't answer says nothing either way.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_could_not_be_read_answers_nothing() {
        let dir = TestDir::new("listed-once-unread");
        assert!(out_of_reach(&dir.join("x".repeat(300)).join(ROW)).is_err());
    }
}

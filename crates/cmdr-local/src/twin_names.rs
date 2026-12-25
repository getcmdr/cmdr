//! The files a path can't be trusted to reach, because their folder lists a look-alike.
//!
//! macOS spells the names of a mounted share, an exFAT stick, or a FAT one its own way, both
//! listing and looking up. A server holding `café` composed and decomposed is listed as two rows
//! with ONE path, and that path opens the composed file whichever row it came from: a delete of
//! the other row took the wrong file (#2229). And a folder holding only the decomposed one lists
//! a row whose lookup finds nothing, so writing `café` there looks free and adds a second one.
//!
//! Neither shows in a `stat`. The folder's own listing tells: one spelling listed twice is two
//! files, and only a listing reads that. So it costs one name-only read per folder, and only for a
//! name that isn't ASCII on a filesystem that isn't APFS. The evidence, per filesystem:
//! `crates/cmdr-fs/DETAILS.md` § "Two Unicode forms of one name".

use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use cmdr_fs::name_fold::{composed, differ_only_in_form};

/// The names one folder lists, and the questions an operation asks of them (this file's header).
#[derive(Debug)]
pub struct TwinNames(ListedNames);

impl TwinNames {
    /// The first of `paths` whose folder lists two files under its one spelling: [`Self::ambiguous`]
    /// for a caller that stops at one.
    ///
    /// # Errors
    ///
    /// As [`Self::ambiguous`].
    pub fn first_ambiguous(paths: &[PathBuf]) -> Result<Option<&Path>, (PathBuf, io::Error)> {
        Self::ambiguous(paths).map(|shared| shared.into_iter().next())
    }

    /// Those of `paths` whose folder lists two files under their one spelling, so which of the two
    /// the path reaches is the driver's pick and ❌ never the row's.
    ///
    /// A folder that isn't there, or that may not be listed, answers nothing: the operation meets it
    /// with its own words. Blocking (a `statfs` and a listing per folder that needs one).
    ///
    /// # Errors
    ///
    /// The folder that couldn't be read, and why. ❗ The caller refuses on it: nothing then says which
    /// file a path means.
    pub fn ambiguous(paths: &[PathBuf]) -> Result<Vec<&Path>, (PathBuf, io::Error)> {
        let mut by_folder: HashMap<&Path, Vec<(&Path, &str)>> = HashMap::new();
        for path in paths {
            if let (Some(folder), Some(name)) = (path.parent(), path.file_name().and_then(|name| name.to_str()))
                && !name.is_ascii()
            {
                by_folder.entry(folder).or_default().push((path, name));
            }
        }
        let mut shared = Vec::new();
        for (folder, asked) in by_folder {
            let Some(listed) = names_listed_in(folder).map_err(|error| (folder.to_path_buf(), error))? else {
                continue;
            };
            shared.extend(
                asked
                    .into_iter()
                    .filter(|(_, name)| listed.is_ambiguous(name))
                    .map(|(path, _)| path),
            );
        }
        Ok(shared)
    }

    /// The first of `names` that `dir` holds a look-alike of while a lookup of the name finds nothing:
    /// writing it adds a second, identical-looking entry, and no overwrite can reach the first.
    /// `leaving` is what a rename moves away, which is no look-alike of its own new name.
    ///
    /// Blocking, and answers nothing for a missing or unlistable `dir`, as [`Self::ambiguous`].
    ///
    /// # Errors
    ///
    /// Why `dir` couldn't be read, or a name in it looked up.
    pub fn first_out_of_reach<'n>(dir: &Path, names: &[&'n str], leaving: &[PathBuf]) -> io::Result<Option<&'n str>> {
        if names.iter().all(|name| name.is_ascii()) {
            return Ok(None);
        }
        let Some(mut listed) = names_listed_in(dir)? else {
            return Ok(None);
        };
        for path in leaving.iter().filter(|path| path.parent() == Some(dir)) {
            if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
                listed.forget_one(name);
            }
        }
        for name in names.iter().filter(|name| !name.is_ascii()) {
            if !listed.holds_look_alike(name) {
                continue;
            }
            match cmdr_fs::disk::symlink_metadata(dir.join(name)) {
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Some(name)),
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    }
}

impl TwinNames {
    /// The names `dir` lists, for a caller with many names to ask about; `None` where a listing
    /// can't mislead, or there's nothing to read. Blocking, as [`Self::ambiguous`].
    ///
    /// # Errors
    ///
    /// Why `dir` couldn't be read.
    pub fn listed_in(dir: &Path) -> io::Result<Option<Self>> {
        Ok(names_listed_in(dir)?.map(Self))
    }

    /// Whether the folder lists an item whose name looks like `name`. For a caller whose lookup of
    /// `name` found nothing: that item is then one no path reaches.
    pub fn holds_look_alike(&self, name: &str) -> bool {
        self.0.holds_look_alike(name)
    }
}

/// `dir`'s names, or `None` where they can't mislead (APFS, and every folder on Linux and Windows,
/// which list a name's own bytes) or there's nothing to read.
fn names_listed_in(dir: &Path) -> io::Result<Option<ListedNames>> {
    #[cfg(any(test, feature = "testing"))]
    if let Some(names) = cmdr_fs::testing::pretend_names_in(dir) {
        let mut listed = ListedNames::default();
        names.iter().for_each(|name| listed.add(name));
        return Ok(Some(listed));
    }
    #[cfg(any(test, feature = "testing"))]
    let played = cmdr_fs::testing::plays_twins_in(dir);
    #[cfg(not(any(test, feature = "testing")))]
    let played = false;
    if !played && !crate::reading::lists_names_respelled(dir) {
        return Ok(None);
    }
    let unread = |error: io::Error| match error.kind() {
        ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::PermissionDenied => Ok(None),
        _ => Err(error),
    };
    let entries = match cmdr_fs::dir_read::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => return unread(error),
    };
    let mut listed = ListedNames::default();
    for entry in entries {
        match entry {
            Ok(entry) => {
                if let Some(name) = entry.file_name_ref().to_str() {
                    listed.add(name);
                }
            }
            Err(error) => return unread(error),
        }
    }
    Ok(Some(listed))
}

/// The non-ASCII names a folder lists, by composed form, each spelling with how often it's listed.
// DEFAULT-OK: empty is where the tally starts, before any name was read.
#[derive(Debug, Default)]
struct ListedNames {
    by_form: HashMap<String, Vec<(String, usize)>>,
}

impl ListedNames {
    fn add(&mut self, name: &str) {
        // An ASCII spelling can only be a look-alike of three rare signs, which every driver lists
        // under their own name and finds by it (the Kelvin sign beside `K`).
        if name.is_ascii() {
            return;
        }
        let spellings = self.by_form.entry(composed(name).into_owned()).or_default();
        match spellings.iter_mut().find(|(spelling, _)| spelling == name) {
            Some((_, count)) => *count += 1,
            None => spellings.push((name.to_string(), 1)),
        }
    }

    fn forget_one(&mut self, name: &str) {
        if let Some(spellings) = self.by_form.get_mut(composed(name).as_ref()) {
            // By its own spelling, else the one entry it can only be.
            let at =
                (spellings.iter().position(|(spelling, _)| spelling == name)).or((spellings.len() == 1).then_some(0));
            if let Some(at) = at {
                spellings[at].1 -= 1;
                spellings.retain(|(_, count)| *count > 0);
            }
        }
    }

    /// Whether `name` is listed for two files. Asked in another spelling than any listed (a copy's
    /// composed report), it's whichever of its look-alikes are.
    fn is_ambiguous(&self, name: &str) -> bool {
        let Some(spellings) = self.by_form.get(composed(name).as_ref()) else {
            return false;
        };
        match spellings.iter().find(|(spelling, _)| spelling == name) {
            Some((_, count)) => *count > 1,
            None => spellings.iter().any(|(_, count)| *count > 1),
        }
    }

    /// [`TwinNames::holds_look_alike`].
    fn holds_look_alike(&self, name: &str) -> bool {
        self.by_form.get(composed(name).as_ref()).is_some_and(|spellings| {
            // Listed in the very spelling asked, a name can still open nothing: macOS composes
            // every lookup, so a file a server holds decomposed is out of its reach.
            spellings
                .iter()
                .any(|(spelling, _)| spelling == name || differ_only_in_form(spelling, name))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NFC: &str = "caf\u{e9}.txt";
    const NFD: &str = "cafe\u{301}.txt";

    fn listed(names: &[&str]) -> ListedNames {
        let mut listed = ListedNames::default();
        names.iter().for_each(|name| listed.add(name));
        listed
    }

    #[test]
    fn a_spelling_listed_twice_is_two_files_however_it_is_asked() {
        let twins = listed(&["a.txt", NFD, NFD]);
        assert!(twins.is_ambiguous(NFD), "the rows' own spelling");
        assert!(twins.is_ambiguous(NFC), "a copy's report");
        assert!(!twins.is_ambiguous("a.txt"));
        assert!(!listed(&[NFD]).is_ambiguous(NFC), "one file, asked the other way");
    }

    #[test]
    fn look_alikes_listed_apart_each_reach_their_own_file() {
        // The mount lists the ohm sign and the Greek omega as themselves, and finds each.
        let apart = listed(&["\u{3a9}.txt", "\u{2126}.txt"]);
        assert!(!apart.is_ambiguous("\u{3a9}.txt") && !apart.is_ambiguous("\u{2126}.txt"));
        assert!(apart.holds_look_alike("\u{2126}.txt"));
    }

    #[test]
    fn a_rename_that_respells_its_own_name_meets_no_look_alike() {
        let mut one = listed(&[NFD]);
        assert!(one.holds_look_alike(NFC) && one.holds_look_alike(NFD));
        one.forget_one(NFC);
        assert!(!one.holds_look_alike(NFC));

        let mut twins = listed(&[NFD, NFD]);
        twins.forget_one(NFD);
        assert!(twins.holds_look_alike(NFC), "the other file is still there");
    }

    #[test]
    fn a_folder_on_this_disk_never_gets_in_the_way() {
        let dir = cmdr_fs::testing::TestDir::new("twin_names");
        std::fs::write(dir.join(NFD), b"x").expect("a file");
        let paths = [dir.join(NFD), dir.join("gone").join(NFC)];
        assert!(matches!(TwinNames::first_ambiguous(&paths), Ok(None)));
        assert!(matches!(TwinNames::first_out_of_reach(&dir, &[NFC], &[]), Ok(None)));
    }
}

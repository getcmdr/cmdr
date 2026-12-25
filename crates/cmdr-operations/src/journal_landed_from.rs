//! Which original each file of a copied or moved folder came from, for the history's rows.
//!
//! Nearly every file lands where its original's path says: the same tail under the
//! destination's folder as under the source's ([`TransferRoots::rebased`]). Those need no note,
//! so a million of them cost no second list of paths. One that landed under another name (a
//! kept-both `a (1).txt` beside a taken name, or anything inside a folder that did) is noted
//! here, or its row would name an original that never existed, and an undo would look for that
//! one (a copy's) or bring the file home under that name (a move's).

use std::collections::HashMap;

use cmdr_fs::app_path::{AppPath, AppPathBuf, Namer, PathArithmetic};

/// The two ends of one top-level source's transfer: every row under them is placed against these.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TransferRoots<'a> {
    pub(crate) source: &'a AppPath,
    pub(crate) source_namer: Namer,
    /// Where the source itself landed.
    pub(crate) dest: &'a AppPath,
}

impl TransferRoots<'_> {
    /// Whether anything can be placed under them typed: only between canonical roots. A
    /// volume-relative one (a share suite's `cmdr-test-…/tree`) or another row-spelled value has
    /// no typed place, so its rows go by text.
    fn are_typed(&self) -> bool {
        self.source.is_canonical() && self.dest.is_canonical()
    }

    /// The place under the source that `landed` has under the destination, by whole app names: a
    /// POSIX server's `a\b` stays one name on Windows, where `std::path` split it. `None` outside
    /// the roots, or when they aren't typed.
    fn rebased(&self, landed: &AppPath) -> Option<AppPathBuf> {
        let tail = self.are_typed().then(|| landed.strip_prefix(self.dest)).flatten()?;
        // A selected link is its own one leaf, with nothing to join.
        if tail.is_empty() {
            return Some(self.source.to_owned());
        }
        self.source.join_relative(&tail.respelled_for(self.source_namer)).ok()
    }
}

/// The landed files whose place doesn't tell where they came from, by where they landed.
// DEFAULT-OK: nothing noted is a source whose files all landed at their own places.
#[derive(Debug, Default)]
pub(crate) struct LandedFrom(HashMap<AppPathBuf, AppPathBuf>);

impl LandedFrom {
    /// Notes that `original` landed at `landed`, if that place doesn't say so by itself.
    pub(crate) fn note(&mut self, roots: TransferRoots<'_>, landed: &AppPath, original: &AppPath) {
        if roots.are_typed() && roots.rebased(landed).as_deref() != Some(original) {
            self.0.insert(landed.to_owned(), original.to_owned());
        }
    }

    /// The original that landed at `landed`; `None` where no typed place answers
    /// ([`TransferRoots`]).
    pub(crate) fn original_of(&self, roots: TransferRoots<'_>, landed: &AppPath) -> Option<AppPathBuf> {
        self.0.get(landed).cloned().or_else(|| roots.rebased(landed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::app_path_buf;

    /// Only a landing its place doesn't explain costs a note.
    #[test]
    fn a_file_that_landed_at_its_own_place_is_not_noted() {
        let (source, dest) = (app_path_buf("/src/d"), app_path_buf("/out/d (1)"));
        let roots = TransferRoots {
            source: &source,
            source_namer: Namer::Bytes,
            dest: &dest,
        };
        let mut from = LandedFrom::default();

        from.note(
            roots,
            &app_path_buf("/out/d (1)/sub/a.txt"),
            &app_path_buf("/src/d/sub/a.txt"),
        );
        assert_eq!(from.0.len(), 0);
        from.note(
            roots,
            &app_path_buf("/out/d (1)/a (1).txt"),
            &app_path_buf("/src/d/a.txt"),
        );
        assert_eq!(from.0.len(), 1);

        for (landed, original) in [
            ("/out/d (1)/sub/a.txt", "/src/d/sub/a.txt"),
            ("/out/d (1)/a (1).txt", "/src/d/a.txt"),
            ("/out/d (1)", "/src/d"),
        ] {
            assert_eq!(
                from.original_of(roots, &app_path_buf(landed)),
                Some(app_path_buf(original)),
                "{landed}"
            );
        }
        assert_eq!(from.original_of(roots, &app_path_buf("/elsewhere/a.txt")), None);
    }
}

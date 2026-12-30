//! Which places of a pending cut their files left since the cut, by Cmdr's own hand: an F6, an F8, a
//! rename, a Retry. ❗ Whatever has such a name now is somebody else's file, so the cut's next paste
//! leaves it out.
//!
//! Pure, over app path text. Places compare composed (NFC), as in `cut_paste.rs`.

use std::collections::{HashMap, HashSet};

use cmdr_fs::name_fold::composed;
use cmdr_operation_log::types::OperationId;

/// The places a cut names, and the ones that were emptied.
#[derive(Debug, Default)]
pub(super) struct LeftPlaces {
    /// Every place the cut names, and the folders above them: a folder that goes takes its files
    /// along. Other places are nothing to the cut, and every operation of the app reports here.
    watched: HashSet<String>,
    /// The places that were emptied, with the operation that can still put them back, or `None` once
    /// nothing can.
    left: HashMap<String, Option<OperationId>>,
}

/// `place` and every folder above it, as text.
fn with_folders(place: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(place), |at| {
        at.rsplit_once('/')
            .map(|(above, _)| above)
            .filter(|above| !above.is_empty())
    })
}

impl LeftPlaces {
    /// Watches `places`, none of them emptied yet.
    pub(super) fn watching<'a>(places: impl IntoIterator<Item = &'a str>) -> Self {
        let mut watched = HashSet::new();
        for place in places {
            for at in with_folders(&composed(place)) {
                // The folders above a place already watched are watched too.
                if !watched.insert(at.to_string()) {
                    break;
                }
            }
        }
        Self {
            watched,
            left: HashMap::new(),
        }
    }

    /// What was at `place` left it, through `operation_id` when that can still put it back.
    /// Whether that's a place of the cut, or a folder above one.
    pub(super) fn note(&mut self, place: &str, operation_id: Option<&OperationId>) -> bool {
        let place = composed(place);
        let watched = self.watched.contains(&*place);
        if watched {
            // ❗ The first one stays: a later one took a newcomer, and putting that back changes nothing.
            self.left
                .entry(place.into_owned())
                .or_insert_with(|| operation_id.cloned());
        }
        watched
    }

    /// The operation put everything back where it was.
    pub(super) fn put_back(&mut self, operation_id: &OperationId) {
        self.left.retain(|_, by| by.as_ref() != Some(operation_id));
    }

    /// The operation is over, and what it took stays gone. Whether it took anything of the cut.
    pub(super) fn settle(&mut self, operation_id: &OperationId) -> bool {
        let mut took = false;
        for by in self.left.values_mut() {
            if by.as_ref() == Some(operation_id) {
                *by = None;
                took = true;
            }
        }
        took
    }

    /// Whether what the cut meant at `place` left it, alone or with a folder above.
    pub(super) fn has_left(&self, place: &str) -> bool {
        !self.left.is_empty() && with_folders(&composed(place)).any(|at| self.left.contains_key(at))
    }

    /// [`Self::has_left`], by an operation that's over.
    pub(super) fn has_left_for_good(&self, place: &str) -> bool {
        !self.left.is_empty() && with_folders(&composed(place)).any(|at| matches!(self.left.get(at), Some(None)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op(id: &str) -> OperationId {
        OperationId::from_wire(id)
    }

    #[test]
    fn a_place_or_a_folder_above_it_takes_the_file_off() {
        let mut places = LeftPlaces::watching(["/a/b/x", "/a/b/y", "sftp://h/z"]);
        places.note("/a/b/x", None);
        places.note("/elsewhere/y", None);
        assert!(places.has_left("/a/b/x"));
        assert!(!places.has_left("/a/b/y") && !places.has_left("sftp://h/z"));

        places.note("/a", None);
        assert!(places.has_left("/a/b/y"), "its folder went");
        assert!(!places.has_left("sftp://h/z"));
    }

    /// What goes from inside a cut folder leaves the folder where it is.
    #[test]
    fn a_file_inside_a_cut_folder_changes_nothing() {
        let mut places = LeftPlaces::watching(["/a/folder"]);
        places.note("/a/folder/inside", None);
        assert!(!places.has_left("/a/folder"));
    }

    #[test]
    fn either_unicode_form_names_the_place() {
        let mut places = LeftPlaces::watching(["/a/Cafe\u{301}"]);
        places.note("/a/Caf\u{e9}", None);
        assert!(places.has_left("/a/Cafe\u{301}"));
    }

    #[test]
    fn an_operation_puts_back_only_its_own_and_only_until_it_is_over() {
        let mut places = LeftPlaces::watching(["/a/x", "/a/y"]);
        places.note("/a/x", Some(&op("one")));
        places.note("/a/y", Some(&op("two")));
        assert!(!places.has_left_for_good("/a/x"));
        places.put_back(&op("one"));
        assert!(!places.has_left("/a/x") && places.has_left("/a/y"));

        assert!(places.settle(&op("two")));
        assert!(!places.settle(&op("two")), "told once");
        places.put_back(&op("two"));
        assert!(places.has_left_for_good("/a/y"));
    }

    /// The second operation moved a newcomer, and its rollback puts the newcomer back.
    #[test]
    fn a_newcomer_put_back_stays_off_the_cut() {
        let mut places = LeftPlaces::watching(["/a/x"]);
        places.note("/a/x", Some(&op("one")));
        places.settle(&op("one"));
        places.note("/a/x", Some(&op("two")));
        places.put_back(&op("two"));
        assert!(places.has_left("/a/x"));
    }
}

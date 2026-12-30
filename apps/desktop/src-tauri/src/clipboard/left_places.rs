//! Which places of a pending cut their files left since the cut, by Cmdr's own hand: an F6, an F8, a
//! rename, a Retry. ❗ Whatever has such a name now is somebody else's file, so the cut's next paste
//! leaves it out.
//!
//! Pure, over app path text. Places compare composed (NFC), as in `cut_paste.rs`; this computer's also
//! in either case where its disks do, since a typed folder keeps the case it was typed in.

use std::collections::{HashMap, HashSet};

use cmdr_fs::name_fold::{composed, normalize_for_comparison};
use cmdr_operation_log::types::OperationId;

/// The places a cut names, and the ones that were emptied.
#[derive(Debug)]
pub(super) struct LeftPlaces {
    /// Whether the places are this computer's own. A server's names are their exact text.
    local: bool,
    /// Every place the cut names, and the folders above them: a folder that goes takes its files
    /// along. Other places are nothing to the cut, and every operation of the app reports here.
    watched: HashSet<String>,
    /// The places that were emptied, with every running operation that did it and can still put its
    /// file back.
    left: HashMap<String, HashSet<OperationId>>,
    /// The ones nothing can put back.
    left_for_good: HashSet<String>,
}

/// `place` and every folder above it, as text.
fn with_folders(place: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(place), |at| {
        at.rsplit_once('/')
            .map(|(above, _)| above)
            .filter(|above| !above.is_empty())
    })
}

/// `place` as places compare.
fn key(place: &str, local: bool) -> String {
    let composed = composed(place);
    if local {
        normalize_for_comparison(&composed)
    } else {
        composed.into_owned()
    }
}

impl LeftPlaces {
    /// Watches `places` of this computer, none of them emptied yet.
    pub(super) fn watching_local<'a>(places: impl IntoIterator<Item = &'a str>) -> Self {
        Self::watching(places, true)
    }

    /// Watches `places` on a server or a phone.
    pub(super) fn watching_remote<'a>(places: impl IntoIterator<Item = &'a str>) -> Self {
        Self::watching(places, false)
    }

    fn watching<'a>(places: impl IntoIterator<Item = &'a str>, local: bool) -> Self {
        let mut watched = HashSet::new();
        for place in places {
            for at in with_folders(&key(place, local)) {
                // The folders above a place already watched are watched too.
                if !watched.insert(at.to_string()) {
                    break;
                }
            }
        }
        Self {
            local,
            watched,
            left: HashMap::new(),
            left_for_good: HashSet::new(),
        }
    }

    /// What was at `place` left it, through `operation_id` when that can still put it back.
    /// Whether that's a place of the cut, or a folder above one.
    pub(super) fn note(&mut self, place: &str, operation_id: Option<&OperationId>) -> bool {
        let place = key(place, self.local);
        let watched = self.watched.contains(&place);
        if watched {
            // ❗ Each one counts: two can empty one place, the second a newcomer's or what the first had
            // just put back. The place is the cut's again only once none of them is left.
            match operation_id {
                Some(by) => {
                    self.left.entry(place).or_default().insert(by.clone());
                }
                None => {
                    self.left_for_good.insert(place);
                }
            }
        }
        watched
    }

    /// The operation put everything back where it was.
    pub(super) fn put_back(&mut self, operation_id: &OperationId) {
        self.left.retain(|_, by| {
            by.remove(operation_id);
            !by.is_empty()
        });
    }

    /// The operation is over, and what it took stays gone. Whether it took anything of the cut.
    pub(super) fn settle(&mut self, operation_id: &OperationId) -> bool {
        let taken: Vec<String> = self
            .left
            .iter()
            .filter(|(_, by)| by.contains(operation_id))
            .map(|(place, _)| place.clone())
            .collect();
        for place in &taken {
            self.left.remove(place);
        }
        let took = !taken.is_empty();
        self.left_for_good.extend(taken);
        took
    }

    /// Whether what the cut meant at `place` left it, alone or with a folder above.
    pub(super) fn has_left(&self, place: &str) -> bool {
        (!self.left.is_empty() || !self.left_for_good.is_empty())
            && with_folders(&key(place, self.local))
                .any(|at| self.left.contains_key(at) || self.left_for_good.contains(at))
    }

    /// [`Self::has_left`], by an operation that's over.
    pub(super) fn has_left_for_good(&self, place: &str) -> bool {
        !self.left_for_good.is_empty()
            && with_folders(&key(place, self.local)).any(|at| self.left_for_good.contains(at))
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
        let mut places = LeftPlaces::watching_local(["/a/b/x", "/a/b/y", "sftp://h/z"]);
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
        let mut places = LeftPlaces::watching_local(["/a/folder"]);
        places.note("/a/folder/inside", None);
        assert!(!places.has_left("/a/folder"));
    }

    #[test]
    fn either_unicode_form_names_the_place() {
        let mut places = LeftPlaces::watching_local(["/a/Cafe\u{301}"]);
        places.note("/a/Caf\u{e9}", None);
        assert!(places.has_left("/a/Cafe\u{301}"));
    }

    /// A folder opened by its typed name keeps that case, so F6 there names the cut file another way.
    /// A server can hold both spellings as two files.
    #[test]
    fn case_tells_places_apart_only_where_it_does_on_disk() {
        let mut local = LeftPlaces::watching_local(["/Users/me/Docs/x"]);
        local.note("/users/me/docs/x", None);
        assert_eq!(local.has_left("/Users/me/Docs/x"), !cfg!(target_os = "linux"));

        let mut server = LeftPlaces::watching_remote(["sftp://h/x"]);
        server.note("sftp://h/X", None);
        assert!(!server.has_left("sftp://h/x"));
    }

    /// The first operation's rollback has put the file back and still runs when the second takes it.
    #[test]
    fn a_file_put_back_and_taken_again_is_off_the_cut() {
        for second_ends_first in [true, false] {
            let mut places = LeftPlaces::watching_local(["/a/x"]);
            places.note("/a/x", Some(&op("one")));
            places.note("/a/x", Some(&op("two")));
            if second_ends_first {
                places.settle(&op("two"));
            }
            places.put_back(&op("one"));
            assert!(places.has_left("/a/x"), "second_ends_first: {second_ends_first}");
        }
    }

    #[test]
    fn an_operation_puts_back_only_its_own_and_only_until_it_is_over() {
        let mut places = LeftPlaces::watching_local(["/a/x", "/a/y"]);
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
        let mut places = LeftPlaces::watching_local(["/a/x"]);
        places.note("/a/x", Some(&op("one")));
        places.settle(&op("one"));
        places.note("/a/x", Some(&op("two")));
        places.put_back(&op("two"));
        assert!(places.has_left("/a/x"));
    }
}

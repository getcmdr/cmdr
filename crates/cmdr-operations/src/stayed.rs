//! What a copy or move that carried on past failures left behind, as a Retry of just that needs it: each
//! item, and the place it was headed for.
//!
//! ❗ All of them, the ones the list has no room for too: a Retry that knows of fewer would end as done
//! with files missing. Where nobody knows the place of one, the job offers no Retry
//! ([`Stayed::Unknown`]). `DETAILS.md` § "Retry of what stayed".

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic as _};

use super::placed_entries::PlacedEntries;
use super::types::Headed;

// DEFAULT-OK: nothing stayed yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum Stayed {
    #[default]
    Nothing,
    Items(Vec<Headed>),
    /// Nobody knows where one was headed.
    Unknown,
}

/// What a job left behind, for its Retry.
#[derive(Debug, Clone)]
pub(crate) struct WhatStayed {
    /// The folder the job put everything in, spelled as the items' places are.
    pub(crate) lands_in: AppPathBuf,
    pub(crate) items: Stayed,
    /// What it did land. ❗ No Retry of it may replace any of that.
    pub(crate) landed: Arc<PlacedEntries>,
    /// Whether that's sure to be whole (`brought_before.rs::landed_whole`).
    pub(crate) landed_whole: bool,
}

impl Stayed {
    pub(crate) fn add(&mut self, headed: Option<Headed>) {
        match (&mut *self, headed) {
            (Self::Nothing, Some(headed)) => *self = Self::Items(vec![headed]),
            (Self::Items(items), Some(headed)) => items.push(headed),
            _ => *self = Self::Unknown,
        }
    }

    /// Takes back what's in `folder`, which stays whole.
    pub(crate) fn forget_what_is_in(&mut self, folder: &AppPath) {
        if let Self::Items(items) = self {
            items.retain(|headed| *headed.item == *folder || !headed.item.starts_with(folder));
            if items.is_empty() {
                *self = Self::Nothing;
            }
        }
    }

    /// Looks again at the folders items still count on a Retry to make: `missing` answers how many right
    /// above a place aren't there, now that everything else has landed.
    pub(crate) fn look_again(&mut self, missing: impl Fn(&AppPath) -> usize) {
        if let Self::Items(items) = self {
            for headed in items.iter_mut().filter(|headed| headed.may_make > 0) {
                headed.may_make = headed.may_make.min(missing(&headed.place));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::app_path_buf;

    fn headed(item: &str, place: &str) -> Headed {
        Headed {
            item: app_path_buf(item),
            place: app_path_buf(place),
            may_make: 0,
        }
    }

    #[test]
    fn it_knows_every_item_whatever_the_folder() {
        let mut stayed = Stayed::default();
        for n in 0..600 {
            stayed.add(Some(headed(&format!("/from/{n}"), &format!("/to/{}/{n}", n % 7))));
        }
        let Stayed::Items(items) = stayed else {
            panic!("❗ every place is known")
        };
        assert_eq!(items.len(), 600, "❗ past the list's cap too");
    }

    #[test]
    fn an_unknown_place_is_for_good() {
        let mut stayed = Stayed::default();
        for headed in [Some(headed("/from/x", "/to/x")), None, Some(headed("/from/y", "/to/y"))] {
            stayed.add(headed);
        }
        assert_eq!(stayed, Stayed::Unknown, "❗ never the rest of them alone");
    }

    #[test]
    fn a_folder_that_stays_whole_takes_its_items_along() {
        let mut stayed = Stayed::default();
        for item in ["/from/a/x", "/from/ab"] {
            stayed.add(Some(headed(item, "/to/x")));
        }
        stayed.forget_what_is_in(&app_path_buf("/from/a"));
        assert_eq!(stayed, Stayed::Items(vec![headed("/from/ab", "/to/x")]));
    }

    #[test]
    fn a_folder_that_came_since_is_no_longer_one_to_make() {
        let mut stayed = Stayed::default();
        let to_make = |may_make| Headed {
            may_make,
            ..headed("/from/a/b/x", "/to/a/b/x")
        };
        stayed.add(Some(to_make(2)));
        stayed.look_again(|_| 1);
        assert_eq!(stayed, Stayed::Items(vec![to_make(1)]));
        stayed.look_again(|_| 2);
        assert_eq!(stayed, Stayed::Items(vec![to_make(1)]), "❗ one that went since isn't");
    }
}

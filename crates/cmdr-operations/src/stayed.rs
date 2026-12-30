//! What a copy or move that carried on past failures left behind, as a Retry of just that needs it:
//! the items, and the one folder they were all headed for.
//!
//! ❗ All of them, the ones the list has no room for too: a Retry that knows of fewer would end as done
//! with files missing. A start takes one destination folder, so items headed for several make
//! [`Stayed::Elsewhere`], and the job offers no Retry. `DETAILS.md` § "Retry of what stayed".

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic as _};

use super::types::Headed;

// DEFAULT-OK: nothing stayed yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum Stayed {
    #[default]
    Nothing,
    InOneFolder {
        folder: AppPathBuf,
        items: Vec<AppPathBuf>,
    },
    /// Headed for several folders, or nobody knows where one was.
    Elsewhere,
}

impl Stayed {
    pub(crate) fn add(&mut self, headed: Option<Headed>) {
        let folder_of = |headed: &Headed| headed.place.parent().map(AppPath::to_owned);
        let added = headed.and_then(|headed| Some((folder_of(&headed)?, headed.item)));
        *self = match (std::mem::take(self), added) {
            (Self::Nothing, Some((folder, item))) => Self::InOneFolder {
                folder,
                items: vec![item],
            },
            (Self::InOneFolder { folder, mut items }, Some((to, item))) if to == folder => {
                items.push(item);
                Self::InOneFolder { folder, items }
            }
            _ => Self::Elsewhere,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::app_path_buf;

    fn headed(item: &str, place: &str) -> Option<Headed> {
        Some(Headed {
            item: app_path_buf(item),
            place: app_path_buf(place),
        })
    }

    #[test]
    fn it_knows_every_item_while_they_share_a_folder() {
        let mut stayed = Stayed::default();
        for n in 0..600 {
            stayed.add(headed(&format!("/from/{n}"), &format!("/to/{n}")));
        }
        let Stayed::InOneFolder { folder, items } = &stayed else {
            panic!("{stayed:?}");
        };
        assert_eq!(
            (folder, items.len()),
            (&app_path_buf("/to"), 600),
            "❗ past the list's cap"
        );
    }

    #[test]
    fn one_headed_elsewhere_or_nowhere_known_settles_it() {
        for other in [headed("/from/deep/b", "/to/deep/b"), None] {
            let mut stayed = Stayed::default();
            stayed.add(headed("/from/a", "/to/a"));
            stayed.add(other);
            stayed.add(headed("/from/c", "/to/c"));
            assert_eq!(stayed, Stayed::Elsewhere);
        }
    }
}

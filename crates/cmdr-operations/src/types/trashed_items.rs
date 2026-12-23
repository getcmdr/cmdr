//! What a trash that went through still has to tell: the items it couldn't take, and the ones
//! that may be deleted for good. Both ride `WriteCompleteEvent`.

use serde::{Deserialize, Serialize};

use crate::trash_landing::TrashLanding;

use super::{TrashRefusalKind, TrashRefusedReason};

/// The top-level items a batch trash could not take, when the rest of the batch
/// went through.
///
/// ❗ Not a skip, and ❌ never folded into `files_skipped`: a skip is something
/// the user or a policy CHOSE, while this is the OS turning an item down and the
/// item still sitting in the pane afterwards. A batch where EVERY item was
/// refused is a `WriteOperationError::TrashRefused` instead and never reaches a
/// completion event; this variant exists for the mixed ending, which would
/// otherwise read as a clean success and say nothing about what stayed.
///
/// Typed, never a sentence: the FE words this in ten locales.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TrashRefusedItems {
    /// How many top-level items stayed exactly where they were.
    pub item_count: u32,
    /// The reason that opens the most doors for the user, picked by the same
    /// `strongest_refusal` the all-refused error reports.
    pub reason: TrashRefusalKind,
    /// Every reason with its own count, `reason` first: a mixed batch says each one.
    #[serde(default)]
    pub by_reason: Vec<TrashRefusedReason>,
    /// The refused items Finder may still take, as wire paths: the same list
    /// `WriteOperationError::TrashRefused::finder_may_trash` carries. Paths, ❌ not
    /// the batch's sources: what the trash DID take is gone, and asking Finder
    /// about it would read as "already gone".
    #[serde(default)]
    pub finder_may_trash: Vec<String>,
}

impl TrashRefusedItems {
    /// What `reasons` kept, and which of those items Finder may still take.
    pub(crate) fn of(
        reasons: impl IntoIterator<Item = (TrashRefusalKind, u32)>,
        finder_may_trash: Vec<String>,
    ) -> Option<Self> {
        let by_reason = TrashRefusedReason::grouped(reasons);
        Some(Self {
            item_count: by_reason.iter().map(|group| group.item_count).sum(),
            reason: by_reason.first()?.reason,
            by_reason,
            finder_may_trash,
        })
    }

    /// The two together, for a run that trashes in several parts.
    pub(crate) fn and(self, other: Self) -> Self {
        let reasons = [&self, &other]
            .into_iter()
            .flat_map(|part| part.by_reason.iter().map(|group| (group.reason, group.item_count)))
            .collect::<Vec<_>>();
        let finder_may_trash = [self.finder_may_trash.as_slice(), &other.finder_may_trash].concat();
        Self::of(reasons, finder_may_trash).unwrap_or(self)
    }
}

/// The top-level items a trash reported done without a trace of them in the trash, so they
/// may be deleted for good. Only Windows: something changed between Cmdr's last check and the
/// Shell's own, and the Shell then says "done" and names no Recycle Bin item.
///
/// ❗ Not refused and ❌ never a failure: each is gone from its folder. Told once, when the
/// operation ends, and the operation log says it beside the missing undo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MayBeDeletedItems {
    /// How many there are.
    pub item_count: u32,
    /// The first [`Self::NAMED`] of them, as wire paths, for the message to name.
    pub paths: Vec<String>,
}

impl MayBeDeletedItems {
    /// How many are named: past a handful, a list is no message any more.
    pub(crate) const NAMED: usize = 5;

    /// What a trash of the one item at `source` that came to `landing` has to tell the person.
    pub(crate) fn one(source: &std::path::Path, landing: &TrashLanding) -> Option<Self> {
        let mut items = None;
        if *landing == TrashLanding::MayBeDeleted {
            Self::note(&mut items, crate::wire_paths::engine_text(source));
        }
        items
    }

    /// One more, on top of what `so_far` holds.
    pub(crate) fn note(so_far: &mut Option<Self>, path: String) {
        let items = so_far.get_or_insert(Self {
            item_count: 0,
            paths: Vec::new(),
        });
        items.item_count += 1;
        if items.paths.len() < Self::NAMED {
            items.paths.push(path);
        }
    }

    /// `more` on top of what `so_far` holds, for a run that trashes in several parts.
    pub(crate) fn add(so_far: &mut Option<Self>, more: Option<Self>) {
        let Some(more) = more else { return };
        let Some(items) = so_far else {
            *so_far = Some(more);
            return;
        };
        items.item_count += more.item_count;
        items.paths.extend(more.paths);
        items.paths.truncate(Self::NAMED);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A synchronize run trashes in parts, and its ending has to say what all of them kept.
    #[test]
    fn two_parts_refusals_add_up_per_reason_with_the_strongest_first() {
        use TrashRefusalKind::{InUse, NotPermitted, PastBinLimit};
        let first = TrashRefusedItems::of([(PastBinLimit, 2), (InUse, 1)], vec!["/a".into()]).expect("a refusal");
        let second = TrashRefusedItems::of([(InUse, 3), (NotPermitted, 1)], vec!["/b".into()]).expect("a refusal");

        let both = first.and(second);

        assert_eq!((both.item_count, both.reason), (7, NotPermitted));
        let counts: Vec<_> = both
            .by_reason
            .iter()
            .map(|group| (group.reason, group.item_count))
            .collect();
        assert_eq!(counts, [(NotPermitted, 1), (InUse, 4), (PastBinLimit, 2)]);
        assert_eq!(both.finder_may_trash, ["/a", "/b"]);
    }

    #[test]
    fn nothing_refused_is_no_refusal() {
        assert_eq!(TrashRefusedItems::of([], Vec::new()), None);
    }

    #[test]
    fn what_may_be_deleted_adds_up_and_names_only_the_first_few() {
        let part = |names: &[&str]| {
            let mut items = None;
            for name in names {
                MayBeDeletedItems::note(&mut items, (*name).to_string());
            }
            items
        };
        let mut all = None;
        MayBeDeletedItems::add(&mut all, None);
        assert_eq!(all, None);
        MayBeDeletedItems::add(&mut all, part(&["/a", "/b", "/c"]));
        MayBeDeletedItems::add(&mut all, part(&["/d", "/e", "/f", "/g"]));

        let all = all.expect("some");
        assert_eq!(all.item_count, 7);
        assert_eq!(all.paths, ["/a", "/b", "/c", "/d", "/e"]);
    }
}

//! What a person would recognize in a list they built, and what changed between two versions of
//! it. [`super::unsaved`] compares the file on disk with the list that didn't save, so the notice
//! names the change, and bookkeeping (when a server last connected) raises none.

use serde::Serialize;
use serde::de::DeserializeOwned;

/// A list the person built, as [`super::unsaved::save_list`] writes it.
pub trait PersonList: Serialize + DeserializeOwned {
    /// Whether the order is the person's own, so moving an entry is a change.
    const ORDERED: bool = false;

    /// Every entry the person knows about. ❗ Leave out what Cmdr added by itself, and keep what it
    /// updates by itself out of [`PersonEntry::set`]: a change to either never raises the notice.
    fn person_entries(&self) -> Vec<PersonEntry>;
}

/// One entry of a [`PersonList`].
#[derive(Debug, Clone, PartialEq)]
pub struct PersonEntry {
    /// What makes it the same entry in both versions.
    pub id: String,
    /// What the UI calls it. `None` for one with no name of its own (a picker letter).
    pub label: Option<String>,
    /// Everything the person chose about it.
    pub set: serde_json::Value,
}

/// What a save that didn't land would have changed, in the words the notice has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[expect(missing_docs, reason = "each name says it, and a doc line would reach `bindings.ts`")]
pub enum UnsavedChange {
    Added {
        name: String,
    },
    Removed {
        name: String,
    },
    Changed {
        name: String,
    },
    /// Several changes, a new order, or one that can't be told.
    Other,
}

/// The entries that differ between the landed list and the wanted one.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct ListDiff {
    added: Vec<PersonEntry>,
    removed: Vec<PersonEntry>,
    changed: Vec<PersonEntry>,
    /// The new order of ids, when only that differs.
    reordered: Option<Vec<String>>,
}

impl ListDiff {
    /// `None` when the person would see no difference.
    pub(super) fn between<T: PersonList>(landed: &[PersonEntry], wanted: &[PersonEntry]) -> Option<Self> {
        let find = |list: &[PersonEntry], id: &str| list.iter().find(|entry| entry.id == id).cloned();
        let missing_from = |list: &[PersonEntry], from: &[PersonEntry]| -> Vec<PersonEntry> {
            from.iter()
                .filter(|entry| find(list, &entry.id).is_none())
                .cloned()
                .collect()
        };
        let added = missing_from(landed, wanted);
        let removed = missing_from(wanted, landed);
        let changed: Vec<PersonEntry> = wanted
            .iter()
            .filter(|entry| find(landed, &entry.id).is_some_and(|old| old.set != entry.set))
            .cloned()
            .collect();
        let ids = |list: &[PersonEntry]| -> Vec<String> { list.iter().map(|entry| entry.id.clone()).collect() };
        let same_entries = added.is_empty() && removed.is_empty();
        let reordered = (T::ORDERED && same_entries && ids(landed) != ids(wanted)).then(|| ids(wanted));
        let diff = Self {
            added,
            removed,
            changed,
            reordered,
        };
        (!same_entries || !diff.changed.is_empty() || diff.reordered.is_some()).then_some(diff)
    }

    pub(super) fn change(&self) -> UnsavedChange {
        let named = |entry: &PersonEntry, change: fn(String) -> UnsavedChange| {
            entry.label.clone().map_or(UnsavedChange::Other, change)
        };
        let changed = |name| UnsavedChange::Changed { name };
        if self.reordered.is_some() {
            return UnsavedChange::Other;
        }
        match (&self.added[..], &self.removed[..], &self.changed[..]) {
            ([entry], [], []) => named(entry, |name| UnsavedChange::Added { name }),
            ([], [entry], []) => named(entry, |name| UnsavedChange::Removed { name }),
            // One gone and one new is an entry that moved: a server's address, a folder's path.
            ([], [], [entry]) | ([entry], [_], []) => named(entry, changed),
            _ => UnsavedChange::Other,
        }
    }
}

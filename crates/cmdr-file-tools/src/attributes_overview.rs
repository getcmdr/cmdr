//! What the Change attributes dialog reads before it shows anything: the engine's summary of
//! the selected items' attributes (`cmdr_operations::AttributesSummary`), plus what the
//! listing already knows (each item's owner and group, and the name when there's one item).
//! Aggregated here, so the dialog gets a handful of values, ❌ never a state per item.

use cmdr_fs::app_path::AppNameBuf;
use cmdr_fs::entry::FileEntry;
use cmdr_operations::AttributesSummary;
use serde::Serialize;

/// One name over the selection: the owner (or group) every item shares, or not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum SharedName {
    /// Every item has this one.
    One {
        /// The owner's or group's name.
        name: String,
    },
    /// The items differ.
    Mixed,
    /// The volume names none (an SMB share, a phone).
    Unknown,
}

/// The Change attributes dialog's whole read of the selection (`get_attributes_summary`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AttributesOverview {
    /// The attributes, read fresh from the volume.
    pub attributes: AttributesSummary,
    /// The items' owner, from the listing (read-only in the dialog).
    pub owner: SharedName,
    /// The items' group, from the listing (read-only in the dialog).
    pub group: SharedName,
    /// The item's name when the selection is one item, for the dialog's subtitle: its wire
    /// spelling, as every `FileEntry.name` crosses (the frontend shows it through `shownName`).
    pub only_name: Option<AppNameBuf>,
}

impl AttributesOverview {
    /// `attributes` with the owner, group, and name the listing's `entries` hold. Links are
    /// left out of the owner and group: a change never touches them.
    pub fn of(attributes: AttributesSummary, entries: &[FileEntry]) -> Self {
        let counted: Vec<&FileEntry> = entries.iter().filter(|entry| !entry.is_symlink).collect();
        Self {
            attributes,
            owner: shared(counted.iter().map(|entry| entry.owner.as_str())),
            group: shared(counted.iter().map(|entry| entry.group.as_str())),
            only_name: match entries {
                [only] => Some(only.name.clone()),
                _ => None,
            },
        }
    }
}

/// The one name `names` all are, `Mixed` when they differ, `Unknown` when none is known (an
/// empty name is the volume's "unknown").
fn shared<'a>(names: impl Iterator<Item = &'a str>) -> SharedName {
    let mut one: Option<&str> = None;
    for name in names.filter(|name| !name.is_empty()) {
        match one {
            None => one = Some(name),
            Some(seen) if seen != name => return SharedName::Mixed,
            Some(_) => {}
        }
    }
    one.map_or(SharedName::Unknown, |name| SharedName::One { name: name.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_owner_for_all_is_that_owner() {
        assert_eq!(
            shared(["test_user_1", "test_user_1"].into_iter()),
            SharedName::One {
                name: "test_user_1".to_string()
            }
        );
    }

    #[test]
    fn differing_owners_are_mixed() {
        assert_eq!(shared(["test_user_1", "test_user_2"].into_iter()), SharedName::Mixed);
    }

    #[test]
    fn no_known_name_is_unknown() {
        assert_eq!(shared(["", ""].into_iter()), SharedName::Unknown);
        assert_eq!(shared(std::iter::empty()), SharedName::Unknown);
    }

    #[test]
    fn an_unknown_name_beside_a_known_one_keeps_the_known_one() {
        assert_eq!(
            shared(["", "test_user_1"].into_iter()),
            SharedName::One {
                name: "test_user_1".to_string()
            }
        );
    }
}

//! What a grant names: the rows a person ticks, or the folders they pick, and what each place counts as when data
//! moves between places.

use std::collections::BTreeSet;

use cmdr_fs::volume::{VolumeId, stored_volume_id};
use serde::{Deserialize, Serialize};

use crate::path::PhysicalPath;

/// A folder under Home that Cmdr lends: one a same-user process can't open without its own consent prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LentFolder {
    /// The Desktop folder.
    Desktop,
    /// The Documents folder.
    Documents,
    /// The Downloads folder.
    Downloads,
    /// Pictures, Movies, and Music (the OS's media folders).
    Media,
    /// iCloud Drive and cloud storage (macOS).
    Cloud,
}

impl LentFolder {
    /// Every lent folder row.
    pub const ALL: [LentFolder; 5] = [
        LentFolder::Desktop,
        LentFolder::Documents,
        LentFolder::Downloads,
        LentFolder::Media,
        LentFolder::Cloud,
    ];
}

/// A place a lent class names: data must not cross from one lent place to ground any same-user process reads.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "place", rename_all = "camelCase")]
pub enum LentPlace {
    /// One lent folder row.
    Folder {
        /// Which row.
        folder: LentFolder,
    },
    /// `~/Library` or `~/.Trash`, reachable only as a picked folder.
    Library,
    /// A whole volume other than the boot volume: a drive, a share, a saved server, a phone.
    Volume {
        /// The volume's stable id.
        #[serde(with = "stored_volume_id")]
        id: VolumeId,
    },
}

/// Whether a place is lent, and which lent place it is.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum LentClass {
    /// Ground any same-user process reads without a consent prompt.
    NotLent,
    /// Inside this lent place.
    Lent(LentPlace),
}

/// The Home folder row: off, or on with the lent folders inside it that are ticked. A lent folder without Home is
/// not a state a person can reach, so it isn't one the type can hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "home", rename_all = "camelCase")]
pub enum HomeRow {
    /// Home isn't granted, and neither is anything inside it.
    Off,
    /// Home is granted, with these lent folders ticked.
    On {
        /// The ticked lent folders; an unticked one is carved out of Home.
        lent: BTreeSet<LentFolder>,
    },
}

impl HomeRow {
    /// Whether `self` grants nothing that `wider` doesn't.
    fn is_within(&self, wider: &HomeRow) -> bool {
        match (self, wider) {
            (HomeRow::Off, _) => true,
            (HomeRow::On { .. }, HomeRow::Off) => false,
            (HomeRow::On { lent }, HomeRow::On { lent: wider_lent }) => lent.is_subset(wider_lent),
        }
    }
}

/// The checkbox rows: Home with its lent folders, and the places Cmdr reaches that a program on its own doesn't.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadPlaces {
    /// The Home folder row.
    pub home: HomeRow,
    /// Every external drive mounted when a place is judged.
    pub external_drives: bool,
    /// Every network share mounted when a place is judged.
    pub network_shares: bool,
    /// Every saved server.
    pub saved_servers: bool,
    /// Phones and devices (MTP, ADB).
    pub devices: bool,
}

impl BroadPlaces {
    /// Nothing ticked.
    pub const NONE: BroadPlaces = BroadPlaces {
        home: HomeRow::Off,
        external_drives: false,
        network_shares: false,
        saved_servers: false,
        devices: false,
    };

    /// Whether nothing is ticked.
    pub fn is_nothing(&self) -> bool {
        *self == BroadPlaces::NONE
    }

    fn is_within(&self, wider: &BroadPlaces) -> bool {
        self.home.is_within(&wider.home)
            && (!self.external_drives || wider.external_drives)
            && (!self.network_shares || wider.network_shares)
            && (!self.saved_servers || wider.saved_servers)
            && (!self.devices || wider.devices)
    }
}

/// A folder a person picked, on one volume. Bound to the volume's stable id, never its mount path: a different USB
/// drive mounted at the same `/Volumes/X` must not inherit a grant.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickedFolder {
    /// The volume it's on.
    #[serde(with = "stored_volume_id")]
    pub volume: VolumeId,
    /// Its physical path, canonicalized by the backend before it's stored.
    pub path: PhysicalPath,
}

/// Where a grant reaches: the rows, or "only the folders I pick". Never both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum GrantPlaces {
    /// The checkbox rows.
    Broad {
        /// What's ticked.
        places: BroadPlaces,
    },
    /// Only these folders, on any volume.
    Picked {
        /// The picked folders.
        folders: Vec<PickedFolder>,
    },
}

impl GrantPlaces {
    /// Reaches nowhere.
    pub fn is_nothing(&self) -> bool {
        match self {
            GrantPlaces::Broad { places } => places.is_nothing(),
            GrantPlaces::Picked { folders } => folders.is_empty(),
        }
    }

    fn is_within(&self, wider: &GrantPlaces) -> bool {
        match (self, wider) {
            (mine, _) if mine.is_nothing() => true,
            (GrantPlaces::Broad { places }, GrantPlaces::Broad { places: wider }) => places.is_within(wider),
            (GrantPlaces::Picked { folders }, GrantPlaces::Picked { folders: wider }) => {
                folders.iter().all(|folder| wider.contains(folder))
            }
            // Broad rows and picked folders aren't comparable without the host's facts, so neither widens the other.
            _ => false,
        }
    }
}

/// What a person allowed: where, and whether the agent reads contents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Allowance {
    /// Where.
    pub places: GrantPlaces,
    /// Whether the agent reads file contents through Cmdr.
    pub contents: bool,
}

impl Allowance {
    /// Allows nothing.
    pub fn nothing() -> Allowance {
        Allowance {
            places: GrantPlaces::Broad {
                places: BroadPlaces::NONE,
            },
            contents: false,
        }
    }

    /// Whether `self` allows nothing that `wider` doesn't: the relation "narrows" means.
    pub fn is_within(&self, wider: &Allowance) -> bool {
        self.places.is_within(&wider.places) && (!self.contents || wider.contents)
    }
}

/// The row tokens managed policy names (`AllowedAgentGrantPlaces`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RowToken {
    /// The Home folder row.
    Home,
    /// Desktop, under Home.
    Desktop,
    /// Documents, under Home.
    Documents,
    /// Downloads, under Home.
    Downloads,
    /// Pictures, Movies, and Music, under Home.
    Media,
    /// iCloud Drive and cloud storage, under Home.
    Cloud,
    /// External drives.
    ExternalDrives,
    /// Network shares.
    NetworkShares,
    /// Saved servers.
    SavedServers,
    /// Phones and devices.
    Devices,
    /// "Only the folders I pick".
    PickedFolders,
}

impl RowToken {
    /// The word policy files use.
    pub const fn token(self) -> &'static str {
        match self {
            RowToken::Home => "home",
            RowToken::Desktop => "desktop",
            RowToken::Documents => "documents",
            RowToken::Downloads => "downloads",
            RowToken::Media => "media",
            RowToken::Cloud => "cloud",
            RowToken::ExternalDrives => "externalDrives",
            RowToken::NetworkShares => "networkShares",
            RowToken::SavedServers => "savedServers",
            RowToken::Devices => "devices",
            RowToken::PickedFolders => "pickedFolders",
        }
    }

    /// The row a policy word names, or `None` for a word that isn't one (the caller decides what an unknown word
    /// means; policy treats it as allowing nothing).
    pub fn parse(word: &str) -> Option<RowToken> {
        [
            RowToken::Home,
            RowToken::Desktop,
            RowToken::Documents,
            RowToken::Downloads,
            RowToken::Media,
            RowToken::Cloud,
            RowToken::ExternalDrives,
            RowToken::NetworkShares,
            RowToken::SavedServers,
            RowToken::Devices,
            RowToken::PickedFolders,
        ]
        .into_iter()
        .find(|row| row.token() == word)
    }
}

impl From<LentFolder> for RowToken {
    fn from(folder: LentFolder) -> RowToken {
        match folder {
            LentFolder::Desktop => RowToken::Desktop,
            LentFolder::Documents => RowToken::Documents,
            LentFolder::Downloads => RowToken::Downloads,
            LentFolder::Media => RowToken::Media,
            LentFolder::Cloud => RowToken::Cloud,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::volume_id;

    fn home_with(lent: &[LentFolder]) -> GrantPlaces {
        GrantPlaces::Broad {
            places: BroadPlaces {
                home: HomeRow::On {
                    lent: lent.iter().copied().collect(),
                },
                ..BroadPlaces::NONE
            },
        }
    }

    #[test]
    fn every_policy_word_parses_back_to_its_row() {
        for word in [
            "home",
            "desktop",
            "documents",
            "downloads",
            "media",
            "cloud",
            "externalDrives",
            "networkShares",
            "savedServers",
            "devices",
            "pickedFolders",
        ] {
            assert_eq!(RowToken::parse(word).map(RowToken::token), Some(word));
        }
        assert_eq!(RowToken::parse("Home"), None);
        assert_eq!(RowToken::parse("everything"), None);
    }

    #[test]
    fn a_narrower_allowance_is_within_a_wider_one_and_not_the_other_way() {
        let wide = Allowance {
            places: home_with(&LentFolder::ALL),
            contents: true,
        };
        let narrow = Allowance {
            places: home_with(&[LentFolder::Desktop]),
            contents: false,
        };
        assert!(narrow.is_within(&wide));
        assert!(!wide.is_within(&narrow));
        assert!(Allowance::nothing().is_within(&narrow));
        assert!(!narrow.is_within(&Allowance::nothing()));
    }

    #[test]
    fn broad_rows_and_picked_folders_never_widen_each_other() {
        let picked = GrantPlaces::Picked {
            folders: vec![PickedFolder {
                volume: volume_id("test_volume_1"),
                path: PhysicalPath::new("/a").unwrap(),
            }],
        };
        let wide = Allowance {
            places: home_with(&LentFolder::ALL),
            contents: true,
        };
        let picked = Allowance {
            places: picked,
            contents: false,
        };
        assert!(!picked.is_within(&wide));
        assert!(!wide.is_within(&picked));
    }

    /// Every saved grant names its volumes this way, so the text can't move: a grant that
    /// stops loading takes the whole set with it.
    #[test]
    fn a_stored_volume_is_its_plain_id() {
        let path = PhysicalPath::new("/a").unwrap();
        // Windows stores the path with its own separator, so the path's own text goes in here.
        let path_json = serde_json::to_string(&path).unwrap();
        let picked = GrantPlaces::Picked {
            folders: vec![PickedFolder {
                volume: volume_id("vol-5c1a2d4e-0123456789abcdef"),
                path,
            }],
        };
        let json = format!(
            r#"{{"kind":"picked","folders":[{{"volume":"vol-5c1a2d4e-0123456789abcdef","path":{path_json}}}]}}"#
        );
        assert_eq!(serde_json::to_string(&picked).unwrap(), json);
        assert_eq!(serde_json::from_str::<GrantPlaces>(&json).unwrap(), picked);

        let lent = LentPlace::Volume {
            id: volume_id("smb-testnas-0123456789abcdef"),
        };
        let json = r#"{"place":"volume","id":"smb-testnas-0123456789abcdef"}"#;
        assert_eq!(serde_json::to_string(&lent).unwrap(), json);
        assert_eq!(serde_json::from_str::<LentPlace>(json).unwrap(), lent);
    }

    #[test]
    fn a_stored_grant_places_round_trips() {
        let places = home_with(&[LentFolder::Documents]);
        let json = serde_json::to_string(&places).unwrap();
        assert_eq!(serde_json::from_str::<GrantPlaces>(&json).unwrap(), places);
    }
}

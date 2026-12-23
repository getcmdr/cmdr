//! What an organization's managed policy lets a grant hold. Limits only ever narrow: every method returns less than
//! it was given or the same.

use std::collections::BTreeSet;

use crate::places::{Allowance, BroadPlaces, GrantPlaces, HomeRow, RowToken};

/// The four policy facts about grants. (`DisableAgentAccess` is the app's, not a limit on a grant: it turns the
/// socket off.) The default is "no limits".
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GrantLimits {
    /// `DisableAgentGrants`: no standing grants and no requests. Stored grants stay dormant.
    pub grants_disabled: bool,
    /// `DisableAgentGrantContents`: no grant reads contents.
    pub contents_disabled: bool,
    /// `AllowedAgentGrantPlaces`: `None` allows every row; `Some` allows only the listed rows. A list the policy
    /// can't read is `Some(empty)`: it restricts as much as the key can.
    pub allowed_rows: Option<BTreeSet<RowToken>>,
    /// `DisableAgentGrantDefaults`: every row starts unticked for every agent.
    pub defaults_disabled: bool,
}

impl GrantLimits {
    /// Whether policy lets `row` be part of a grant.
    pub fn allows_row(&self, row: RowToken) -> bool {
        self.allowed_rows.as_ref().is_none_or(|rows| rows.contains(&row))
    }

    /// Whether standing grants and requests exist at all.
    pub fn grants_allowed(&self) -> bool {
        !self.grants_disabled
    }

    /// `choice` cut to what policy allows. Applied to a person's choice before it's stored, and to a live grant
    /// every time it's used, so a policy that tightens after the grant was made still bites.
    ///
    /// Always within `choice`, idempotent, and never wider than the limits (the property test pins all three).
    pub fn clamp(&self, choice: &Allowance) -> Allowance {
        if self.grants_disabled {
            return Allowance::nothing();
        }
        let places = match &choice.places {
            GrantPlaces::Broad { places } => GrantPlaces::Broad {
                places: self.clamp_rows(places),
            },
            GrantPlaces::Picked { folders } if self.allows_row(RowToken::PickedFolders) => GrantPlaces::Picked {
                folders: folders.clone(),
            },
            GrantPlaces::Picked { .. } => GrantPlaces::Picked { folders: Vec::new() },
        };
        Allowance {
            places,
            contents: choice.contents && !self.contents_disabled,
        }
    }

    fn clamp_rows(&self, rows: &BroadPlaces) -> BroadPlaces {
        let home = match &rows.home {
            HomeRow::On { lent } if self.allows_row(RowToken::Home) => HomeRow::On {
                lent: lent
                    .iter()
                    .copied()
                    .filter(|folder| self.allows_row((*folder).into()))
                    .collect(),
            },
            _ => HomeRow::Off,
        };
        BroadPlaces {
            home,
            external_drives: rows.external_drives && self.allows_row(RowToken::ExternalDrives),
            network_shares: rows.network_shares && self.allows_row(RowToken::NetworkShares),
            saved_servers: rows.saved_servers && self.allows_row(RowToken::SavedServers),
            devices: rows.devices && self.allows_row(RowToken::Devices),
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::fixtures::volume_id;
    use crate::path::PhysicalPath;
    use crate::places::{LentFolder, PickedFolder};

    fn arb_lent() -> impl Strategy<Value = BTreeSet<LentFolder>> {
        proptest::collection::btree_set(proptest::sample::select(LentFolder::ALL.to_vec()), 0..=5)
    }

    fn arb_places() -> impl Strategy<Value = GrantPlaces> {
        let broad = (proptest::option::of(arb_lent()), any::<[bool; 4]>()).prop_map(|(home, [e, n, s, d])| {
            GrantPlaces::Broad {
                places: BroadPlaces {
                    home: home.map_or(HomeRow::Off, |lent| HomeRow::On { lent }),
                    external_drives: e,
                    network_shares: n,
                    saved_servers: s,
                    devices: d,
                },
            }
        });
        let picked = proptest::collection::vec("[a-c]{1,2}", 0..4).prop_map(|names| GrantPlaces::Picked {
            folders: names
                .into_iter()
                .map(|name| PickedFolder {
                    volume: volume_id("test_volume_1"),
                    path: PhysicalPath::new(format!("/{name}")).unwrap(),
                })
                .collect(),
        });
        prop_oneof![broad, picked]
    }

    fn arb_allowance() -> impl Strategy<Value = Allowance> {
        (arb_places(), any::<bool>()).prop_map(|(places, contents)| Allowance { places, contents })
    }

    fn arb_limits() -> impl Strategy<Value = GrantLimits> {
        let rows = proptest::collection::btree_set(
            proptest::sample::select(vec![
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
            ]),
            0..=11,
        );
        (any::<bool>(), any::<bool>(), proptest::option::of(rows), any::<bool>()).prop_map(
            |(grants_disabled, contents_disabled, allowed_rows, defaults_disabled)| GrantLimits {
                grants_disabled,
                contents_disabled,
                allowed_rows,
                defaults_disabled,
            },
        )
    }

    /// The most `limits` could ever hand out: every row it allows, contents unless it forbids them.
    fn ceiling(limits: &GrantLimits) -> Allowance {
        limits.clamp(&Allowance {
            places: GrantPlaces::Broad {
                places: BroadPlaces {
                    home: HomeRow::On {
                        lent: LentFolder::ALL.into_iter().collect(),
                    },
                    external_drives: true,
                    network_shares: true,
                    saved_servers: true,
                    devices: true,
                },
            },
            contents: true,
        })
    }

    proptest! {
        #[test]
        fn clamp_only_ever_narrows(choice in arb_allowance(), limits in arb_limits()) {
            let clamped = limits.clamp(&choice);
            prop_assert!(clamped.is_within(&choice), "{clamped:?} is wider than {choice:?}");
            prop_assert_eq!(limits.clamp(&clamped), clamped.clone(), "clamping twice differs");
            if let GrantPlaces::Broad { .. } = &clamped.places {
                prop_assert!(clamped.is_within(&ceiling(&limits)));
            }
            if limits.contents_disabled || limits.grants_disabled {
                prop_assert!(!clamped.contents);
            }
            if limits.grants_disabled {
                prop_assert!(clamped.places.is_nothing());
            }
        }

        #[test]
        fn a_tighter_limit_never_widens_a_choice(choice in arb_allowance(), limits in arb_limits()) {
            let tighter = GrantLimits { contents_disabled: true, ..limits.clone() };
            prop_assert!(tighter.clamp(&choice).is_within(&limits.clamp(&choice)));
        }
    }

    #[test]
    fn a_row_outside_the_allowed_list_is_cut_and_the_rest_stays() {
        let limits = GrantLimits {
            allowed_rows: Some([RowToken::Home, RowToken::Documents].into()),
            ..GrantLimits::default()
        };
        let choice = Allowance {
            places: GrantPlaces::Broad {
                places: BroadPlaces {
                    home: HomeRow::On {
                        lent: [LentFolder::Documents, LentFolder::Desktop].into(),
                    },
                    external_drives: true,
                    ..BroadPlaces::NONE
                },
            },
            contents: true,
        };
        let GrantPlaces::Broad { places } = limits.clamp(&choice).places else {
            panic!("still broad")
        };
        assert_eq!(
            places.home,
            HomeRow::On {
                lent: [LentFolder::Documents].into()
            }
        );
        assert!(!places.external_drives);
    }

    #[test]
    fn without_the_home_row_its_lent_folders_go_too() {
        let limits = GrantLimits {
            allowed_rows: Some([RowToken::Documents].into()),
            ..GrantLimits::default()
        };
        let choice = Allowance {
            places: GrantPlaces::Broad {
                places: BroadPlaces {
                    home: HomeRow::On {
                        lent: [LentFolder::Documents].into(),
                    },
                    ..BroadPlaces::NONE
                },
            },
            contents: false,
        };
        assert!(limits.clamp(&choice).places.is_nothing());
    }

    #[test]
    fn an_unreadable_list_allows_no_row() {
        let limits = GrantLimits {
            allowed_rows: Some(BTreeSet::new()),
            ..GrantLimits::default()
        };
        assert!(RowToken::parse("home").is_some_and(|row| !limits.allows_row(row)));
        let picked = Allowance {
            places: GrantPlaces::Picked {
                folders: vec![PickedFolder {
                    volume: volume_id("test_volume_1"),
                    path: PhysicalPath::new("/a").unwrap(),
                }],
            },
            contents: true,
        };
        assert!(limits.clamp(&picked).places.is_nothing());
    }

    #[test]
    fn no_limits_change_nothing() {
        let choice = Allowance {
            places: ceiling(&GrantLimits::default()).places,
            contents: true,
        };
        assert_eq!(GrantLimits::default().clamp(&choice), choice);
    }
}

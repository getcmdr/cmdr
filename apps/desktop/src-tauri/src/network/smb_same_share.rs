//! What a backend is told when a share answers again while an operation holds it
//! (`cmdr_smb`'s `volume/same_share.rs`): the comparison `smb_share_back.rs` makes before it opens
//! a dropped share, on looks the session took.

use cmdr_fs::volume::host::same_place::{PlaceLook, SamePlace};

use crate::network::server_guid::{GuidOrigin, ServerGuid};
use crate::network::smb_share_back::is_the_same_share;
use crate::network::smb_top_folder::TopFolder;

/// The app's answer to the seam.
pub(crate) struct AppSamePlace;

impl SamePlace for AppSamePlace {
    fn is_the_same(&self, was: &PlaceLook, now: &PlaceLook) -> bool {
        // No GUID at all is told by the folder alone, as a name-derived one is.
        let origin = ServerGuid::parse(&now.server_guid).map_or(GuidOrigin::NameDerived, |guid| guid.origin());
        was.server_guid == now.server_guid
            && is_the_same_share(origin, Some(&TopFolder::of_look(was)), &TopFolder::of_look(now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How Samba spells the name `nas`, and a GUID a server minted.
    const NAMED: &str = "0073616e-0000-0000-0000-000000000000";
    const MINTED: &str = "9f3c51e2-7b04-4d1a-a6f8-03b1c25d7e90";
    const NONE: &str = "00000000-0000-0000-0000-000000000000";

    fn look(guid: &str, own: u64, entries: &[(&str, u64)]) -> PlaceLook {
        PlaceLook {
            server_guid: guid.to_string(),
            own: Some(own),
            entries: entries
                .iter()
                .map(|(name, number)| ((*name).to_string(), *number))
                .collect(),
        }
    }

    #[test]
    fn the_server_and_what_it_serves_both_have_to_be_the_same() {
        let reports = [("reports", 257)];
        for guid in [NAMED, MINTED, NONE] {
            let was = look(guid, 256, &reports);
            assert!(AppSamePlace.is_the_same(&was, &was), "{guid}");
            assert!(
                !AppSamePlace.is_the_same(&was, &look(guid, 256, &[])),
                "{guid}: no disk yet"
            );
            assert!(
                !AppSamePlace.is_the_same(&was, &look(guid, 256, &[("reports", 900)])),
                "{guid}"
            );
        }
        let was = look(NAMED, 256, &reports);
        assert!(!AppSamePlace.is_the_same(&was, &look(MINTED, 256, &reports)));
    }

    /// Every file system numbers its own root alike, so an empty share needs a server that proves
    /// itself.
    #[test]
    fn an_empty_share_is_told_by_a_guid_the_server_minted() {
        for (guid, told) in [(MINTED, true), (NAMED, false), (NONE, false)] {
            let empty = look(guid, 256, &[]);
            assert_eq!(AppSamePlace.is_the_same(&empty, &empty), told, "{guid}");
        }
    }
}

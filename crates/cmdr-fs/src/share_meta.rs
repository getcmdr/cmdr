//! What a server's share row says about its share, as data rather than as a
//! sentence.
//!
//! A share list (`smb://<server>` on the `network` volume) lists each share as a
//! folder. The server's own description of a share rides on
//! [`FileEntry::share_meta`](crate::entry::FileEntry::share_meta) as [`ShareMeta`],
//! and the frontend shows it in the Ext track, the way it shows a restic snapshot's
//! host ([`ResticSnapshotMeta`](crate::restic_meta::ResticSnapshotMeta)).
//!
//! A share the person saved (an SMB share Cmdr mounted, `known_shares`) also carries
//! [`SavedShareMeta`]: its place, how live it is, its account, and its pin, so the row
//! draws a status dot and offers Pin and Forget share.
//!
//! ❌ Never add a field that carries a sentence of Cmdr's own. The description is the
//! server's text, shown as the server set it.

use serde::{Deserialize, Serialize};

use crate::server_meta::{ServerStatus, ShareListAccount};
use crate::volume::VolumeId;

/// The facts a server publishes about one of its shares, for the share's row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ShareMeta {
    /// The server's own description of the share (SMB's share comment), or `None`
    /// when it set none.
    pub description: Option<String>,
    /// The person's saved place for this share, or `None` for a share they never saved.
    pub saved: Option<SavedShareMeta>,
}

/// What a saved share's row knows about its place, from memory and the mount table only
/// (❌ never the Keychain, ❌ never a dial).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SavedShareMeta {
    /// The saved place's volume id: what Enter, Pin, and Forget share act on.
    #[serde(with = "crate::volume::stored_volume_id")]
    #[specta(type = String)]
    pub volume_id: VolumeId,
    /// [`ServerStatus::Connected`] while the share is mounted (Cmdr's mount or the OS's),
    /// else [`ServerStatus::Saved`].
    pub status: ServerStatus,
    /// The account the live mount signed in as while it's connected, else the one its
    /// next mount uses; `None` when nothing known says.
    pub account: Option<ShareListAccount>,
    /// Whether the place is pinned to the switcher.
    pub pinned: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::volume::smb_volume_id;

    /// A row's `volumeId` is the id's own text on the wire, and reads back as it stood: a
    /// saved share can carry an id no scheme mints today.
    #[test]
    fn a_saved_shares_volume_id_crosses_the_wire_as_plain_text() {
        for id in [
            smb_volume_id("testnas.local", 445, "Media"),
            VolumeId::from_wire("volumesTestShare "),
        ] {
            let meta = SavedShareMeta {
                volume_id: id.clone(),
                status: ServerStatus::Saved,
                account: None,
                pinned: false,
            };
            let wire = serde_json::to_value(&meta).expect("the row serializes");
            assert_eq!(wire["volumeId"], id.as_str());
            assert_eq!(
                serde_json::from_value::<SavedShareMeta>(wire).expect("and reads back"),
                meta
            );
        }
    }
}

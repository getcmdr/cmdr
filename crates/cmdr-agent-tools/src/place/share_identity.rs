//! Which server, share, and account an SMB volume is: the proof `same_share.rs`
//! groups volumes by. Its own module because every volume fact carries one
//! (`resolve.rs`) and the grouping reads the facts: in either of those two it
//! would weld them into a cycle.
//!
//! Built from facts the host already proved: the GUID's canonical text, whether the
//! server minted it, whether a signed-in session recorded it, and the folded account.
//! Parsing a stored GUID, telling a Samba one by its bytes, and folding the account
//! stay the host's (the app's `network::server_guid`, `location/share_identity.rs`).

use unicode_normalization::UnicodeNormalization;

/// A server GUID as the host learned it: what [`ShareIdentity`] compares and trusts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerGuidFact {
    /// The GUID's canonical text, so two spellings of one GUID compare equal. ❗ Never
    /// the all-zero GUID: a host drops that as no GUID.
    pub canonical: String,
    /// The server minted it for itself (Windows, macOS), so it names one box. `false`
    /// for a Samba GUID, which is the NetBIOS name and names only a NAME (#1518).
    pub minted: bool,
    /// A session that signed in as the share's account recorded it. `false` for one a
    /// credential-free probe or a guest session filled: whatever answered a saved
    /// address may not be the share's server.
    pub signed_in: bool,
}

/// What proves which share a volume is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareIdentity {
    /// `None` until a session or the probe learned it.
    server_guid: Option<ServerGuidFact>,
    /// Case- and NFC-folded, so `testshare` and `TESTSHARE` are one share.
    share_name: String,
    /// The account the share is opened as, folded; `None` for a guest.
    account: Option<String>,
}

impl ShareIdentity {
    /// An identity from proven facts. `account` arrives folded by the host, `None` for
    /// a guest; the share name is folded here.
    pub fn new(server_guid: Option<ServerGuidFact>, share_name: &str, account: Option<String>) -> Self {
        Self {
            server_guid,
            share_name: fold(share_name),
            account,
        }
    }

    /// Proven the same share: one server GUID the server minted, one share name. A
    /// hint whichever way each GUID was learned. ❗ A Samba GUID is the NetBIOS name
    /// (not `minted`), so two boxes named alike would match: it proves nothing here,
    /// signed in or not (#1518).
    pub fn same_share(&self, other: &Self) -> bool {
        matches!(
            (&self.server_guid, &other.server_guid),
            (Some(a), Some(b)) if a.canonical == b.canonical && a.minted && b.minted
        ) && self.share_name == other.share_name
    }

    /// The same share, opened as the same account, with BOTH GUIDs recorded by a
    /// signed-in session: a read on one may be answered by the other.
    pub fn redirectable(&self, other: &Self) -> bool {
        self.same_share(other) && self.signed_in() && other.signed_in() && self.account == other.account
    }

    /// Whether a session that signed in as the share's account recorded the GUID.
    fn signed_in(&self) -> bool {
        self.server_guid.as_ref().is_some_and(|guid| guid.signed_in)
    }
}

fn fold(name: &str) -> String {
    name.nfc().flat_map(char::to_lowercase).collect()
}

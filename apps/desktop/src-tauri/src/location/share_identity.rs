//! Which server, share, and account an SMB volume is. The type and its proof rules live in
//! `cmdr-agent-tools` (`src/place/share_identity.rs`); the app turns what it stores and what
//! its sessions learned into the facts it's built from: the GUID parsed and told minted or
//! Samba-derived (`cmdr_network::server_guid`), the proof it was learned with, and the account
//! folded (`cmdr_network::known_shares::share_account`).

use cmdr_agent_tools::place::ServerGuidFact;
pub(crate) use cmdr_agent_tools::place::ShareIdentity;

use cmdr_network::server_guid::{GuidOrigin, GuidProof, ServerGuid};

/// An identity from the stored fields: a GUID that doesn't parse (malformed or all zeros)
/// is no GUID, and a `Guest` sign-in is no account.
pub(crate) fn from_stored(
    server_guid: Option<(&str, GuidProof)>,
    share_name: &str,
    username: Option<&str>,
) -> ShareIdentity {
    let server_guid = server_guid.and_then(|(text, proof)| {
        let guid = ServerGuid::parse(text)?;
        Some(ServerGuidFact {
            canonical: guid.as_str().to_string(),
            minted: guid.origin() == GuidOrigin::Minted,
            signed_in: proof == GuidProof::Authenticated,
        })
    });
    ShareIdentity::new(
        server_guid,
        share_name,
        cmdr_network::known_shares::share_account(username),
    )
}

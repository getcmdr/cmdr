//! The proof rules through the app's GUID parse and account fold: a GUID's spelling, the
//! all-zero GUID, a Samba (name-derived) GUID, a guest sign-in, and the proof a stored row
//! or live session carries in. The rules over proven facts live with them in
//! `cmdr-agent-tools` (`src/place/same_share_tests.rs`).

use crate::location::resolve::{IndexSources, ResolvedLocation, VolumeFact, VolumeFacts};
use crate::location::share_identity::{ShareIdentity, from_stored};
use cmdr_agent_tools::place::VolumeKind;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::ConnectionState;
use cmdr_network::server_guid::GuidProof;

const BOX: &str = "6ba7b810-9dad-11d1-80b4-00c04fd430c8";
const ZERO: &str = "00000000-0000-0000-0000-000000000000";

/// A Samba box named `raspberrypi`: its GUID is that name, NUL-padded (#1518).
const SAMBA_BOX: &str = "70736172-6562-7272-7970-690000000000";

fn share(id: &str, root: &str, live: bool, identity: ShareIdentity) -> VolumeFact {
    VolumeFact {
        id: test_volume_id(id),
        name: id.to_string(),
        kind: VolumeKind::Smb,
        root: root.to_string(),
        live,
        connection_state: Some(if live {
            ConnectionState::Direct
        } else {
            ConnectionState::Saved
        }),
        earlier_roots: Vec::new(),
        index: IndexSources::none(&test_volume_id(id)),
        share: Some(identity),
    }
}

fn facts(volumes: Vec<VolumeFact>) -> VolumeFacts {
    VolumeFacts {
        volumes,
        mount_areas: vec!["/Volumes".to_string()],
    }
}

/// David's share, its GUID (if any) recorded by a signed-in session.
fn test_user_3(guid: Option<&str>, share_name: &str) -> ShareIdentity {
    from_stored(
        guid.map(|g| (g, GuidProof::Authenticated)),
        share_name,
        Some("test_user_3"),
    )
}

/// David's share, its GUID filled by the credential-free probe.
fn probed(guid: &str, share_name: &str) -> ShareIdentity {
    from_stored(
        Some((guid, GuidProof::Unauthenticated)),
        share_name,
        Some("test_user_3"),
    )
}

#[test]
fn one_guid_and_one_share_name_ignoring_case_is_one_share() {
    let facts = facts(vec![
        share("ts", "/Volumes/testshare", false, test_user_3(Some(BOX), "testshare")),
        share(
            "lan",
            "/Volumes/testshare-1",
            true,
            test_user_3(Some(&BOX.to_uppercase()), "TESTSHARE"),
        ),
    ]);

    assert_eq!(facts.same_share_as("ts"), [test_volume_id("lan")]);
    assert_eq!(facts.same_share_as("lan"), [test_volume_id("ts")]);
}

#[test]
fn a_missing_or_all_zero_guid_proves_nothing() {
    let facts = facts(vec![
        share("a", "/Volumes/testshare", true, test_user_3(None, "testshare")),
        share("b", "/Volumes/testshare-1", true, test_user_3(None, "testshare")),
        share("c", "/Volumes/testshare-2", true, test_user_3(Some(ZERO), "testshare")),
        share("d", "/Volumes/testshare-3", true, test_user_3(Some(ZERO), "testshare")),
    ]);

    for id in ["a", "b", "c", "d"] {
        assert!(facts.same_share_as(id).is_empty(), "{id} has no proven sibling");
    }
}

/// ❗ #1518: Samba's GUID is its NetBIOS name, so two Pis both named `raspberrypi`
/// with a `public` share answer one GUID. It proves a name, ❌ not a box: no group,
/// no redirect, no stand-in, even with both signed in as one account.
#[test]
fn a_name_derived_guid_never_makes_two_shares_one() {
    let facts = facts(vec![
        share("ts", "/Volumes/public", false, test_user_3(Some(SAMBA_BOX), "public")),
        share("lan", "/Volumes/public-1", true, test_user_3(Some(SAMBA_BOX), "public")),
    ]);
    let asked = papers_on(&facts, "ts", "/Volumes/public");

    assert!(facts.same_share_as("ts").is_empty());
    assert!(facts.same_share_as("lan").is_empty());
    assert_eq!(facts.readers(&asked).len(), 1, "only the volume asked reads");
    assert_eq!(facts.preferred_member("ts").map(|v| v.id.as_str()), Some("ts"));
    assert_eq!(facts.redirect_group_ids("ts"), [test_volume_id("ts")]);
    assert_eq!(
        facts.connect_target("ts", |_| None).map(|v| v.id.as_str()),
        Some("ts"),
        "the serving sibling doesn't stand in"
    );
    let miss = crate::location::miss::volume_not_connected(&facts, &asked);
    assert_eq!(miss.same_share_as, Some(Vec::new()));
}

/// A guest sign-in is no account, whichever way it was spelled.
#[test]
fn guest_sessions_are_one_account() {
    let guid = Some((BOX, GuidProof::Authenticated));
    assert_eq!(
        from_stored(guid, "public", Some("Guest")),
        from_stored(guid, "public", None)
    );
}

/// `documents` on the volume `id`, rooted at `root`, resolved.
fn papers_on(facts: &VolumeFacts, id: &str, root: &str) -> ResolvedLocation {
    crate::location::resolve::resolve(
        facts,
        &crate::location::resolve::LocationInput {
            volume_id: Some(test_volume_id(id)),
            path: format!("{root}/documents"),
        },
    )
    .expect("resolves")
}

/// Each GUID keeps the proof it was learned with on its way into the facts: a
/// saved row's own, else the live session's along with its GUID.
#[test]
fn a_shares_identity_carries_the_proof_its_guid_was_recorded_with() {
    use crate::location::facts::identity_of;
    use cmdr_network::known_shares::{AuthOptions, ConnectionMode, KnownNetworkShare};
    use cmdr_network::server_guid::ServerGuid;
    use cmdr_network::smb_server_guid::LiveShare;

    let row = |guid: Option<&str>, proof| KnownNetworkShare {
        server_name: "testnas".to_string(),
        share_name: "testshare".to_string(),
        protocol: "smb".to_string(),
        last_connected_at: "2026-10-26T00:00:00Z".to_string(),
        last_connection_mode: ConnectionMode::Credentials,
        last_known_auth_options: AuthOptions::CredentialsOnly,
        username: Some("test_user_3".to_string()),
        address: None,
        port: None,
        volume_id: None,
        mount_path: None,
        pinned: true,
        server_guid: guid.map(str::to_string),
        server_guid_proof: proof,
    };
    let live = |proof| LiveShare {
        server_guid: ServerGuid::parse(BOX).expect("a GUID"),
        proof,
        share_name: "testshare".to_string(),
        username: Some("test_user_3".to_string()),
    };

    assert_eq!(
        identity_of(Some(&row(Some(BOX), GuidProof::Unauthenticated)), None),
        Some(probed(BOX, "testshare"))
    );
    assert_eq!(
        identity_of(Some(&row(Some(BOX), GuidProof::Authenticated)), None),
        Some(test_user_3(Some(BOX), "testshare"))
    );
    assert_eq!(
        identity_of(
            Some(&row(None, GuidProof::Unauthenticated)),
            Some(&live(GuidProof::Authenticated))
        ),
        Some(test_user_3(Some(BOX), "testshare")),
        "a row with no GUID borrows the session's, proof and all"
    );
    assert_eq!(
        identity_of(None, Some(&live(GuidProof::Unauthenticated))),
        Some(probed(BOX, "testshare"))
    );
}

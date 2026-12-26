//! The server commands on a live SFTP place: what "Forget" and the row menu's switch do to its session.

use std::time::Duration;

use cmdr_sftp::SftpVolume;
use cmdr_sftp::auth::UnattendedReconnect;

use super::beside_the_app;
use crate::network::sftp_known_servers;
use crate::network::sftp_volume_wiring::{self, SftpConnection};
use crate::network::testing::sftp_fixture::{signed_in_already, stock_params};

/// ❗ **Forgetting a server drops its session too.** Leaving the session up would
/// keep a switcher row that no store knows about and no second "Forget" can
/// reach. A tab on a forgotten server becomes a home tab; the ordering that
/// makes that work is `crate::commands::DETAILS.md` § `servers.rs`.
#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_forgetting_a_server_drops_its_session_and_unregisters_it() {
    let own = beside_the_app();
    let params = stock_params();
    signed_in_already(&own, &params).await;
    let SftpConnection::Connected { volume_id, .. } =
        sftp_volume_wiring::connect_and_register(&own, "fixture", None, params, "fixture-forget-attempt", None, None)
            .await
    else {
        panic!("a fixture with its key approved and its password stored must connect");
    };
    let manager = own.live.registry;
    assert!(manager.get(&volume_id).is_some(), "just registered");

    let forgotten = tokio::time::timeout(
        Duration::from_secs(5),
        crate::commands::servers::forget_server(volume_id.to_string()),
    )
    .await
    .expect("a hang here means someone reached for `Sftp::close()`");

    assert!(forgotten);
    assert!(
        manager.get(&volume_id).is_none(),
        "a forgotten server is out of the registry, not a live volume no store can name"
    );
    assert!(
        !sftp_known_servers::all()
            .iter()
            .any(|e| cmdr_fs::volume::sftp_volume_id(&e.host, e.port, &e.username) == volume_id),
        "and out of the saved list"
    );
}

/// ❗ **The row menu's switch moves BOTH copies on a connected place, both
/// ways**: the saved entry, and the live volume's own switch, so it acts now
/// rather than on the next connect.
///
/// Through `set_place_auto_reconnect`, the command the menu calls, because the
/// saved-entry lookup by volume id is part of what has to work. The live
/// switch is read back through `unattended_reconnect`, the answer the frontend
/// itself reads: `TurnedOff` has exactly one source, the switch.
#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_the_reconnect_switch_moves_the_saved_entry_and_the_live_volume() {
    let own = beside_the_app();
    let params = stock_params();
    signed_in_already(&own, &params).await;
    let SftpConnection::Connected { volume_id } = sftp_volume_wiring::connect_and_register(
        &own,
        "fixture",
        None,
        params.clone(),
        "sftp-auto-reconnect",
        None,
        None,
    )
    .await
    else {
        panic!("a fixture with its key approved and its password stored must connect");
    };
    let manager = own.live.registry;
    let volume = manager.get(&volume_id).expect("just registered");
    let sftp = volume.as_any().downcast_ref::<SftpVolume>().expect("an SFTP volume");
    let saved = || {
        sftp_known_servers::find(&params.host, params.port, &params.username)
            .expect("a successful connect remembers the server")
            .auto_reconnect
    };
    assert!(saved(), "a connect saves the switch on");
    assert_eq!(sftp.unattended_reconnect().await, UnattendedReconnect::Ready);

    assert!(crate::commands::servers::set_place_auto_reconnect(
        volume_id.to_string(),
        false
    ));
    assert!(!saved(), "the saved entry is switched off");
    assert_eq!(
        sftp.unattended_reconnect().await,
        UnattendedReconnect::TurnedOff,
        "❗ and so is the live volume, without a reconnect"
    );

    assert!(crate::commands::servers::set_place_auto_reconnect(
        volume_id.to_string(),
        true
    ));
    assert!(saved(), "the saved entry is switched back on");
    assert_eq!(
        sftp.unattended_reconnect().await,
        UnattendedReconnect::Ready,
        "❗ and so is the live volume"
    );

    sftp_volume_wiring::disconnect(&own.live, volume_id.as_str()).await;
}

//! The server commands on a live WebDAV place: what "Forget" and the row menu's switch do to its client.

use std::time::Duration;

use cmdr_webdav::{UnattendedReconnect, WebdavVolume};

use super::beside_the_app;
use crate::network::testing::webdav_fixture::{connected, saved, stock_target};
use crate::network::webdav_volume_wiring;

/// ❗ **Forgetting a server drops its client too.** Leaving it up would keep a
/// switcher row that no store knows about and no second "Forget" can reach. The
/// ordering that makes a tab on it go home: `crate::commands::DETAILS.md` §
/// `servers.rs`.
#[tokio::test]
#[ignore = "needs the WebDAV fixture stack: apps/desktop/test/webdav-servers/start.sh (webdav-fixture)"]
async fn webdav_integration_forgetting_a_server_drops_its_client_and_unregisters_it() {
    let own = beside_the_app();
    let target = stock_target();
    let volume_id = connected(&own, &target, "fixture", "webdav-forget").await;
    let manager = own.live.registry;
    assert!(manager.get(&volume_id).is_some(), "just registered");

    let forgotten = tokio::time::timeout(
        Duration::from_secs(5),
        crate::commands::servers::forget_server(volume_id.clone()),
    )
    .await
    .expect("forgetting has nothing to wait on");

    assert!(forgotten);
    assert!(
        manager.get(&volume_id).is_none(),
        "a forgotten server is out of the registry, not a live volume no store can name"
    );
    assert!(saved(&target).is_none(), "and out of the saved list");
}

/// ❗ **The row menu's switch moves BOTH copies on a connected place, both
/// ways**: the saved entry, and the live volume's own switch, so it acts now
/// rather than on the next connect.
///
/// Through `set_place_auto_reconnect`, the command the menu calls, because
/// finding a WebDAV entry by volume id (a URL parsed back into host and port)
/// is part of what has to work. The live switch is read back through
/// `unattended_reconnect`, the answer the frontend itself reads: `SwitchOff`
/// has exactly one source, the switch.
#[tokio::test]
#[ignore = "needs the WebDAV fixture stack: apps/desktop/test/webdav-servers/start.sh (webdav-fixture)"]
async fn webdav_integration_the_reconnect_switch_moves_the_saved_entry_and_the_live_volume() {
    let own = beside_the_app();
    let target = stock_target();
    let volume_id = connected(&own, &target, "fixture", "webdav-auto-reconnect").await;
    let manager = own.live.registry;
    let volume = manager.get(&volume_id).expect("just registered");
    let webdav = volume.as_any().downcast_ref::<WebdavVolume>().expect("a WebDAV volume");
    let switch = || saved(&target).expect("still saved").auto_reconnect;
    assert!(switch(), "a connect saves the switch on");
    assert_eq!(webdav.unattended_reconnect().await, UnattendedReconnect::Possible);

    assert!(crate::commands::servers::set_place_auto_reconnect(
        volume_id.clone(),
        false
    ));
    assert!(!switch(), "the saved entry is switched off");
    assert_eq!(
        webdav.unattended_reconnect().await,
        UnattendedReconnect::SwitchOff,
        "❗ and so is the live volume, without a reconnect"
    );

    assert!(crate::commands::servers::set_place_auto_reconnect(
        volume_id.clone(),
        true
    ));
    assert!(switch(), "the saved entry is switched back on");
    assert_eq!(
        webdav.unattended_reconnect().await,
        UnattendedReconnect::Possible,
        "❗ and so is the live volume"
    );

    webdav_volume_wiring::disconnect(&own.live, &volume_id).await;
}

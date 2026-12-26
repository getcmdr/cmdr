//! The stock Apache fixture as a person who signed in once would reach it.

use cmdr_webdav::volume::testing::{FIXTURE_USER, FixtureTarget, fixture_target};

use crate::network::from_app::FromApp;
use crate::network::webdav_known_servers::KnownWebdavServer;
use crate::network::webdav_volume_wiring::{self, WebdavConnection};
use crate::network::{keychain, webdav_known_servers};

/// The stock Apache fixture, as `FIXTURE_USER`.
pub fn stock_target() -> FixtureTarget {
    fixture_target("APACHE", 13480, FIXTURE_USER)
}

/// Seeds the secret store the way a user who had signed in once would leave
/// it. The store is the caller's own, which goes with its folder.
pub fn signed_in_already(own: &FromApp, target: &FixtureTarget) {
    let params = target.params();
    keychain::save_credentials(
        &*own.secrets,
        &params.credential_service(),
        Some(&params.username),
        &params.username,
        &target.password,
    )
    .expect("the test secret store always accepts");
}

/// Connects to the stock fixture with its secret stored, under `attempt_id`.
pub async fn connected(own: &FromApp, target: &FixtureTarget, display_name: &str, attempt_id: &str) -> String {
    signed_in_already(own, target);
    let WebdavConnection::Connected { volume_id } =
        webdav_volume_wiring::connect_and_register(own, display_name, None, target.params(), attempt_id, None).await
    else {
        panic!("a fixture with its password stored must connect");
    };
    volume_id.into_unswept()
}

/// The saved entry for the fixture account.
pub fn saved(target: &FixtureTarget) -> Option<KnownWebdavServer> {
    webdav_known_servers::find(target.base_url.as_str(), &target.username)
}

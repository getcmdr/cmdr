//! The stock OpenSSH fixture as a person who signed in once would reach it.

use cmdr_sftp::SftpConnectionParams;
use cmdr_sftp::volume::testing::{FIXTURE_PASSWORD, FIXTURE_ROOT, FIXTURE_USER, fixture_port};

use crate::network::from_app::FromApp;
use crate::network::keychain;
use crate::network::sftp_volume_wiring::{self, SftpConnection};

/// What to start when the fixture doesn't answer.
pub const FIXTURE: &str = "sftp-servers/start.sh (sftp-fixture)";

/// Params for the stock OpenSSH fixture, with the ssh-agent left out.
///
/// ❗ Agent off on purpose: a developer's own agent would answer for the password
/// rung these cells are exercising, and they would pass without testing it.
pub fn stock_params() -> SftpConnectionParams {
    SftpConnectionParams::new("127.0.0.1", fixture_port("OPENSSH", 12480), FIXTURE_USER, FIXTURE_ROOT).without_agent()
}

/// Seeds the secret store and the real trust store, the way a user who had signed
/// in once would leave them.
///
/// The trust store is in-memory in a test binary (nothing has named a file), and
/// the secret store is the caller's own, which goes with its folder.
pub async fn signed_in_already(own: &FromApp, params: &SftpConnectionParams) {
    keychain::save_credentials(
        &*own.secrets,
        &params.credential_service(),
        Some(&params.username),
        &params.username,
        FIXTURE_PASSWORD,
    )
    .expect("the test secret store always accepts");

    // First contact, then the approval, which is exactly what the frontend does.
    let first =
        sftp_volume_wiring::connect_and_register(own, "fixture", None, params.clone(), "fixture-attempt", None, None)
            .await;
    let SftpConnection::NeedsHostKeyApproval(prompt) = first else {
        // Another cell in this binary may have approved the same fixture already;
        // that is a connected volume, not a failure.
        return;
    };
    sftp_volume_wiring::approve_host_key(
        &own.host,
        &prompt.host,
        prompt.port,
        &prompt.algorithm,
        &prompt.fingerprint,
    )
    .await
    .expect(FIXTURE);
}

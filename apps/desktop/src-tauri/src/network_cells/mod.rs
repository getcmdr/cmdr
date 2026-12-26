//! The network's cells that need the running app: its write engine and viewer, its open listings, its server
//! commands. The network is `network/`; a cell that needs none of this belongs beside its module there.

use crate::network::testing::OwnNetwork;

mod guid_probe_reach_test;
mod s3_account_name_test;
mod sftp_commands_test;
mod share_list_engine_test;
mod smb_switched_off_test;
mod smb_upgrade_respell_test;
mod webdav_commands_test;

/// A network with the app's registry, broadcasts, and volume host, for a test whose subject is a pane, a
/// running operation, or a command above the network, which all read those. ❗ Register volumes under an id
/// no other test uses.
fn beside_the_app() -> OwnNetwork {
    OwnNetwork::over(crate::network_host::network().live.clone(), crate::volume_host::host())
}

//! The suites' host answers as the app's does, where a cell on a live server wouldn't notice
//! that it stopped. No server here, so these run in the unit lane.
//!
//! The widths are the app's by two halves: these hold the host to `APP_SMB_WIDTH` and
//! `cmdr-fs`' built-in answer, and the app holds its settings table to the same two
//! (`operations_host/backend_suites/suite_host.rs`).

use std::sync::{Arc, Mutex};

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::host::events::VolumeConnection;
use cmdr_fs::volume::{InMemoryVolume, Retirement, Volume};
use cmdr_operation_log::rollback::VolumeLookup;
use cmdr_operations::testing::forward_volume_methods;

use super::smb_test_support::APP_SMB_WIDTH;
use super::suite_host::{volume_host, volumes};

/// A volume that keeps the registry's record of itself, as every server backend does.
struct ServerDouble {
    inner: Arc<InMemoryVolume>,
    retirement: Retirement,
}

forward_volume_methods!(impl Volume for ServerDouble, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn retirement(&self) -> Option<&Retirement> {
        Some(&self.retirement)
    }
});

#[test]
fn every_server_runs_at_the_width_the_app_gives_it() {
    let host = volume_host();
    let built_in = VolumeHost::detached();
    assert_eq!(host.settings().max_concurrent_operations("smb"), APP_SMB_WIDTH);
    for server in ["sftp", "webdav", "s3", "nfs"] {
        assert_eq!(
            host.settings().max_concurrent_operations(server),
            built_in.settings().max_concurrent_operations(server),
            "{server}"
        );
    }
}

/// The engine sweeps what a stopped transfer left on a share when the share arrives, and a
/// reconnect in place is an arrival.
#[test]
fn a_registered_volumes_reconnect_is_an_arrival() {
    let id = test_volume_id("suite-host-reconnect");
    volumes().register(&id, Arc::new(InMemoryVolume::new("Server")));
    let arrived = Arc::new(Mutex::new(Vec::new()));
    volumes().on_arrival({
        let (arrived, ours) = (Arc::clone(&arrived), id.clone());
        move |id| {
            // The registry is the test process's, so a neighbor's volumes arrive here too.
            if id == ours.as_str() {
                arrived.lock_ignore_poison().push(id.to_string());
            }
        }
    });

    let host = volume_host();
    host.events()
        .connection_changed(id.as_str(), VolumeConnection::Disconnected);
    assert!(arrived.lock_ignore_poison().is_empty(), "a drop is no arrival");
    host.events()
        .connection_changed(id.as_str(), VolumeConnection::Connected);
    assert_eq!(*arrived.lock_ignore_poison(), [id.as_str()]);

    volumes().unregister(id.as_str());
}

/// A server volume's watcher and reconnect loop run until the registry retires it.
#[test]
fn a_volume_that_leaves_the_registry_is_retired() {
    let id = test_volume_id("suite-host-retired");
    let server = Arc::new(ServerDouble {
        inner: Arc::new(InMemoryVolume::new("Server")),
        retirement: Retirement::new(),
    });
    volumes().register(&id, Arc::clone(&server) as Arc<dyn Volume>);
    assert!(!server.retirement.is_retired());

    volumes().unregister(id.as_str());

    assert!(server.retirement.is_retired());
    assert!(volumes().get(id.as_str()).is_none());
}

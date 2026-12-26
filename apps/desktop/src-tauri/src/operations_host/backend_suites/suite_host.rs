//! The app as the shared scenarios' host: its one engine, its real volume registry, and
//! its `VolumeHost`. The scenarios live in `crates/cmdr-operations/tests/backend_suites/`,
//! whose own `suite_host` answers the same names from doubles.

pub(crate) use crate::operations_host::{
    app_engine as suite_engine, test_engine_journaling_into as engine_journaling_into,
};
pub(crate) use crate::volume_host::host as volume_host;
pub(crate) use crate::volume_registry::get_volume_manager as volumes;

use crate::host_wiring::operations::AppOperationVolumes;

/// What an undo looks its volumes up in: the app's own answers.
pub(crate) fn volume_lookup() -> &'static AppOperationVolumes {
    &AppOperationVolumes
}

#[cfg(test)]
mod tests {
    use cmdr_fs::volume::host::VolumeHost;

    use super::super::smb_test_support::APP_SMB_WIDTH;
    use super::volume_host;
    use crate::file_system::backend_settings::tests::one_writer_at_a_time;

    /// The engine's own server suites can't read the app's settings table, and some of their
    /// cells only mean something at the width a person's transfer runs at. So the widths they
    /// run at are held to the table here, and their host to those widths by its own
    /// `suite_host_test.rs`.
    #[test]
    fn the_engines_server_suites_run_at_these_widths() {
        let _turn = one_writer_at_a_time();

        let app = volume_host();
        assert_eq!(app.settings().max_concurrent_operations("smb"), APP_SMB_WIDTH);
        let built_in = VolumeHost::detached();
        for server in ["sftp", "webdav", "s3", "nfs"] {
            assert_eq!(
                app.settings().max_concurrent_operations(server),
                built_in.settings().max_concurrent_operations(server),
                "{server}: the suites take `cmdr-fs`' built-in width",
            );
        }
    }
}

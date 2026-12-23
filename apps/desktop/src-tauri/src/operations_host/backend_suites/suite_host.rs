//! The app as the shared scenarios' host: its one engine, its real volume registry, and
//! its `VolumeHost`. The scenarios live in `crates/cmdr-operations/tests/backend_suites/`,
//! whose own `suite_host` answers the same names from doubles.

pub(crate) use crate::file_system::volume::manager::get_volume_manager as volumes;
pub(crate) use crate::operations_host::{
    app_engine as suite_engine, test_engine_journaling_into as engine_journaling_into,
};
pub(crate) use crate::volume_host::host as volume_host;

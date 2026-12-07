//! macOS: `statfs`'s `f_mntfromname`, through `mount_source`.

pub(crate) use super::mount_source::identity_from_statfs;

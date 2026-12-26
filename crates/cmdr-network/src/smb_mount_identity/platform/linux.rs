//! Linux: `/proc/mounts` or a GVFS share folder's name, through `mount_source`.

pub(crate) use super::mount_source::identity_from_statfs;

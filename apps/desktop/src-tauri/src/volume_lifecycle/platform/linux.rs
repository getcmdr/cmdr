//! Linux: the mount-table and GVFS watchers, which live in `volumes`: `network` asks the GVFS one
//! about a share it's connecting to (`volumes::let_go_if_unmounted`), and no index stop hangs off
//! either.

pub(crate) use crate::volumes::watcher;

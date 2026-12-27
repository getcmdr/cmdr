//! What plugs this app into its hosts, at launch.
//!
//! Each host is split in two. The handle everyone calls (`listing_host::listings()`,
//! `operations_host::operations()`, `index_host::index()`, `visits_host::visits()`, `volume_host::host()`, `network_host::network()`,
//! `volume_registry`'s routes)
//! sits low and names no other part of the app. The wiring that builds it, naming
//! whoever answers each question, is here, and hands it over in an `install` that
//! `lib.rs` calls in `setup()` (`volume_routes` and `file_tools`: before the app is built).
//!
//! ❌ Nothing but `lib.rs` uses this module, and `ipc.rs` for the listing events it
//! registers: a caller here would tie the whole app to itself again. Test code may.

pub(crate) mod agent;
pub(crate) mod drives;
pub(crate) mod file_tools;
pub(crate) mod index;
pub(crate) mod listing;
pub(crate) mod network;
pub(crate) mod operations;
pub(crate) mod panes;
pub(crate) mod tools;
pub(crate) mod visits;
pub(crate) mod volume_routes;
pub(crate) mod volumes;

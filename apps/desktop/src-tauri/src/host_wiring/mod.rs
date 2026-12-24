//! What plugs this app into its hosts, at launch.
//!
//! Each host is split in two. The handle everyone calls (`index_host::index()`, `volume_host::host()`)
//! sits low and names no other part of the app. The wiring that builds it, naming
//! whoever answers each question, is here, and hands it over in an `install` that
//! `lib.rs` calls in `setup()`.
//!
//! ❌ Nothing but `lib.rs` uses this module: a caller here would tie the whole app
//! to itself again. Test code may.

pub(crate) mod index;
pub(crate) mod volumes;

//! Windows: a named pipe per data dir (`listener.rs`), and who's on it (`peer.rs`).

mod listener;
mod peer;

pub(crate) use listener::{Bound, bind, serve, socket_file};

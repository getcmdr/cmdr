//! What the SMB suites reach the fixture containers through.
//!
//! The fixtures themselves are `cmdr_smb::volume::testing`, shared with the
//! backend's own suites so both sides seed, clean up, and hash the same way. The
//! one thing that differs across the seam is the host: a backend test wants a
//! `VolumeHost` that answers nothing, and a suite wants the one its engine runs
//! under (`suite_host.rs`). The app compiles this file too, over its real wiring,
//! so its listing cache, index, and activity tracker see what the share reports.

pub(crate) use cmdr_smb::volume::testing::*;

// The vocabulary every SMB suite speaks, re-exported so one glob covers it
// instead of the same eight lines at the top of nine files.
pub(crate) use std::path::{Path, PathBuf};
pub(crate) use std::sync::Arc;
pub(crate) use std::sync::atomic::Ordering;
pub(crate) use std::time::Duration;

pub(crate) use cmdr_fs::volume::{Volume, VolumeError, VolumeReadStream};

use super::network_transfer_test_support::place_on;
use cmdr_smb::volume::SmbVolume;

/// How many operations the app runs at once on an SMB volume until the person moves the
/// setting. The engine's suites run at it (`suite_host.rs`), since some of their cells need
/// a window this wide. The app compiles this file too and holds it to its own setting
/// (`operations_host/backend_suites/suite_host.rs`).
pub(crate) const APP_SMB_WIDTH: usize = 10;

/// Connects to the fixture container's `public` share, wired to this suite's host.
///
/// Shadows the crate's detached-host builder of the same name, so a suite on
/// this side gets its host's wiring by writing what it always wrote.
pub(crate) async fn make_docker_volume() -> SmbVolume {
    make_docker_volume_with_host(super::suite_host::volume_host()).await
}

/// A live share and a scratch directory of its own on it, already created, in
/// the shape the backend-blind `network_*_test_support.rs` scenarios take. They
/// take the directory away themselves.
pub(crate) async fn fixture() -> (Arc<dyn Volume>, PathBuf) {
    let volume = make_docker_volume().await;
    let base = test_dir_name();
    ensure_clean(&volume, &base).await;
    volume
        .create_directory(&place_on(&volume, Path::new(&base)))
        .await
        .expect("the scratch dir on the share");
    (Arc::new(volume), PathBuf::from(base))
}

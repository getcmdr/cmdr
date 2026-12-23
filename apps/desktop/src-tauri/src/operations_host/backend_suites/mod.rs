//! The transfer cells that need this app around the engine, and the scenarios they borrow.
//!
//! Every SMB, NFS, SFTP, WebDAV, and S3 transfer suite is the engine's, in
//! `crates/cmdr-operations/tests/backend_suites/`. What stays here asserts on something only the app has:
//!
//! - a phone: virtual MTP and the ADB fake, dialed through the app's own device
//!   providers, with its downloads watcher and its drive index
//! - the volume registry's routing: a path inside a `.zip` on a server
//! - the SMB upgrade's hand-over, the S3 cost estimate, and the viewer's media path
//!
//! A new server cell goes to the engine's suites unless it does too.
//! ❗ One with a Docker fixture keeps its backend's name prefix, which is how the
//! integration lane finds it (`scripts/check/checks/fixture-lane-coverage.go`).
//! Why each stays: `../DETAILS.md` § "Backend suites".

// The app's engine, registry, and volume host, under the names the borrowed files use.
#[cfg(any(target_os = "macos", target_os = "linux"))] // Only the borrowed files below reach it.
mod suite_host;

// The engine's scenarios and fixture wiring, compiled here a second time by path, so a
// cell of the app's proves the same claim in the same words. A crate can't share its test
// files any other way without putting them in a build that ships them.
#[cfg(any(target_os = "macos", target_os = "linux"))] // Its cells run on these two (Docker, phones).
#[allow(dead_code, unused_imports, reason = "the engine's suites use the rest of this file")]
#[path = "../../../../../../crates/cmdr-operations/tests/backend_suites/network_archive_test_support.rs"]
mod network_archive_test_support;
#[cfg(any(target_os = "macos", target_os = "linux"))] // Its cells run on these two (Docker, phones).
#[allow(dead_code, unused_imports, reason = "the engine's suites use the rest of this file")]
#[path = "../../../../../../crates/cmdr-operations/tests/backend_suites/network_dates_test_support.rs"]
mod network_dates_test_support;
#[cfg(any(target_os = "macos", target_os = "linux"))] // Its cells run on these two (Docker, phones).
#[allow(dead_code, unused_imports, reason = "the engine's suites use the rest of this file")]
#[path = "../../../../../../crates/cmdr-operations/tests/backend_suites/network_gated_source_test_support.rs"]
mod network_gated_source_test_support;
#[cfg(any(target_os = "macos", target_os = "linux"))] // Its cells run on these two (Docker, phones).
#[allow(dead_code, unused_imports, reason = "the engine's suites use the rest of this file")]
#[path = "../../../../../../crates/cmdr-operations/tests/backend_suites/network_look_alike_test_support.rs"]
mod network_look_alike_test_support;
#[cfg(any(target_os = "macos", target_os = "linux"))] // Its cells run on these two (Docker, phones).
#[allow(dead_code, unused_imports, reason = "the engine's suites use the rest of this file")]
#[path = "../../../../../../crates/cmdr-operations/tests/backend_suites/network_named_leaves_test_support.rs"]
mod network_named_leaves_test_support;
#[cfg(any(target_os = "macos", target_os = "linux"))] // Its cells run on these two (Docker, phones).
#[allow(dead_code, unused_imports, reason = "the engine's suites use the rest of this file")]
#[path = "../../../../../../crates/cmdr-operations/tests/backend_suites/network_safety_test_support.rs"]
mod network_safety_test_support;
#[cfg(any(target_os = "macos", target_os = "linux"))] // Its cells run on these two (Docker, phones).
#[allow(dead_code, unused_imports, reason = "the engine's suites use the rest of this file")]
#[path = "../../../../../../crates/cmdr-operations/tests/backend_suites/network_semantics_test_support.rs"]
mod network_semantics_test_support;
#[cfg(any(target_os = "macos", target_os = "linux"))] // Its cells run on these two (Docker, phones).
#[allow(dead_code, unused_imports, reason = "the engine's suites use the rest of this file")]
#[path = "../../../../../../crates/cmdr-operations/tests/backend_suites/network_transfer_test_support.rs"]
mod network_transfer_test_support;
#[cfg(any(target_os = "macos", target_os = "linux"))] // Its cells run on these two (Docker, phones).
#[allow(dead_code, unused_imports, reason = "the engine's suites use the rest of this file")]
#[path = "../../../../../../crates/cmdr-operations/tests/backend_suites/nfs_test_support.rs"]
mod nfs_test_support;
#[cfg(any(target_os = "macos", target_os = "linux"))] // Its cells run on these two (Docker, phones).
#[allow(dead_code, unused_imports, reason = "the engine's suites use the rest of this file")]
#[path = "../../../../../../crates/cmdr-operations/tests/backend_suites/s3_live_matrix_test_support.rs"]
mod s3_live_matrix_test_support;
#[cfg(any(target_os = "macos", target_os = "linux"))] // Its cells run on these two (Docker, phones).
#[allow(dead_code, unused_imports, reason = "the engine's suites use the rest of this file")]
#[path = "../../../../../../crates/cmdr-operations/tests/backend_suites/sftp_test_support.rs"]
mod sftp_test_support;
#[cfg(any(target_os = "macos", target_os = "linux"))] // Its cells run on these two (Docker, phones).
#[allow(dead_code, unused_imports, reason = "the engine's suites use the rest of this file")]
#[path = "../../../../../../crates/cmdr-operations/tests/backend_suites/smb_test_support.rs"]
pub(crate) mod smb_test_support;
#[cfg(any(target_os = "macos", target_os = "linux"))] // Its cells run on these two (Docker, phones).
#[allow(dead_code, unused_imports, reason = "the engine's suites use the rest of this file")]
#[path = "../../../../../../crates/cmdr-operations/tests/backend_suites/webdav_test_support.rs"]
mod webdav_test_support;

// A picture, a HEIC, and a PDF on each live server, through the viewer's media path.
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod viewer_media_integration_test;
// Archives on a live server, where the registry's routing is what's under test.
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod archive_routing_integration_test;
// The requests a bucket gets against what the transfer dialog estimates.
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod s3_cost_integration_test;
// A running copy survives an SMB upgrade replacing the volume it writes to.
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod smb_replaced_volume_test;

// Real copies, a move, a delete, and a mkdir between local disk and a phone over
// ADB, against the crate's fake server, through the app's own write operations.
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod adb_transfer_test;
// A phone's drive index end to end: the scan over the fake server, a Cmdr copy
// and delete patching it, an unplug mid-scan, and another phone's path kept out.
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod adb_index_test;
// What a copy of many small files onto a phone costs in device round trips.
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod adb_small_files_test;

// Archive browsing and remote editing over a virtual MTP device: the archive
// routing is this app's, so the cell sits with the pipeline it asserts on rather
// than with the backend. The MTP twin of `smb_archive_integration_test`.
#[cfg(all(any(target_os = "macos", target_os = "linux"), feature = "virtual-mtp"))]
mod mtp_archive_test;
// "A copy keeps the source's date" onto and off a virtual MTP device.
#[cfg(all(any(target_os = "macos", target_os = "linux"), feature = "virtual-mtp"))]
mod mtp_dates_test;
// Each item under its own name, onto and within a virtual MTP device, then undone.
#[cfg(all(any(target_os = "macos", target_os = "linux"), feature = "virtual-mtp"))]
mod mtp_named_leaves_test;
// Two same-named items in a device folder, copied off: both land.
#[cfg(all(any(target_os = "macos", target_os = "linux"), feature = "virtual-mtp"))]
mod mtp_twins_test;
// A same-volume rename-merge's Skip against a device-shaped backend, which is
// the one that could quietly stop refusing to delete a non-empty folder.
#[cfg(feature = "virtual-mtp")]
mod rename_merge_mtp_tests;

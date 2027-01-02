//! The write engine against live servers: every SMB, NFS, SFTP, WebDAV, and S3 transfer
//! cell, over the backend crates and the Docker fixture stacks, with no app around them.
//!
//! A test target of its own, so the crate's unit tests build without these files and an
//! engine edit runs them without building the app:
//! `cargo nextest run -p cmdr-operations --test backend_suites --run-ignored all <name>`.
//!
//! The `network_*_test_support.rs` files hold the scenarios, written once against
//! `dyn Volume`. The `<backend>_*_test.rs` files are thin cells that dial one backend's
//! fixture and hand the live volume to a scenario. ❗ The cells stay per backend because
//! the integration lane selects them by name prefix (`smb_integration_`,
//! `sftp_integration_`, `webdav_integration_`, `s3_integration_`, `nfs_integration_`:
//! `scripts/check/checks/fixture-lane-coverage.go`). The app compiles some of these files
//! too, for its phone cells (`apps/desktop/src-tauri/src/operations_host/backend_suites/mod.rs`).
//! Which scenario runs on which backend, and why any is skipped: `DETAILS.md` § "The
//! backend suites".

// The Docker fixture stacks run on Linux and macOS only.
#![cfg(any(target_os = "macos", target_os = "linux"))]
// `clippy.toml` refuses an ambient spawn in the engine; a test drives it from tasks of
// its own, as a host does.
#![allow(
    clippy::disallowed_methods,
    reason = "tests drive the engine from their own threads and tasks, as a host would"
)]

// The engine, registry, and volume host every cell runs under, and what holds their answers
// to the app's.
mod suite_host;
mod suite_host_test;

// The sources the cancel scenarios hold still at a chunk boundary.
mod network_gated_source_test_support;
// The transfer scenarios every backend shares.
mod network_transfer_test_support;
// Merges, moves, safety, look-alikes, archives: every server backend drives these.
mod network_archive_test_support;
mod network_look_alike_test_support;
mod network_move_drift_test_support;
mod network_safety_test_support;
mod network_semantics_test_support;
// A mirror that swaps a folder and a file, finished and stopped partway.
mod network_mirror_test_support;
// Filing onto a server, each item under its own name, then undone.
mod network_named_leaves_test_support;
// An edited file saved back to a server, undone, canceled, and cut off.
mod network_save_back_server_test_support;
mod network_save_back_test_support;
// "A copy keeps the source's date", onto a server and off it, for every backend.
mod network_dates_test_support;

// The date scenarios against the in-memory double: the engine's half of
// "a copy keeps the source's date", green whatever the network backends do.
mod in_memory_dates_test;

// SFTP.
mod sftp_archive_integration_test;
mod sftp_look_alike_test;
mod sftp_raw_names_test;
mod sftp_save_back_test;
mod sftp_test_support;
mod sftp_transfer_integration_test;
mod sftp_transfer_safety_test;
mod sftp_transfer_semantics_test;

// SMB. All Docker-gated and named for the lane, except the soak and stress loops,
// which are opt-in by hand. The backend's own white-box suites live in `cmdr-smb`.
mod smb_access_test;
mod smb_archive_integration_test;
// Hidden and Locked onto and off a share: the local half needs macOS's flags.
#[cfg(target_os = "macos")]
mod smb_flags_test;
mod smb_full_concurrency_test;
mod smb_look_alike_test;
mod smb_save_back_test;
// Finder tags and other xattrs onto and off a share: the local half writes `com.apple.*` xattrs.
#[cfg(target_os = "macos")]
mod smb_xattrs_test;
// A copy that loses the network mid-transfer waits for it (`#398`), through a
// proxy of the test's own so the shared stack is never touched.
mod outage_proxy_test_support;
mod smb_outage_test;
// A share that stops answering for longer than smb2's own deadline, and then goes
// on over the same connection (`#2119`).
mod smb_silent_server_test;
// What a small upload leaves at its final name when it's cut off, refused, or cut short,
// against `cmdr-smb`'s in-memory server: no Docker.
mod smb_small_upload_test;
// A move over a file inside one share, cut off on either side of its one rename: same server.
mod smb_same_share_move_test;
mod smb_soak_test;
mod smb_stream_write_integration_test;
mod smb_stress_test;
mod smb_test_support;
mod smb_transfer_safety_test;
mod smb_transfer_semantics_test;
// Measurement harnesses for the volume copy over SMB, `#[ignore]`d and run by
// hand: a NAS baseline and a concurrency-window sweep.
mod copy_bench;
mod copy_concurrency_bench;
// What the delete after "Move into the archive" costs on SMB, SFTP, and WebDAV, run by hand.
mod packed_delete_bench;
// How long a delete on SFTP takes, by how many files go at once and the distance, run by hand.
mod overlapping_delete_bench;

// NFS, on the knfsd fixture.
mod nfs_save_back_test;
mod nfs_test_support;
mod nfs_transfer_integration_test;
mod nfs_transfer_safety_test;
mod nfs_transfer_semantics_test;

// S3: copies onto, off, and between buckets; renames that run as moves, and
// copies inside one account; the shared semantics and safety scenarios. Every
// scenario takes an `S3Target`, so `s3_live_engine_test` runs the same bodies
// against real accounts (skipped unless `CMDR_S3_LIVE=1`).
mod s3_engine_integration_test;
mod s3_live_engine_test;
mod s3_live_matrix_test_support;
mod s3_rename_integration_test;
mod s3_save_back_test;
mod s3_transfer_integration_test;
mod s3_transfer_safety_test;
mod s3_transfer_semantics_test;

// WebDAV.
mod webdav_archive_integration_test;
// A download whose body is cut mid-way, paused or not, against a server of the test's own: no Docker.
mod webdav_cut_download_test;
mod webdav_look_alike_test;
mod webdav_pause_test;
mod webdav_refusal_test;
mod webdav_refusing_proxy_test_support;
mod webdav_save_back_test;
mod webdav_test_support;
mod webdav_transfer_integration_test;
mod webdav_transfer_safety_test;
mod webdav_transfer_semantics_test;
mod webdav_wire_cost_test;

// Copy, move, and compress between every pair of drive types, phones and servers alike.
mod transfer_table;

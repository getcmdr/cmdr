//! Orchestration: how a per-volume index is born, lives, transitions, and dies.
//!
//! - [`state`]: the `INDEX_REGISTRY` and the `IndexPhase` machine, with a job per
//!   file under `state/` (start, teardown, scan control, queries, the freshness
//!   bridge, the failure supervisor) re-exported from `state` itself. The
//!   authority for WHICH volumes are indexed and each volume's lifecycle.
//! - [`manager`]: `IndexManager`, the per-volume coordinator + the LOCAL scan
//!   dispatch, with its SMB/MTP `Volume`-trait scan path in
//!   `manager/network_scan.rs`. [`scan_completion`]: the post-scan handler.
//! - [`freshness`]: the Fresh/Stale/Scanning transition table.
//! - [`signals`]: `VolumeSignals`, the handles a volume's registry instance and its
//!   manager share, and `apply_freshness_event_on`, the transition fired on them.
//!   Registry-free, so a caller holding one needs no `state` import.
//! - [`failure`]: the fatal-storage-error Failed state.
//! - [`lifecycle_bus`]: the neutral registration / dirs-changed event bus.
//! - [`master`]: the master drive-indexing switch and how it overrides per-drive
//!   intent. Every start/resume path passes through its gate.
//! - [`progress_reporter`]: the 500 ms scan-progress + partial-aggregation pump
//!   both scan paths spawn alongside their scan. [`partial_agg`]: its pure
//!   send-decision and hot-path collection. [`scan_pulse`]: the once-a-minute log
//!   line a whole-volume local walk gets on that same tick.
//! - [`rescan_request`]: what a scan start answers when it can't run, and the one
//!   walk a volume remembers it owes.
//! - [`tag_pass`]: reads every row's Finder tags once a scan is done, at low priority.
//! - [`completion_retry`]: the in-memory per-volume backoff that offers a first
//!   index another pass when it stopped with ground still on its frontier.

pub(crate) mod completion_retry;
pub(crate) mod cover;
pub(crate) mod failure;
pub mod freshness;
pub(crate) mod lifecycle_bus;
pub(crate) mod manager;
pub mod master;
pub(crate) mod partial_agg;
/// A throwaway measurement harness over the real boot volume, comparing today's
/// bulk build against stitch-plus-phased cover walks. `#[ignore]`d; it prints
/// numbers, it asserts nothing about the product.
///
/// macOS-gated because it IS a macOS measurement: its memory sampler calls
/// `cmdr_fs::process_memory::query_basic_info`, which exists on macOS alone, and the
/// tree it reads is a macOS home (`~/Library/CloudStorage`, `~/Movies`). Without the
/// gate the whole crate's test target fails to build on Linux.
#[cfg(all(test, target_os = "macos"))]
mod phased_bench;
pub(crate) mod phases;
pub(crate) mod progress_reporter;
pub(crate) mod rescan_request;
pub(crate) mod scan_completion;
pub(crate) mod scan_pulse;
pub(crate) mod signals;
pub(crate) mod state;
pub(crate) mod steps_ahead;
mod tag_pass;

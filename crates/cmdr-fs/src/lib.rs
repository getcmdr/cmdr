//! Filesystem vocabulary and host primitives shared across Cmdr.
//!
//! This crate holds the leaf types every layer of Cmdr speaks in — the `Volume`
//! trait and the data it exchanges, `FileEntry`, the typed error classification —
//! plus the handful of host primitives (thread QoS, process memory, poison-free
//! locking) that a background worker needs and can't sensibly be injected.
//!
//! It knows nothing about Tauri, the index, or any storage backend. Real-storage
//! backends (local, SMB, MTP, archive) live in the app; the only implementation
//! here is [`volume::InMemoryVolume`], which needs no host at all.
//!
//! The lint set this crate is held to lives in the workspace root's
//! `[workspace.lints]`, opted into by `Cargo.toml`'s `lints.workspace = true`.
//! `unused_crate_dependencies` can't go with them (it's judged per compilation
//! unit, so as a package-wide flag every test target would report unused externs
//! for deps only the lib uses), and `missing_docs` is set here because it's this
//! crate's own contract, not the workspace's.
#![warn(unused_crate_dependencies)]
#![deny(missing_docs)]
// `clippy.toml` refuses direct clock and timer reads (the browser build traps on
// them); a test drives paused tokio clocks and real ones of its own, as a host does.
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        reason = "tests drive their own clocks and timers, as a host would"
    )
)]

// An unknown target is one outside macOS, Linux, Windows (`cmdr_host`, set by `build.rs`
// through `cmdr-platform-cfg`), and the browser build. `docs/guides/platform-seams.md`.
#[cfg(not(any(cmdr_host, target_family = "wasm")))]
compile_error!("Cmdr builds for macOS, Linux, Windows, and the browser only; see docs/guides/platform-seams.md");

// Linked only for its `wasm-bindgen` host exports, which the browser SQLite imports
// (`Cargo.toml` says why); nothing here names it.
#[cfg(target_family = "wasm")]
use sqlite_wasm_rs as _;

pub mod app_path;
pub mod apple_double;
pub mod archive_format;
#[cfg(target_os = "macos")]
pub mod attr_buf;
pub mod benchmark;
pub mod byte_size;
pub mod clone_file;
pub mod cloud_files;
pub mod cloud_provider;
pub mod copy_filter;
pub mod deadline;
pub mod dir_read;
pub mod disk;
pub mod durable;
pub mod entry;
pub mod error_detail;
pub mod extra_streams;
pub mod file_extension;
pub mod file_identity;
pub mod file_provider;
pub mod filesystem_kind;
pub mod finder_automation;
pub mod finder_tags;
pub mod firmlinks;
pub mod git_meta;
pub mod go_to_name;
pub mod go_to_path;
pub mod held_folder;
pub mod icons;
pub mod ignore_poison;
pub mod link_refusal;
pub mod listed_once;
pub mod location;
pub mod log_detail;
pub mod log_error;
pub mod log_json;
pub mod log_private;
pub mod log_rollup;
pub mod os_junk_files;
// The browser build (`wasm32`, `crates/cmdr-demo`) maps no files, so
// this one is host-only. `DETAILS.md` § "The browser build".
#[cfg(cmdr_host)]
pub mod mapped_file_faults;
pub mod metadata;
// Host-only: the browser has no mounts.
#[cfg(cmdr_host)]
pub mod mount_layout;
pub mod name_filter;
pub mod name_fold;
pub mod native_text;
pub mod numbered_names;
// Host-only: the browser has no process limits.
#[cfg(cmdr_host)]
pub mod open_file_limit;
pub mod os_error;
pub mod path_completion;
pub mod path_hash;
pub mod path_locations;
pub mod physical_walk;
pub mod platform_capabilities;
pub mod pluralize;
pub mod private_file;
pub mod process_cpu;
pub mod process_memory;
pub mod restic_meta;
pub mod restic_view;
pub mod rt;
pub mod server_meta;
pub mod share_list;
pub mod share_meta;
pub mod sqlite_util;
pub mod staging;
pub mod system_dirs;
pub mod tcc_paths;
pub mod thread_cpu;
pub mod thread_qos;
pub mod tilde;
// The exact timestamp bytes every store, report, and log line is written with.
pub mod timestamps;
pub mod twin_path;
pub mod typed_destination;
pub mod typed_path;
#[cfg(cmdr_host)]
pub mod typed_path_host;
pub mod utility_pool;
pub mod validation;
pub mod volume;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

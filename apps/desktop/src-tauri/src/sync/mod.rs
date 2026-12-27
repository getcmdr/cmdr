//! The app's host for Synchronize folders (⌥⇧F5, #871), whose comparison, plan,
//! guards, presets, and grid are `crates/cmdr-sync` and whose run is the write
//! engine's `Operations::start_sync`: the dialog's sessions (`session`), each
//! side's facts (`facts`), the plan as the engine's steps (`steps`), the presets
//! file (`preset_store`), the dialog's last settings (`last_settings`), a keepless one-shot comparison for a tool (`oneshot`), the
//! two-folder walk both share (`walk`), and the wire answers and events (`wire`). The IPC is
//! `commands/sync.rs`. See `DETAILS.md`.

pub(crate) mod app;
pub(crate) mod error;
pub(crate) mod facts;
pub(crate) mod last_settings;
pub(crate) mod oneshot;
pub(crate) mod preset_store;
pub(crate) mod session;
pub(crate) mod steps;
pub(crate) mod walk;
pub(crate) mod wire;

#[cfg(test)]
mod accepted_removals_test;
#[cfg(test)]
mod archive_run_test;
#[cfg(test)]
mod last_settings_test;
#[cfg(all(test, unix))] // Real symlinks through the local disk.
mod one_drive_link_test;
#[cfg(test)]
mod preset_store_test;
#[cfg(test)]
mod provenance_test;
#[cfg(test)]
mod run_test;
#[cfg(test)]
mod session_test;
#[cfg(test)]
mod steps_test;
#[cfg(test)]
pub(crate) mod test_support;

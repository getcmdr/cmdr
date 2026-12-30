//! Tauri commands module.

pub mod agent;
pub mod analytics;
pub mod beta_signup;
pub mod child_window_state;
pub mod clipboard;
pub(crate) mod clipboard_rest;
pub mod confirm_dialog;
pub mod crash_reporter;
pub mod data_wipe;
// The macOS Dock. macOS only, mechanism and all (`../dock/`); no other platform has one to pin to.
#[cfg(target_os = "macos")]
pub mod dock;
pub mod e2e;
pub mod eject;
pub mod error_reporter;
pub mod favorites;
pub mod feedback;
pub mod file_actions;
pub mod file_compare;
pub mod file_system;
pub mod file_viewer;
pub mod fkey_mode;
pub mod font_metrics;
pub mod go_to_path;
pub mod icons;
pub mod importance;
pub mod indexing;
pub mod known_dialogs;
pub mod licensing;
pub mod logging;
pub mod mcp;
pub mod media_index;
#[cfg(target_os = "macos")]
pub mod memory_diagnostics;
pub mod menu;
pub mod menu_in_page;
pub mod menu_state;
pub mod mtp;
pub mod multi_rename;
// The frontend's one door from native path text (drops, pickers) to app text.
pub mod native_paths;
pub mod network;
pub mod nfs;
// Cmdr's own "open with this app" rules (`crates/cmdr-file-tools/src/open_rules/`).
pub mod open_rules;
pub mod operation_log;
pub mod platform;
pub mod quick_look;
pub mod refused_proxy;
pub mod remote_edit;
pub mod rename;
pub mod restricted_paths;
pub mod search;
pub mod security_log;
pub mod selection;
// "Open with"'s remembered "Send to" apps (`crates/cmdr-file-tools/src/send_to/`), and the pane's
// own "Open with" menu over them.
pub mod send_to;
pub mod state_recovery;
// `Cmdr > Services` has no counterpart off macOS, so there's no stub either: the
// frontend's wrapper no-ops elsewhere (`tauri-commands/app-state.ts`).
pub mod s3;
#[cfg(target_os = "macos")]
pub mod services_menu;
pub mod settings;
pub mod settings_file;
pub mod share_link;
// The protocol-agnostic server family, over the per-protocol wiring.
pub mod servers;
pub mod sftp;
pub mod smb_diagnostics;
// Synchronize folders (⌘S): the dialog's sessions and presets.
pub mod sync;
pub mod sync_status; // Has both macOS and non-macOS implementations
pub mod tool_ask;
pub mod usage;
pub mod viewer_stepping;
pub mod volume_sign_in; // Backend-neutral sign-in commands
pub mod volumes;
pub mod webdav;
pub mod whats_new;
pub mod window_ordering;
// "Use the password macOS saved": the one file that says a person asked for it.
pub mod system_saved_password;
// The command edge's door for a path the frontend sends (`from_wire`).
pub(crate) mod wire_path;

#[cfg(test)]
mod menu_popup_tests;
#[cfg(test)]
mod wire_shape_tests;

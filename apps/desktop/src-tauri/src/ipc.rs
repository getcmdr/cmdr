//! Type-safe IPC: typed Rust↔TS bindings for tauri commands and events via tauri-specta.
//!
//! See [`apps/desktop/src/lib/ipc/CLAUDE.md`](../../../src/lib/ipc/CLAUDE.md) for the
//! frontend side and the migration recipe. The convention is documented in
//! `AGENTS.md` § "Type-safe IPC".
//!
//! ## Why
//!
//! Without typed bindings, Tauri command names are magic strings on both sides: a Rust
//! `#[tauri::command]` plus an `invoke('command_name', args)` on the frontend,
//! with no compile-time link. Renaming the Rust side silently breaks runtime
//! IPC with a generic "not allowed" error. The frontend imports typed
//! `commands.commandName(args)` from generated bindings, so command-name and
//! argument-shape mismatches surface at `pnpm check`.
//!
//! ## How
//!
//! - Each command has `#[tauri::command]` + `#[specta::specta]`.
//! - Each DTO crossing the IPC boundary has `#[derive(specta::Type)]`.
//! - [`builder()`] returns a [`tauri_specta::Builder`] holding every command and event the app
//!   exposes; [`run`](crate::run) attaches it to `tauri::Builder::default()` via
//!   `.invoke_handler(builder.invoke_handler())` and `builder.mount_events(app)` in setup.
//! - In debug builds we call `builder().export(...)` to regenerate
//!   `apps/desktop/src/lib/ipc/bindings.ts` on each launch (that's the only place the bindings are
//!   written to disk; everything else just imports them).
//!
//! ## One manifest, two expansions
//!
//! The two halves of the command surface are collected by macros that can't take the same
//! input: `specta::function::collect_functions!` takes bare paths and rejects `#[cfg(...)]`,
//! while `tauri::generate_handler![]` takes a `#[cfg(...)]` per entry but hands back an
//! opaque invoke handler nothing else can read. Both need the same commands.
//!
//! So `ipc_command_manifest!` IS the list: every command written once, grouped by the
//! `#[cfg]` predicate that decides whether the group compiles, handed to whichever consumer
//! macro asked for it. `define_command_handlers!` turns it into the runtime dispatch table;
//! `define_type_collectors!` turns it into `collect_all_types`, which feeds
//! `tauri_specta::internal::command` and so the exported `bindings.ts`. A command that
//! reaches one reaches the other, which is what stops `bindings.ts` from advertising a
//! command the invoke handler doesn't answer.
//!
//! Commands specta can't describe (generic over `R: Runtime`, streaming over a `Channel<T>`,
//! or carrying a `serde_json::Value`) sit in a group's `dispatch_only` list: registered for
//! dispatch, absent from the bindings, and reached from the frontend by raw invoke.
//!
//! A command only some OSes have still belongs in `bindings.ts`, whichever OS exports it: its
//! group's `stand_ins` list puts a signature from `ipc_stand_ins_test.rs` in its place, in test
//! builds alone.

use std::collections::HashMap;

use tauri_specta::{Builder, collect_events};

use crate::clipboard::ClipboardPasteSettled;
use crate::commands::search::SearchIndexReadyEvent;
use crate::events::drive_mapping::{DirectoryDeletedEvent, GitStateChangedPayload, VolumesEjectingChanged};
use crate::events::index_mapping::{
    AggregationProgressEvent, IndexAggregationCompleteEvent, IndexCoverageBranchEndedEvent,
    IndexCoverageBranchStartedEvent, IndexCoveragePhaseStartedEvent, IndexFreshnessChangedEvent,
    IndexMemoryWarningEvent, IndexNeedsFreshScanEvent, IndexPhaseChangedEvent, IndexReplayCompleteEvent,
    IndexReplayProgressEvent, IndexRescanNotificationEvent, IndexScanAbortedEvent, IndexScanCompleteEvent,
    IndexScanProgressEvent, IndexScanStartedEvent, MediaEnrichProgressEvent, MediaEnrichTerminalEvent,
};
use crate::events::network_mapping::{
    NetworkDiscoveryStateChanged, NetworkHostFound, NetworkHostLost, NetworkHostResolved, SmbFellBackToOsMount,
    SmbOsMountNoticeWithdrawn, VolumeConnectionChanged, VolumeReconnectRequested,
};
use crate::file_viewer::open_with_extract::{OpenWithCopyLaunched, OpenWithCopyRefused};
use crate::file_viewer::{
    CompareOpenProgress, ViewerCloudDownload, ViewerMediaLoad, ViewerPullProgress, ViewerStepped,
};
use crate::host_wiring::listing::events::{
    DirectoryDiff, ListingCancelledEvent, ListingCompleteEvent, ListingErrorEvent, ListingOpeningEvent,
    ListingProgressEvent, ListingReadCompleteEvent, ListingRespelledEvent, ListingStalledEvent,
};
use crate::licensing::{ManagedLicenseChanged, UpdateTermsChanged};
use crate::listing_index_sizes::ListingIndexSizesChanged;
use crate::managed_policy::ManagedPolicyChanged;
use crate::mtp::{MtpDeviceConnected, MtpDeviceDisconnected, MtpExclusiveAccessError, MtpPermissionError};
use crate::operations_host::{VolumesBusyChanged, wire};
use crate::proxy::RefusedProxyQueued;
use crate::reveal::{RevealDelivered, RevealNotShown, RevealTabsDropped};
use crate::search::live::events::{SearchCancelledEvent, SearchCompleteEvent, SearchErrorEvent, SearchProgressEvent};
use crate::security_notices::SecurityNoticeRaised;
use crate::settings_link::OpenSettingsLink;
use crate::space_poller::{LowDiskSpacePayload, VolumeSpaceChanged};
use crate::state_recovery::{StateRecoveryQueued, UnsavedListsChanged};
use crate::suggested_ops::SuggestionsChanged;
use crate::volume_broadcast::{
    ServerForgotten, ServerPlaceMoved, VolumeContextAction, VolumeMounted, VolumeRootChanged, VolumeUnmounted,
    VolumesChanged,
};
use cmdr_agent::chat::stream::AskCmdrTurn;
use cmdr_agent::wake::{AgentWakeStaged, AgentWakeStatus};
use cmdr_tools::propose::rename::BulkRenameCheckProgress;
// Window-management events: emit_to-targeted window lifecycle.
use crate::window_events::{
    ExecuteCommand, ForegroundOperation, FunctionKeyBarHideRequested, MouseNav, OpenErrorReport, OpenFavorite,
    PersistRestrictedSetting, QueueRowContextAction, QueueSelectAll, RevealPath, ShowSearchResultInFolder,
    TabContextAction, TagsMayHaveChanged, TagsSkipped, ViewerContextMenuAction, ViewerEditAction, ViewerHistoryAction,
    ViewerStepAction, ViewerWordWrapToggled,
};
use cmdr_tools::window_events::{
    CloseAbout, CloseAllFileViewers, CloseConfirmation, CloseFileViewer, FocusAbout, FocusConfirmation,
    FocusFileViewer, McpSettingsClose, OpenFileViewer, OpenSettings,
};
// AI + system/misc events.
use crate::ai::{
    AiExtracting, AiInstallComplete, AiInstalling, AiServerDown, AiServerReady, AiStarting, AiVerifying,
    DownloadProgress,
};
use crate::downloads::global_shortcut::GlobalShortcutFired;
use crate::downloads::watcher::DownloadDetectedEvent;
use crate::drop_in::events::{DragPayloadKindEvent, PromiseDropFailed, PromiseDropReady, PromiseDropStarted};
use crate::error_reporter::auto_dispatcher::ErrorReportAutoSent;
use crate::menu::{
    DateSortMenuPick, FolderSortMenuPick, FullColumnsPick, MediaIndexFolderChoice, MediaIndexFolderExclusion, MenuSort,
    SettingsChanged, ViewModeChanged,
};
use crate::quick_look::{QuickLookClosed, QuickLookKeyEvent};
use crate::quit::{QuitCalledOff, QuitRequested, QuitWaitsForUploads};
use crate::remote_edit::wire::{RemoteEditListRequested, RemoteEditNotice, RemoteEditOpenEnded, RemoteEditsChanged};
use crate::restricted_paths::RestrictedPathsChangedPayload;
use crate::system_events::{
    AccentColorChanged, DisplayAccessibilityChanged, DragImageSize, DragModifiers, DragOutEnded, GlassTintChanged,
    MenuBarRebuilt, NativeDragDrop, OsLocalesChanged, SessionCompleteEvent, SessionStartedEvent, SystemTextSizeChanged,
};

/// Every IPC command the app exposes, written once, grouped by the `#[cfg]` predicate that
/// decides whether that group compiles. Hands the whole list to a consumer macro; see the
/// module docs for why both consumers have to read the same list.
///
/// Inside a group:
///
/// - `typed:` commands specta can describe. They reach the runtime dispatch table AND
///   `bindings.ts`. `typed unless cfg(<predicate>)` still dispatches them, but holds them
///   back from the bindings under that predicate.
/// - `dispatch_only:` commands the invoke handler answers but specta can't describe. Each
///   one's comment says why.
/// - `stand_ins:` a group behind an OS `#[cfg]` names each `typed` command here too, in the same
///   order. Where the group doesn't compile, a TEST build collects the signatures of that name
///   from `ipc_stand_ins_test.rs` instead, so every OS exports the same `bindings.ts`. Dispatch never
///   reads this list.
///
/// Group order (and order within a group) is the order commands land in `bindings.ts`, so
/// moving a line rewrites the generated file. Add a new command at the end of its list, and
/// regenerate with `pnpm bindings:regen`.
macro_rules! ipc_command_manifest {
    ($consumer:ident) => {
        $consumer! {
            // Every target.
            cfg(all()) {
                typed: [
                    crate::commands::file_system::list_directory_start_streaming,
                    crate::commands::file_system::cancel_listing,
                    crate::commands::file_system::list_directory_end,
                    crate::commands::file_system::keep_listings_alive,
                    crate::commands::file_system::set_listing_include_hidden,
                    crate::commands::file_system::set_listing_name_filter,
                    crate::commands::file_system::refresh_listing,
                    crate::commands::file_system::get_file_range,
                    crate::commands::file_system::get_file_at,
                    crate::commands::file_system::get_file_beside,
                    crate::commands::file_system::get_archive_set_first_part,
                    crate::commands::file_system::archive_writability,
                    crate::commands::file_system::is_plain_folder,
                    crate::commands::file_system::probe_sfx_archive,
                    crate::commands::file_system::cancel_sfx_probe,
                    crate::commands::file_system::get_selection_entries,
                    crate::commands::file_system::get_selection_snapshot,
                    crate::commands::file_system::get_delete_selection,
                    crate::commands::file_system::get_attributes_summary,
                    crate::commands::file_system::cancel_attributes_summary,
                    crate::commands::file_system::change_attributes,
                    crate::commands::file_system::get_brief_column_text_widths,
                    crate::commands::file_system::find_file_index,
                    crate::commands::file_system::find_path_index,
                    crate::commands::file_system::compare_directories,
                    crate::commands::file_system::count_folder_sizes,
                    crate::commands::file_system::cancel_folder_size_count,
                    crate::commands::file_system::find_file_indices,
                    crate::commands::file_system::find_first_fuzzy_match,
                    crate::commands::file_system::resort_listing,
                    crate::commands::file_system::set_listing_wants,
                    crate::commands::file_system::get_listing_tags,
                    crate::commands::file_system::get_path_limits,
                    crate::commands::file_system::get_home_folder,
                    crate::commands::native_paths::app_paths_from_native,
                    crate::commands::file_system::get_name_rules,
                    crate::commands::file_system::find_stream_left_behind,
                    crate::commands::file_system::enrich_tags,
                    crate::commands::file_system::enrich_packages,
                    crate::commands::file_system::read_tags,
                    crate::commands::file_system::toggle_tags,
                    crate::commands::file_system::get_tags_on_selection,
                    crate::commands::file_system::edit_tags,
                    crate::commands::file_system::get_tag_suggestions,
                    crate::commands::file_system::get_system_tag_color_names,
                    crate::commands::file_system::count_tag_rename,
                    crate::commands::file_system::cancel_tag_rename_count,
                    crate::commands::file_system::start_tag_rename,
                    crate::commands::file_system::path_exists,
                    crate::commands::file_system::destination_exists,
                    crate::commands::file_system::free_archive_path,
                    crate::commands::file_system::stat_paths_kinds,
                    crate::commands::file_system::link_target_is_dir,
                    crate::commands::file_system::stored_spellings,
                    crate::commands::file_system::edited_destination,
                    crate::commands::file_system::create_directory,
                    crate::commands::file_system::create_file,
                    crate::commands::file_system::unlock_container,
                    crate::commands::file_system::forget_container_password,
                    crate::commands::file_system::forget_saved_container_password,
                    crate::commands::file_system::cancel_container_unlock,
                    crate::commands::file_system::benchmark_log,
                    crate::commands::file_system::local_move_is_rename,
                    crate::commands::file_system::delete_files,
                    crate::commands::file_system::trash_files,
                    crate::commands::file_system::trash_routing_for_paths,
                    crate::commands::file_system::check_hidden_links,
                    crate::commands::file_system::check_home_folder_guard,
                    crate::commands::file_system::cancel_write_operation,
                    crate::commands::file_system::start_scan_preview,
                    crate::commands::file_system::cancel_scan_preview,
                    crate::commands::file_system::resolve_write_conflict,
                    crate::commands::file_system::retry_conflict_compare,
                    crate::commands::file_system::continue_without_gone_sources,
                    crate::commands::file_system::answer_locked_sources,
                    crate::commands::file_system::answer_unopenable_archive,
                    crate::commands::file_system::answer_undated_originals,
                    crate::commands::file_system::list_operations,
                    crate::commands::file_system::latest_operation_progress,
                    crate::commands::file_system::get_transfer_tree_view,
                    crate::commands::file_system::release_transfer_tree,
                    crate::commands::file_system::cancel_operation,
                    crate::commands::file_system::cancel_operations,
                    crate::commands::file_system::pause_operation,
                    crate::commands::file_system::resume_operation,
                    crate::commands::file_system::pause_all,
                    crate::commands::file_system::resume_all,
                    crate::commands::file_system::move_queued_operation,
                    crate::commands::file_system::place_queued_operation,
                    crate::commands::file_system::start_queued_operation_now,
                    crate::commands::file_system::dismiss_failed_operation,
                    crate::commands::file_system::retry_failed_operation,
                    crate::commands::file_system::get_kept_operation,
                    crate::commands::file_system::dismiss_all_failed_operations,
                    crate::commands::file_system::copy_between_volumes,
                    crate::commands::file_system::move_between_volumes,
                    crate::commands::file_system::rename_by_move,
                    crate::commands::file_system::compress_files,
                    crate::commands::file_system::extract_archive,
                    crate::commands::file_system::examine_archive,
                    crate::commands::file_system::scan_volume_for_conflicts,
                    crate::commands::file_system::cancel_conflict_check,
                    crate::commands::file_system::destination_write_access,
                    crate::commands::file_system::destination_root_echo,
                    crate::commands::file_system::get_listing_stats,
                    crate::commands::file_system::refresh_listing_index_sizes,
                    crate::commands::file_system::start_drag_paths,
                    crate::commands::file_system::prepare_self_drag_overlay,
                    crate::commands::file_system::clear_self_drag_overlay,
                    crate::commands::file_system::set_self_drag_resolved_op,
                    crate::commands::file_system::release_promise_drop,
                    crate::commands::file_system::get_git_repo_info,
                    crate::commands::file_system::subscribe_git_state,
                    crate::commands::file_system::unsubscribe_git_state,
                    crate::commands::file_system::fill_git_commit_counts,
                    crate::commands::file_system::count_all_git_commits,
                    crate::commands::file_system::get_git_status_for_paths,
                    crate::commands::rename::check_rename_permission,
                    crate::commands::rename::check_rename_validity,
                    crate::commands::rename::rename_file,
                    crate::commands::multi_rename::open_multi_rename,
                    crate::commands::multi_rename::preview_multi_rename,
                    crate::commands::multi_rename::get_multi_rename_preview_rows,
                    crate::commands::multi_rename::move_multi_rename_row,
                    crate::commands::multi_rename::get_multi_rename_range_samples,
                    crate::commands::multi_rename::get_multi_rename_media_progress,
                    crate::commands::multi_rename::get_multi_rename_media_overview,
                    crate::commands::multi_rename::get_multi_rename_field_samples,
                    crate::commands::multi_rename::prioritize_multi_rename_media,
                    crate::commands::multi_rename::render_multi_rename_examples,
                    crate::commands::multi_rename::apply_multi_rename,
                    crate::commands::multi_rename::close_multi_rename,
                    crate::commands::multi_rename::write_multi_rename_names,
                    crate::commands::multi_rename::read_multi_rename_names,
                    crate::commands::multi_rename::clear_multi_rename_names,
                    crate::commands::multi_rename::get_multi_rename_history,
                    crate::commands::multi_rename::get_multi_rename_presets,
                    crate::commands::multi_rename::save_multi_rename_preset,
                    crate::commands::multi_rename::delete_multi_rename_preset,
                    crate::commands::multi_rename::rename_multi_rename_preset,
                    crate::commands::multi_rename::move_multi_rename_preset,
                    crate::commands::multi_rename::update_multi_rename_preset,
                    crate::commands::multi_rename::get_multi_rename_last_settings,
                    crate::commands::multi_rename::save_multi_rename_last_settings,
                    crate::commands::sync::sync_open,
                    crate::commands::sync::sync_wait_ready,
                    crate::commands::sync::sync_cancel,
                    crate::commands::sync::sync_close,
                    crate::commands::sync::sync_get_rows,
                    crate::commands::sync::sync_set_expanded,
                    crate::commands::sync::sync_set_filters,
                    crate::commands::sync::sync_set_action,
                    crate::commands::sync::sync_reset_action,
                    crate::commands::sync::sync_set_options,
                    crate::commands::sync::sync_compare_contents,
                    crate::commands::sync::sync_summary,
                    crate::commands::sync::sync_start,
                    crate::commands::sync::get_sync_presets,
                    crate::commands::sync::save_sync_preset,
                    crate::commands::sync::delete_sync_preset,
                    crate::commands::sync::rename_sync_preset,
                    crate::commands::sync::move_sync_preset,
                    crate::commands::sync::get_sync_last_settings,
                    crate::commands::sync::save_sync_last_settings,
                    crate::commands::rename::move_to_trash,
                    crate::commands::rename::get_trash_dir,
                    crate::commands::rename::is_in_trash_folder,
                    crate::commands::file_actions::open_trash_view,
                    crate::commands::restricted_paths::get_restricted_paths,
                    crate::commands::child_window_state::get_child_window_rect,
                    crate::commands::child_window_state::set_child_window_rect,
                    crate::commands::child_window_state::close_child_window,
                    crate::commands::child_window_state::show_child_window,
                    crate::commands::window_ordering::raise_child_window,
                    crate::commands::file_viewer::viewer_open,
                    crate::commands::file_viewer::viewer_open_as_text,
                    crate::commands::file_viewer::viewer_get_lines,
                    crate::commands::file_viewer::viewer_get_bytes,
                    crate::commands::file_viewer::viewer_render_markdown,
                    crate::commands::file_viewer::viewer_allow_remote_images,
                    crate::commands::file_viewer::viewer_follow_markdown_link,
                    crate::commands::file_viewer::viewer_get_status,
                    crate::commands::file_viewer::viewer_search_start,
                    crate::commands::file_viewer::viewer_search_poll,
                    crate::commands::file_viewer::viewer_search_cancel,
                    crate::commands::file_viewer::viewer_byte_search_start,
                    crate::commands::file_viewer::viewer_byte_search_poll,
                    crate::commands::file_viewer::viewer_close,
                    crate::commands::file_compare::compare_open,
                    crate::commands::file_compare::compare_get_lines,
                    crate::commands::file_compare::compare_get_segments,
                    crate::commands::file_compare::compare_set_view,
                    crate::commands::file_compare::compare_get_byte_pair,
                    crate::commands::file_compare::compare_find_change,
                    crate::commands::file_compare::compare_row_of_line,
                    crate::commands::file_compare::compare_close,
                    crate::commands::file_viewer::viewer_read_range,
                    crate::commands::file_viewer::viewer_cancel_read,
                    crate::commands::file_viewer::viewer_write_range_to_file,
                    crate::commands::file_viewer::viewer_set_word_wrap,
                    crate::commands::menu::viewer_forward_edit_action_to_page,
                    crate::commands::file_viewer::viewer_set_search_input_focused,
                    crate::commands::file_viewer::viewer_set_history_state,
                    crate::commands::viewer_stepping::viewer_register_step_origin,
                    crate::commands::viewer_stepping::viewer_can_step,
                    crate::commands::viewer_stepping::viewer_step,
                    crate::commands::viewer_stepping::viewer_set_step_state,
                    crate::commands::file_viewer::viewer_get_encoding_options,
                    crate::commands::file_viewer::viewer_set_encoding,
                    crate::commands::file_viewer::viewer_set_tail_mode,
                    crate::commands::file_viewer::viewer_reload,
                    // store_font_metrics is generic (<R: tauri::Runtime>): excluded from specta collection
                    crate::commands::font_metrics::has_font_metrics,
                    crate::commands::font_metrics::prune_font_metrics,
                    crate::commands::icons::get_icons,
                    crate::commands::icons::get_custom_folder_icon_ids,
                    crate::commands::icons::refresh_directory_icons,
                    crate::commands::icons::clear_extension_icon_cache,
                    crate::commands::icons::clear_directory_icon_cache,
                    // These are generic (<R: Runtime>), so specta can't collect them; they stay
                    // in `generate_handler![]` only: `menu::{show_file_context_menu,
                    // show_breadcrumb_context_menu, show_parent_row_context_menu, update_menu_context}`,
                    // `menu_state::{update_pin_tab_menu, update_select_same_kind_menu, update_undo_trash_menu,
                    // set_reopen_closed_tab_enabled, set_file_operations_blocked,
                    // set_commands_refused_over_dialog, set_commands_unavailable_here,
                    // activate_window_menu, toggle_hidden_files, sync_menu_show_hidden, sync_menu_show_menu_bar,
                    // update_view_mode_menu, set_ui_language}`,
                    // `window_ordering::{show_main_window, order_window_to_back}`, and
                    // `file_actions::copy_to_clipboard`.
                    crate::commands::menu::show_tab_context_menu,
                    crate::commands::menu::show_header_sort_menu,
                    crate::commands::menu::show_function_key_bar_context_menu,
                    crate::commands::menu::show_viewer_context_menu,
                    crate::commands::menu::show_queue_row_context_menu,
                    crate::commands::file_actions::reveal_in_file_manager,
                    crate::commands::quick_look::quick_look_open,
                    crate::commands::quick_look::quick_look_set_path,
                    crate::commands::quick_look::quick_look_close,
                    crate::commands::file_actions::get_info,
                    crate::commands::file_actions::open_in_editor,
                    crate::commands::file_actions::open_path,
                    crate::commands::file_actions::open_path_ignoring_rules,
                    crate::commands::file_actions::view_in_app,
                    crate::commands::file_actions::open_selection,
                    crate::commands::file_actions::google_drive_links,
                    crate::commands::share_link::copy_share_link,
                    crate::commands::file_actions::cloud_make_available_offline,
                    crate::commands::file_actions::cloud_remove_download,
                    crate::ui_state::update_left_pane_state,
                    crate::ui_state::update_right_pane_state,
                    crate::ui_state::update_focused_pane,
                    crate::ui_state::update_pane_tabs,
                    crate::ui_state::notify_dialog_opened,
                    crate::ui_state::notify_dialog_closed,
                    crate::commands::known_dialogs::register_known_dialogs,
                    crate::commands::tool_ask::answer_tool_ask,
                    crate::ui_state::notify_archive_password_prompt,
                    crate::ui_state::notify_archive_password_dismissed,
                    crate::commands::sync_status::get_sync_status,
                    crate::commands::smb_diagnostics::list_smb_volumes,
                    crate::commands::smb_diagnostics::get_smb_diagnostics,
                    crate::commands::eject::get_busy_volume_ids,
                    crate::volume_broadcast::refresh_volumes,
                    crate::space_poller::watch_volume_space,
                    crate::space_poller::unwatch_volume_space,
                    crate::space_poller::set_disk_space_threshold,
                    crate::space_poller::set_low_disk_space_config,
                    crate::space_poller::set_index_pause_free_space_percent,
                    crate::commands::analytics::track_event,
                    crate::commands::analytics::record_command_use,
                    crate::update_schedule::update_check_due_in,
                    crate::update_schedule::record_update_check,
                    crate::commands::beta_signup::beta_signup,
                    crate::commands::crash_reporter::check_pending_crash_report,
                    crate::commands::crash_reporter::dismiss_crash_report,
                    crate::commands::crash_reporter::send_crash_report,
                    crate::commands::error_reporter::send_error_report,
                    crate::commands::error_reporter::send_crash_log_report,
                    crate::commands::error_reporter::amend_error_report,
                    crate::commands::error_reporter::save_error_report_to_disk,
                    crate::commands::error_reporter::write_error_report_preview_file,
                    crate::commands::error_reporter::record_breadcrumb,
                    // prepare_error_report_preview and get_auto_sent_report_preview stay excluded:
                    // BundleManifest has serde-elided optional fields, which specta splits into
                    // incompatible serialize/deserialize shapes.
                    crate::commands::error_reporter::record_settings_defaults,
                    crate::commands::feedback::send_feedback,
                    crate::commands::feedback::write_feedback_logs_preview_file,
                    crate::commands::licensing::get_license_status,
                    crate::commands::licensing::verify_license,
                    crate::commands::licensing::commit_license,
                    crate::commands::licensing::get_license_info,
                    crate::commands::licensing::get_managed_license_state,
                    crate::commands::licensing::get_third_party_notices_path,
                    crate::commands::licensing::mark_expiration_modal_shown,
                    crate::commands::licensing::mark_commercial_reminder_dismissed,
                    crate::commands::licensing::reset_license,
                    crate::commands::licensing::needs_license_validation,
                    crate::commands::licensing::has_license_been_validated,
                    crate::commands::licensing::validate_license_with_server,
                    crate::commands::licensing::get_update_terms,
                    crate::commands::licensing::choose_updates,
                    crate::commands::licensing::mark_update_question_shown,
                    crate::ai::manager::get_ai_status,
                    crate::ai::state::get_ai_model_info,
                    crate::ai::manager::get_ai_runtime_status,
                    // configure_ai, start_ai_server, start_ai_download are generic (<R: Runtime>): excluded
                    crate::ai::server::stop_ai_server,
                    crate::ai::connection_check::check_ai_connection,
                    crate::commands::agent::get_ai_model_limits,
                    crate::ai::managed::cloud_ai_host_verdicts,
                    crate::ai::cloud_consent::cloud_ai_consent_status,
                    crate::ai::cloud_consent::accept_cloud_ai_consent,
                    crate::ai::cloud_consent::revoke_cloud_ai_consent,
                    crate::about::commands::about_cancel,
                    crate::about::commands::about_hand_off,
                    crate::about::commands::about_stop_verdict,
                    crate::ai::cloud_consent::cloud_ai_consent_revoke_pending_changed,
                    crate::system_memory::get_system_memory_info,
                    crate::system_strings::get_localized_system_strings,
                    crate::intl::get_os_locales,
                    crate::ai::install::cancel_ai_download,
                    crate::ai::install::uninstall_ai,
                    crate::ai::api_keys::save_ai_api_key,
                    crate::ai::api_keys::get_ai_api_key_status,
                    crate::ai::api_keys::delete_ai_api_key,
                    crate::ai::custom_headers::store::save_ai_custom_headers,
                    crate::ai::custom_headers::store::get_ai_custom_headers_status,
                    // set_agents_enabled, set_mcp_enabled, set_mcp_port are generic (<R: Runtime>): excluded from specta
                    crate::commands::mcp::get_mcp_running,
                    crate::commands::mcp::get_mcp_port,
                    crate::commands::mcp::get_agent_socket_listening,
                    crate::commands::mcp::get_mcp_token,
                    crate::commands::settings::check_port_available,
                    crate::commands::settings::find_available_port,
                    crate::commands::settings::get_isolated_store_path,
                    crate::commands::settings::update_file_watcher_debounce,
                    crate::commands::settings::update_service_resolve_timeout,
                    crate::commands::settings::update_menu_accelerator,
                    crate::commands::settings::set_direct_smb_connection,
                    crate::commands::settings::set_quick_look_size_limit_mb,
                    crate::commands::settings::set_show_safe_save_files_cmd,
                    crate::commands::settings::set_show_staging_temp_files_cmd,
                    crate::commands::settings::set_smb_concurrency_cmd,
                    crate::commands::settings::set_delete_concurrency_cmd,
                    crate::commands::settings::set_network_timeout,
                    crate::commands::settings::set_share_cache_duration,
                    crate::commands::settings::set_require_smb_encryption,
                    crate::commands::settings::set_smb_in_app_only,
                    crate::commands::settings::set_log_llm_calls,
                    crate::commands::settings::set_image_index_enabled,
                    crate::commands::settings::set_operation_log_enabled,
                    crate::commands::settings::set_max_log_storage_mb,
                    crate::commands::settings::reveal_log_file,
                    crate::commands::settings::set_error_reports_enabled,
                    crate::commands::security_log::set_security_log_enabled,
                    crate::commands::security_log::reveal_security_log,
                    crate::commands::security_log::take_launch_security_notices,
                    crate::commands::state_recovery::take_state_recoveries,
                    crate::commands::state_recovery::get_unsaved_lists,
                    crate::commands::state_recovery::retry_unsaved_list,
                    crate::commands::refused_proxy::take_refused_proxy,
                    crate::commands::settings::get_restricted_window_settings,
                    crate::commands::settings::get_restricted_window_shortcuts,
                    crate::commands::settings::persist_restricted_window_setting,
                    crate::commands::settings::set_show_virtual_git_portal,
                    crate::commands::settings::set_archive_extensions,
                    crate::commands::logging::batch_fe_logs,
                    crate::commands::logging::set_log_level,
                    crate::commands::logging::get_debug_log_path,
                    crate::downloads::commands::go_to_latest_download,
                    crate::downloads::commands::downloads_watcher_status,
                    crate::downloads::commands::recheck_downloads_watcher_gate,
                    crate::downloads::commands::set_global_go_to_latest_shortcut,
                    crate::notifications::get_notification_permission,
                    crate::notifications::show_notification,
                    crate::commands::indexing::start_drive_index,
                    crate::commands::indexing::get_index_status,
                    crate::commands::indexing::get_dir_stats,
                    crate::commands::indexing::get_dir_stats_batch,
                    crate::commands::indexing::clear_drive_index,
                    crate::commands::indexing::get_index_disk_usage,
                    crate::commands::indexing::set_indexing_enabled,
                    crate::commands::indexing::start_indexing_after_fda_decision,
                    crate::commands::indexing::get_index_debug_status,
                    crate::commands::indexing::get_volume_index_status_by_id,
                    crate::commands::indexing::enable_drive_index,
                    crate::commands::indexing::disable_drive_index,
                    crate::commands::indexing::forget_drive_index,
                    crate::commands::indexing::rescan_drive_index,
                    crate::commands::visits::record_visit,
                    crate::commands::visits::set_folder_visits_enabled,
                    crate::commands::visits::delete_all_folder_visits,
                    crate::commands::media_index::media_index_search_ocr,
                    crate::commands::media_index::media_index_volume_state,
                    crate::commands::media_index::media_index_thumbnail_token,
                    crate::commands::media_index::media_index_drop_thumbnail_tokens,
                    crate::commands::media_index::policy::media_index_set_network_volume_enabled,
                    crate::commands::media_index::policy::media_index_set_always_index_volume,
                    crate::commands::media_index::policy::media_index_set_always_index_folder,
                    crate::commands::media_index::policy::media_index_set_scope,
                    crate::commands::media_index::policy::media_index_set_excluded_folder,
                    crate::commands::media_index::policy::media_index_set_importance_threshold,
                    crate::commands::media_index::policy::media_index_set_parallelism,
                    crate::commands::media_index::policy::media_index_max_parallelism,
                    crate::commands::media_index::policy::media_index_set_semantic_search_enabled,
                    crate::commands::media_index::media_index_covered_count,
                    crate::commands::media_index::media_index_reclaim_preview,
                    crate::commands::media_index::media_index_prune_below_threshold,
                    crate::commands::media_index::media_index_find_similar,
                    crate::commands::media_index::media_index_dedup_clusters,
                    crate::commands::media_index::media_index_search_tag,
                    crate::commands::media_index::media_index_search_semantic,
                    crate::commands::media_index::media_index_clip_model_status,
                    crate::commands::media_index::media_index_download_clip_model,
                    crate::commands::media_index::media_index_delete_clip_model,
                    crate::commands::media_index::media_index_file_status,
                    crate::commands::media_index::media_index_folder_coverage,
                    crate::commands::search::prepare_search_index,
                    crate::commands::search::search_files,
                    crate::commands::search::sort_search_results,
                    crate::commands::search::search_files_streaming,
                    crate::commands::search::cancel_search,
                    crate::commands::search::is_search_run_live,
                    crate::commands::search::release_search_index,
                    crate::commands::search::translate_search_query,
                    crate::commands::search::parse_search_scope,
                    crate::commands::search::get_system_dir_excludes,
                    crate::commands::search::get_recent_searches,
                    crate::commands::search::add_recent_search,
                    crate::commands::search::remove_recent_search,
                    crate::commands::search::clear_recent_searches,
                    crate::commands::search::apply_recent_searches_max_count,
                    crate::commands::go_to_path::resolve_go_to_path,
                    crate::commands::go_to_path::find_folders_by_name,
                    crate::commands::go_to_path::forget_folder_visits,
                    crate::commands::go_to_path::complete_typed_path,
                    crate::commands::go_to_path::stop_path_completion,
                    crate::commands::go_to_path::get_recent_paths,
                    crate::commands::go_to_path::add_recent_path,
                    crate::commands::go_to_path::remove_recent_path,
                    crate::commands::go_to_path::clear_recent_paths,
                    crate::commands::favorites::add_favorite,
                    crate::commands::favorites::remove_favorite,
                    crate::commands::favorites::rename_favorite,
                    crate::commands::favorites::set_favorite_shortcut,
                    crate::commands::favorites::set_volume_shortcut,
                    crate::commands::favorites::reorder_favorites,
                    crate::commands::whats_new::get_whats_new,
                    crate::commands::whats_new::whats_new_dev_override,
                    crate::commands::whats_new::get_security_advisories,
                    crate::quit::commands::quit_confirm,
                    crate::quit::commands::quit_cancel,
                    crate::quit::commands::quit_after_uploading,
                    crate::app_lifecycle::quit_app,
                    crate::quit::commands::relaunch_app,
                    // Background mode: the first-close sheet, a rebuilt window's ready, and start
                    // at login (background/).
                    crate::background::commands::background_close_sheet_shown,
                    crate::background::commands::background_close_sheet_answered,
                    crate::background::commands::background_main_ready,
                    // A settings link that arrived before the main window listened (settings_link/).
                    crate::settings_link::drain_pending_settings_link,
                    crate::background::commands::get_open_at_login,
                    crate::background::commands::set_open_at_login,
                    // Whether a picker that answered nothing was refused by macOS (native_picker.rs).
                    crate::native_picker::take_empty_pick_reason,
                    crate::commands::operation_log::get_recent_operation_log_entries,
                    crate::commands::operation_log::get_operation_log_detail,
                    crate::commands::operation_log::start_operation_log_tree_backfill,
                    crate::commands::operation_log::cancel_operation_log_tree_backfill,
                    crate::commands::operation_log::get_operation_log_tree,
                    crate::commands::operation_log::rollback_operation,
                    crate::commands::operation_log::undo_operations,
                    crate::commands::operation_log::take_renamed_items_back,
                    crate::commands::operation_log::take_interrupted_jobs,
                    crate::commands::agent::ask_cmdr_send_message,
                    // The activity window's merged page (crates/cmdr-agent/src/activity/).
                    crate::commands::agent::get_activity_page,
                    crate::commands::agent::ask_cmdr_cancel,
                    crate::commands::agent::ask_cmdr_keep_going,
                    crate::commands::agent::preflight_bulk_rename,
                    crate::commands::agent::apply_bulk_rename,
                    crate::commands::agent::revise_bulk_rename_row,
                    crate::commands::agent::cancel_bulk_rename_proposal,
                    crate::commands::agent::cancel_bulk_rename_check,
                    crate::commands::agent::suggested_ops_list,
                    crate::commands::agent::suggested_ops_page,
                    crate::commands::agent::suggested_ops_live_facts,
                    crate::commands::agent::suggested_ops_reject,
                    crate::commands::agent::suggested_ops_approve,
                    crate::commands::agent::suggested_ops_approve_server,
                    crate::commands::agent::ask_cmdr_record_slot_change,
                    crate::commands::agent::ask_cmdr_get_conversation,
                    crate::commands::agent::ask_cmdr_tool_result,
                    crate::commands::agent::ask_cmdr_list_conversations,
                    crate::commands::agent::ask_cmdr_search_conversations,
                    crate::commands::agent::ask_cmdr_rename_conversation,
                    crate::commands::agent::ask_cmdr_archive_conversation,
                    crate::commands::agent::ask_cmdr_resolve_attachments,
                    crate::commands::agent::ask_cmdr_legacy_opt_in,
                    crate::commands::agent::ask_cmdr_conversation_cost,
                    crate::commands::agent::ask_cmdr_cost_summary,
                    crate::commands::agent::ask_cmdr_model_window,
                    crate::commands::agent::ask_cmdr_slot_status,
                    crate::commands::agent::agent_wake_status,
                    crate::commands::agent::ask_cmdr_memory_folder,
                    crate::commands::agent::ask_cmdr_forget_memory,
                    crate::commands::data_wipe::data_wipe_summary,
                    crate::commands::data_wipe::delete_all_app_data,
                    crate::commands::data_wipe::quit_after_data_wipe,
                    crate::commands::settings_file::export_settings_file,
                    crate::commands::settings_file::read_settings_file,
                    crate::commands::settings_file::review_settings_import,
                    crate::commands::settings_file::apply_settings_import,
                    crate::commands::selection::translate_selection_query,
                    crate::commands::selection::get_recent_selections,
                    crate::commands::selection::add_recent_selection,
                    crate::commands::selection::remove_recent_selection,
                    crate::commands::selection::clear_recent_selections,
                    crate::commands::selection::apply_recent_selections_max_count,
                    crate::commands::e2e::get_e2e_start_path,
                    crate::commands::e2e::is_e2e_mode,
                    crate::commands::e2e::get_automated_run,
                    crate::commands::e2e::is_force_onboarding,
                    crate::commands::clipboard::copy_paths_to_clipboard,
                    crate::commands::clipboard::cut_paths_to_clipboard,
                    crate::commands::clipboard::copy_remote_paths_to_clipboard,
                    crate::commands::clipboard::cut_remote_paths_to_clipboard,
                    crate::commands::clipboard::read_clipboard_files,
                    crate::commands::clipboard::read_clipboard_text,
                    crate::commands::clipboard_go_to::read_clipboard_text_to_go_to,
                    crate::commands::clipboard::paste_clipboard_as_file,
                    crate::commands::usage::get_launch_day_count,
                    crate::space_poller::set_disk_space_size_format,
                    crate::main_window_visibility::set_main_window_visible,
                    crate::commands::menu_state::update_sort_menu,
                    crate::commands::menu_state::get_menu_bar,
                    crate::commands::menu_state::get_viewer_menu_bar,
                    crate::commands::menu_state::pick_menu_bar_item,
                    crate::commands::menu_in_page::open_context_menu_in_page,
                    crate::commands::menu_in_page::pick_context_menu_item,
                ]
                dispatch_only: [
                    // Generic over `R: tauri::Runtime`, which `collect_functions!` can't take.
                    crate::commands::font_metrics::store_font_metrics,
                    crate::commands::font_metrics::extend_font_metrics,
                    crate::commands::menu::show_file_context_menu,
                    crate::commands::menu::show_breadcrumb_context_menu,
                    crate::commands::menu::show_parent_row_context_menu,
                    crate::commands::menu::update_menu_context,
                    crate::commands::menu_state::update_pin_tab_menu,
                    crate::commands::menu_state::update_select_same_kind_menu,
                    crate::commands::menu_state::update_undo_trash_menu,
                    crate::commands::menu_state::set_reopen_closed_tab_enabled,
                    crate::commands::menu_state::set_file_operations_blocked,
                    crate::commands::menu_state::set_commands_refused_over_dialog,
                    crate::commands::menu_state::set_commands_unavailable_here,
                    crate::commands::menu_state::activate_window_menu,
                    crate::commands::menu_state::toggle_hidden_files,
                    crate::commands::menu_state::sync_menu_show_hidden,
                    crate::commands::menu_state::sync_menu_show_menu_bar,
                    crate::commands::menu_state::update_auto_column_widths_menu,
                    crate::commands::menu_state::update_visible_columns_menu,
                    crate::commands::menu_state::update_view_mode_menu,
                    crate::commands::menu_state::set_ui_language,
                    crate::commands::window_ordering::show_main_window,
                    crate::commands::window_ordering::order_window_to_back,
                    crate::commands::file_actions::copy_to_clipboard,
                    crate::commands::mcp::set_agents_enabled,
                    crate::commands::mcp::set_mcp_enabled,
                    crate::commands::mcp::set_mcp_port,
                    crate::ai::manager::configure_ai,
                    crate::ai::server::start_ai_server,
                    crate::ai::install::start_ai_download,
                    // Stream over a tauri `Channel<T>`, which specta can't describe, so the frontend
                    // calls these on raw invoke with the documented eslint opt-out.
                    crate::ai::suggestions::stream_folder_suggestions,
                    crate::ai::suggestions::cancel_folder_suggestions,
                    // "Tell me about this" streams its card over a `Channel<AboutEvent>`, same
                    // blocker; `AboutEvent` itself is exported below through `.typ`.
                    crate::about::commands::about_start,
                    // Return BundleManifest, whose serde-elided optional fields specta can't export
                    // as one unified command return type.
                    crate::commands::error_reporter::prepare_error_report_preview,
                    crate::commands::error_reporter::get_auto_sent_report_preview,
                ]
            }
            // MTP devices, through `mtp-rs` on every OS.
            cfg(all()) {
                typed: [
                    crate::commands::mtp::set_mtp_enabled,
                    crate::commands::mtp::connect_mtp_device,
                    crate::commands::mtp::get_ptpcamerad_workaround_command,
                ]
                dispatch_only: []
            }
            // Android over ADB: pure Rust over the local `adb` server's socket, so every OS.
            cfg(all()) {
                typed: [
                    crate::adb::commands::set_adb_settings,
                    crate::adb::commands::connect_adb_device,
                    crate::adb::commands::cancel_adb_connect,
                    crate::adb::commands::get_adb_install_status,
                    crate::adb::commands::recheck_adb_install,
                ]
                dispatch_only: []
            }
            // The bindings a user runs must not move when a lane turns on a test-only feature: the
            // regen runs while the crate compiles its own tests (that's where `export_bindings_test`
            // writes the file), so holding these back there is what lets every cargo lane share one
            // feature set, and so one `target/`. The E2E specs reach them by raw invoke.
            // `scripts/check/checks/DETAILS.md` § "One feature set across the cargo lanes".
            cfg(feature = "virtual-mtp") {
                typed unless cfg(test): [
                    crate::commands::mtp::rescan_virtual_mtp,
                    crate::commands::mtp::pause_virtual_mtp_watcher,
                    crate::commands::mtp::resume_virtual_mtp_watcher,
                ]
                dispatch_only: []
            }
            // Volumes: one command layer over the `volumes` seam.
            cfg(all()) {
                typed: [
                    crate::commands::volumes::list_volumes,
                    crate::commands::volumes::resolve_path_volume,
                    crate::commands::volumes::live_volume_path,
                    crate::commands::volumes::resolve_location,
                    crate::commands::volumes::get_default_volume_id,
                    crate::commands::volumes::get_volume_space,
                ]
                dispatch_only: []
            }
            // Network hosts and shares, and signing in to a volume that asked, whatever its backend.
            cfg(all()) {
                typed: [
                    crate::commands::network::list_network_hosts,
                    crate::commands::network::resolve_host,
                    crate::commands::network::connect_to_server,
                    crate::commands::network::get_network_discovery_state,
                    crate::commands::network::get_known_share_by_name,
                    crate::commands::network::update_known_share,
                    crate::commands::network::get_username_hint,
                    crate::commands::network::allow_smb_link_target,
                    crate::commands::network::forget_smb_link_target,
                    crate::commands::network::list_smb_link_consents,
                    crate::commands::network::save_smb_credentials,
                    crate::commands::network::delete_smb_credentials,
                    crate::commands::network::is_using_credential_file_fallback,
                    crate::commands::network::list_shares_with_credentials,
                    crate::commands::network::mount_network_share,
                    crate::commands::network::upgrade_to_smb_volume,
                    crate::commands::network::upgrade_to_smb_volume_with_credentials,
                    crate::commands::network::system_has_saved_smb_password,
                    crate::commands::system_saved_password::upgrade_to_smb_volume_using_saved_password,
                    crate::commands::system_saved_password::system_saved_smb_account,
                    crate::commands::system_saved_password::list_shares_with_system_saved_password,
                    crate::commands::network::get_smb_direct_connection_enabled,
                    crate::commands::network::set_smb_direct_connection_enabled,
                    crate::commands::network::allow_smb_direct_connection,
                    crate::commands::network::get_smb_share_parent,
                    crate::commands::network::set_smb_share_parent_row,
                    crate::commands::volume_sign_in::reconnect_volume,
                    crate::commands::volume_sign_in::reconnect_volume_with_credentials,
                    crate::commands::volume_sign_in::remember_volume_sign_in,
                    crate::commands::volume_sign_in::get_volume_sign_in_state,
                    crate::commands::network::disconnect_smb_volume,
                ]
                dispatch_only: []
            }
            // Eject, on every OS (`crates/cmdr-drives/src/eject/platform/` holds what differs). Between
            // the network halves only so `bindings.ts` keeps its order.
            cfg(all()) {
                typed: [
                    crate::commands::eject::eject_volume,
                    crate::commands::eject::eject_all_on_disk,
                    crate::commands::eject::get_ejecting_volume_ids,
                ]
                dispatch_only: []
            }
            cfg(all()) {
                typed: [
                    crate::commands::network::set_smb_account_preference,
                    crate::commands::network::disconnect_network_host,
                    crate::commands::network::smb_host_has_mounts,
                    crate::commands::network::note_network_action,
                    crate::commands::network::set_servers_view_shown,
                    crate::commands::network::set_network_enabled,
                ]
                dispatch_only: []
            }
            // SFTP servers: host-key trust, secrets, and the server list. Connecting
            // goes through the protocol-agnostic `commands::servers` block below.
            // Pure Rust, so every OS, like the WebDAV, S3, NFS, and server blocks below.
            cfg(all()) {
                typed: [
                    crate::commands::sftp::approve_sftp_host_key,
                    crate::commands::sftp::forget_sftp_host_key,
                    crate::commands::sftp::list_trusted_sftp_host_keys,
                    crate::commands::sftp::save_sftp_credentials,
                    crate::commands::sftp::get_known_sftp_servers,
                    crate::commands::sftp::list_ssh_config_hosts,
                    crate::commands::sftp::get_sftp_unattended_reconnect,
                    crate::commands::sftp::sign_in_to_sftp_volume,
                ]
                dispatch_only: []
            }
            // WebDAV servers: certificate pins, secrets, and the server list. Connecting
            // goes through the protocol-agnostic `commands::servers` block below.
            cfg(all()) {
                typed: [
                    crate::commands::webdav::approve_webdav_certificate,
                    crate::commands::webdav::forget_webdav_certificate,
                    crate::commands::webdav::list_trusted_webdav_certificates,
                    crate::commands::webdav::save_webdav_credentials,
                    crate::commands::webdav::get_known_webdav_servers,
                    crate::commands::webdav::get_webdav_unattended_reconnect,
                ]
                dispatch_only: []
            }
            // S3 accounts: the secret, the unattended-reconnect answer, cost
            // estimates, and a bucket's versioning state.
            // Connecting goes through `commands::servers` below.
            cfg(all()) {
                typed: [
                    crate::commands::s3::save_s3_credentials,
                    crate::commands::s3::get_s3_unattended_reconnect,
                    crate::commands::s3::get_known_s3_places,
                    crate::commands::s3::estimate_operation_cost,
                    crate::commands::s3::get_s3_bucket_versioning,
                ]
                dispatch_only: []
            }
            // NFS servers: what the add form asks before a place exists. Connecting
            // goes through `commands::servers` below.
            cfg(all()) {
                typed: [
                    crate::commands::nfs::list_nfs_exports,
                    crate::commands::nfs::guess_nfs_identity,
                    crate::commands::nfs::get_known_nfs_places,
                ]
                dispatch_only: []
            }
            // The protocol-agnostic server family, over the blocks above.
            cfg(all()) {
                typed: [
                    crate::commands::servers::list_saved_servers,
                    crate::commands::servers::place_landing,
                    crate::commands::servers::saved_server_of_share_list,
                    crate::commands::servers::share_list_host,
                    crate::commands::servers::connect_saved_place,
                    crate::commands::servers::saved_nfs_place_for_mount,
                    crate::commands::servers::connect_server,
                    crate::commands::servers::cancel_server_connect,
                    crate::commands::servers::disconnect_place,
                    crate::commands::servers::set_place_pinned,
                    crate::commands::servers::set_place_auto_reconnect,
                    crate::commands::servers::forget_server,
                    crate::commands::servers::has_server_secret,
                    crate::commands::servers::forget_server_secret,
                    crate::commands::servers::update_saved_server,
                    crate::commands::servers::saved_server_id,
                    crate::commands::servers::update_saved_smb_host,
                    crate::commands::servers::eject_and_update_saved_smb_host,
                    crate::commands::servers::update_saved_s3_account,
                    crate::commands::servers::save_s3_account_root,
                    crate::commands::servers::forget_saved_smb_host,
                    crate::commands::servers::forget_saved_smb_host_password,
                    crate::commands::confirm_dialog::confirm_with_checkbox,
                ]
                dispatch_only: []
            }
            // Accent color.
            cfg(all()) {
                typed: [
                    crate::system_look::get_accent_color,
                ]
                dispatch_only: []
            }
            // "Open terminal here": macOS and Windows each carry a terminal table
            // (`crates/cmdr-file-tools/src/terminal/`); Linux has none yet. And "Open with"'s password retry,
            // which re-runs the launch a locked archive's refusal parked (`menu/open_with/retry.rs`):
            // the menu it comes from is macOS and Windows only too.
            cfg(any(target_os = "macos", target_os = "windows")) {
                typed: [
                    crate::commands::file_actions::list_terminal_apps,
                    crate::commands::file_actions::open_terminal_here,
                    crate::commands::file_actions::terminal_app_display_name,
                    crate::menu::open_with::retry::retry_open_with,
                ]
                dispatch_only: []
                stand_ins: [list_terminal_apps, open_terminal_here, terminal_app_display_name, retry_open_with]
            }
            // The app name for the "Opening in …" toast. macOS only: it's a LaunchServices
            // lookup; elsewhere the frontend words the nameless variant.
            cfg(target_os = "macos") {
                typed: [
                    crate::commands::file_actions::default_app_name,
                ]
                dispatch_only: []
                stand_ins: [default_app_name]
            }
            // Cmdr's own "open with this app" rules (`crates/cmdr-file-tools/src/open_rules/`). On every OS: off
            // macOS the seam finds and lists no apps, and `openWithRules` hides the surfaces.
            cfg(all()) {
                typed: [
                    crate::commands::open_rules::open_rules_list,
                    crate::commands::open_rules::open_rules_save,
                    crate::commands::open_rules::open_rules_remove,
                    crate::commands::open_rules::open_rules_apps_for_extensions,
                    crate::commands::open_rules::open_rules_pick_app,
                ]
                dispatch_only: []
            }
            // "Open with"'s remembered "Send to" apps (`crates/cmdr-file-tools/src/send_to/`) and the
            // pane's own "Open with" menu. On every OS like the rules: only macOS's menus ever
            // remember one, and `openWithRules` hides Settings' card and the menu elsewhere.
            cfg(all()) {
                typed: [
                    crate::commands::send_to::send_to_list,
                    crate::commands::send_to::send_to_remove,
                    crate::commands::send_to::send_to_set_letter,
                    crate::commands::send_to::open_with_menu_offered,
                    crate::commands::send_to::open_with_menu_remembered,
                    crate::commands::send_to::open_with_menu_apps,
                    crate::commands::send_to::open_with_menu_pick,
                    crate::commands::send_to::open_with_menu_pick_other,
                ]
                dispatch_only: []
            }
            // The text editors F4 can open a file in: LaunchServices' answer on macOS, the
            // Shell's plain-text handlers on Windows (`crates/cmdr-file-tools/src/text_editor/`), while
            // `open_in_editor` itself answers on every platform.
            cfg(any(target_os = "macos", target_os = "windows")) {
                typed: [
                    crate::commands::file_actions::list_text_editors,
                ]
                dispatch_only: []
                stand_ins: [list_text_editors]
            }
            // `Cmdr > Services`: the live selection the system Services menu acts on.
            // macOS only, mechanism and all (`services_menu/`); no other platform has
            // a services menu to feed.
            cfg(target_os = "macos") {
                typed: [
                    crate::commands::services_menu::update_services_selection,
                ]
                dispatch_only: []
                stand_ins: [update_services_selection]
            }
            // "Add Cmdr to your Dock". macOS only, mechanism and all (`dock/`): no other
            // platform has a Dock, and the nudge that calls these no-ops elsewhere.
            cfg(target_os = "macos") {
                typed: [
                    crate::commands::dock::get_dock_pin_state,
                    crate::commands::dock::add_cmdr_to_dock,
                ]
                dispatch_only: []
                stand_ins: [get_dock_pin_state, add_cmdr_to_dock]
            }
            // Standard F-keys while Cmdr is active (`fkey_mode/`). Registered everywhere: off
            // macOS the mode reads `unknown` and the setting is inert, behind its capability.
            cfg(all()) {
                typed: [
                    crate::commands::fkey_mode::get_function_key_mode,
                    crate::commands::fkey_mode::set_standard_function_keys,
                ]
                dispatch_only: []
            }
            // Accessibility > Display options (Reduce transparency, Increase contrast,
            // Differentiate without color).
            cfg(all()) {
                typed: [
                    crate::system_look::get_display_accessibility,
                ]
                dispatch_only: []
            }
            // Liquid Glass slider.
            cfg(all()) {
                typed: [
                    crate::system_look::get_glass_tint_amount,
                ]
                dispatch_only: []
            }
            // System text size.
            cfg(all()) {
                typed: [
                    crate::system_look::get_system_text_size_multiplier,
                ]
                dispatch_only: []
            }
            // Permissions.
            cfg(all()) {
                typed: [
                    crate::permissions::check_full_disk_access,
                    crate::permissions::check_full_disk_access_quiet,
                    crate::permissions::get_os_major_version,
                    crate::permissions::open_privacy_settings,
                    crate::permissions::open_appearance_settings,
                    crate::permissions::open_system_settings_url,
                ]
                dispatch_only: []
            }
            // "What is Cmdr holding right now?" — the memory diagnostic surface. macOS
            // only (the Mach queries behind it don't exist elsewhere), and deliberately
            // NOT `debug_assertions`-gated: the readings that matter come from a shipped
            // build under a real workload, which is the one condition a debug-only
            // command can't reach.
            cfg(target_os = "macos") {
                typed: [
                    crate::commands::memory_diagnostics::get_memory_diagnostics,
                ]
                dispatch_only: []
                stand_ins: [get_memory_diagnostics]
            }
            // "Reveal in Cmdr": the `NSFileViewer` row and the Finder extension's. macOS
            // only, mechanism and all (`reveal/`); the key exists nowhere else.
            cfg(target_os = "macos") {
                typed: [
                    crate::reveal::commands::get_reveal_handler_state,
                    crate::reveal::commands::set_reveal_handler_enabled,
                    crate::reveal::commands::get_finder_extension_status,
                    crate::reveal::commands::set_finder_extension_enabled,
                ]
                dispatch_only: []
                stand_ins: [
                    get_reveal_handler_state,
                    set_reveal_handler_enabled,
                    get_finder_extension_status,
                    set_finder_extension_enabled
                ]
            }
            // The cold-launch drain: macOS's reveals, and Windows' "Open in Cmdr" and jump
            // list (`shell_open/`), park until the main window listens.
            cfg(any(target_os = "macos", target_os = "windows")) {
                typed: [
                    crate::commands::platform::pending_reveals::drain_pending_reveals,
                ]
                dispatch_only: []
                stand_ins: [drain_pending_reveals]
            }
            // The app menu's "Install “cmdr” command" (`cli/`). macOS only: the link, the
            // script, and the delivery path it feeds all are.
            cfg(target_os = "macos") {
                typed: [
                    crate::cli::commands::get_cli_command_status,
                    crate::cli::commands::install_cli_command,
                    crate::cli::commands::uninstall_cli_command,
                ]
                dispatch_only: []
                stand_ins: [get_cli_command_status, install_cli_command, uninstall_cli_command]
            }
            // The updater (`updater/`), on every OS.
            cfg(all()) {
                typed: [
                    crate::updater::check_for_update,
                    crate::updater::update_write_blocker,
                    crate::updater::update_bundle_path,
                    crate::updater::download_update,
                    crate::updater::install_update,
                ]
                dispatch_only: []
            }
            // What the organization's MDM profile restricts (`managed_policy/`).
            cfg(all()) {
                typed: [
                    crate::managed_policy::view::get_managed_policy,
                ]
                dispatch_only: []
            }
            // Custom themes (`themes/`).
            cfg(all()) {
                typed: [
                    crate::themes::get_active_theme,
                    crate::themes::list_themes,
                    crate::themes::reload_theme,
                    crate::themes::create_starter_theme,
                    crate::themes::open_themes_folder,
                    crate::themes::set_theme_support,
                    crate::themes::set_window_material,
                ]
                dispatch_only: []
            }
            // Editing servers' files in the person's own apps (`remote_edit/`).
            cfg(all()) {
                typed: [
                    crate::commands::remote_edit::list_remote_edits,
                    crate::commands::remote_edit::upload_remote_edit_now,
                    crate::commands::remote_edit::set_remote_edit_auto_upload,
                    crate::commands::remote_edit::resolve_remote_edit_conflict,
                    crate::commands::remote_edit::accept_remote_edit_place,
                    crate::commands::remote_edit::save_remote_edit_as_copy,
                    crate::commands::remote_edit::compare_remote_edit,
                    crate::commands::remote_edit::prepare_put_back,
                    crate::commands::remote_edit::confirm_put_back,
                    crate::commands::remote_edit::stop_remote_edit,
                    crate::commands::remote_edit::show_remote_edit_orphan,
                    crate::commands::remote_edit::trash_remote_edit_orphan,
                ]
                dispatch_only: []
            }
            // E2E-only commands.
            cfg(feature = "playwright-e2e") {
                typed: [
                    crate::commands::file_system::inject_listing_error,
                    crate::commands::file_system::fail_next_brief_column_widths,
                    crate::commands::e2e::set_test_throttle,
                    crate::commands::e2e::set_test_scan_preview_delay,
                    crate::commands::e2e::set_test_tag_read_delay,
                    crate::commands::e2e::set_test_rollback_throttle,
                    crate::commands::e2e::set_test_arm_hold,
                    crate::commands::e2e::parked_listing_arms,
                    crate::commands::e2e::listing_watch_armed,
                    crate::commands::e2e::flush_file_watcher,
                    crate::commands::e2e::force_agent_wake,
                    crate::commands::e2e::stage_agent_rollup,
                ]
                dispatch_only: [
                    // The i18n capture's stubbed answers (`i18n-capture-ipc-stub.ts`).
                    crate::commands::e2e::set_test_ipc_answer,
                    // The specs read these two through raw `__TAURI_INTERNALS__.invoke`
                    // (`test/e2e-playwright/helpers/core.ts`).
                    crate::commands::file_actions::e2e_opened_paths,
                    crate::commands::file_actions::e2e_clear_opened_paths,
                    // Stages a suggestion through the real `propose_suggestions` handler.
                    crate::commands::e2e::e2e_propose_suggestions,
                    // Stages a server card through the real `propose_server` handler.
                    crate::commands::e2e::e2e_propose_server,
                    // Hands a `cmdr://settings/…` link to its door (`settings-links.spec.ts`).
                    crate::commands::e2e::e2e_open_settings_link,
                    // Releases or re-arms the AI take's held fake (`about-this-verdict.spec.ts`).
                    crate::commands::e2e::hold_about_verdict,
                    // Holds or releases Ask Cmdr's tool calls (the i18n capture's running lines).
                    crate::commands::e2e::hold_tool_calls,
                    // How often a server's shares were asked for (`servers-list-flows.spec.ts`, #324).
                    crate::commands::e2e::share_listing_asks,
                    crate::commands::e2e::reset_share_listing_asks,
                ]
            }
            // The dialog gallery's fixtures, which outlive `debug_assertions`: an E2E build is a
            // RELEASE build, and `dialog-inset.spec.ts` drives the gallery there.
            cfg(any(debug_assertions, feature = "playwright-e2e")) {
                typed: [
                    crate::commands::file_system::create_dialog_gallery_fixtures,
                ]
                dispatch_only: []
            }
            // Debug-build helpers.
            cfg(debug_assertions) {
                typed: [
                    crate::commands::file_system::preview_friendly_error,
                ]
                dispatch_only: []
            }
        }
    };
}

/// Answers one command: `false` when it isn't the one it was asked.
type CommandHandler = fn(tauri::ipc::Invoke<tauri::Wry>) -> bool;

/// Expands the manifest into the runtime dispatch table: every command, typed or not, by its path,
/// with its group's `#[cfg]` inline.
///
/// ❌ Not one `tauri::generate_handler![]` over the whole list: that compiles every command into one
/// function, whose unoptimized frame holds a slot per command (545 KB of Windows' 1 MB main-thread
/// stack), so EVERY dispatch paid for all of them (#2168). One handler per command costs its own.
///
/// Gotcha: paths arrive segment by segment (`$($seg:ident)::+`) rather than as a `path`
/// fragment. A captured `$x:path` reaches a proc macro wrapped in an invisible token group,
/// and both macros below feed proc macros.
macro_rules! define_command_handlers {
    ($(
        cfg($cfg:meta) {
            typed $(unless cfg($held_back:meta))?: [$($($typed:ident)::+,)*]
            dispatch_only: [$($($dispatch_only:ident)::+,)*]
            $(stand_ins: [$($stand_in:ident),*])?
        }
    )*) => {
        const COMMAND_HANDLERS: &[(&str, CommandHandler)] = &[
            $(
                $(#[cfg($cfg)] (stringify!($($typed)::+), tauri::generate_handler![$($typed)::+]),)*
                $(#[cfg($cfg)] (stringify!($($dispatch_only)::+), tauri::generate_handler![$($dispatch_only)::+]),)*
            )*
        ];
    };
}

ipc_command_manifest!(define_command_handlers);

/// Every command's handler by the name the frontend invokes it with: its function's, the last
/// segment of its path. ❌ So no `#[tauri::command(rename = …)]`: it would answer under a name this
/// table doesn't hold.
fn command_handlers() -> HashMap<&'static str, CommandHandler> {
    COMMAND_HANDLERS
        .iter()
        .map(|(path, handler)| (path.rsplit("::").next().unwrap_or(path).trim(), *handler))
        .collect()
}

/// Expands the manifest into `collect_all_types`: one `collect_functions!` block per group,
/// each carrying the group's `#[cfg]` (which is why the groups exist at all), in manifest
/// order, which is the order commands land in `bindings.ts`. A group this OS doesn't have gives
/// its stand-ins to a test build, and nothing to any other.
macro_rules! define_type_collectors {
    ($(
        cfg($cfg:meta) {
            typed $(unless cfg($held_back:meta))?: [$($($typed:ident)::+,)*]
            dispatch_only: [$($($dispatch_only:ident)::+,)*]
            $(stand_ins: [$($stand_in:ident),*])?
        }
    )*) => {
        /// Every command signature specta can describe, for the exported `bindings.ts`. Compiled
        /// out of a shipped build: nothing there reads the types, and describing them cost 9.9 MB
        /// of code and a walk of the full type graph on every launch. `cmdr-write-symbols` refuses a
        /// release binary that holds this function.
        #[cfg(any(test, debug_assertions))]
        fn collect_all_types(types: &mut specta::Types) -> Vec<specta::datatype::Function> {
            let mut all = vec![];
            $(
                #[cfg($cfg)]
                $(#[cfg(not($held_back))])?
                {
                    use specta::function::collect_functions;
                    all.extend(collect_functions![$($($typed)::+,)*](types));
                }
                $(
                    #[cfg(all(test, not($cfg)))]
                    {
                        use specta::function::collect_functions;
                        all.extend(collect_functions![$(stand_ins::$stand_in),*](types));
                    }
                )?
            )*
            all
        }
    };
}

ipc_command_manifest!(define_type_collectors);

/// Signatures of the commands this OS doesn't have, for the `bindings.ts` export.
#[cfg(all(test, not(target_os = "macos")))]
#[path = "ipc_stand_ins_test.rs"]
mod stand_ins;

/// The types `bindings.ts` needs that no collected command or event mentions. Compiled only where
/// the bindings are exported, as `collect_all_types` is.
#[cfg(any(test, debug_assertions))]
fn with_uncollected_types(builder: Builder<tauri::Wry>) -> Builder<tauri::Wry> {
    builder
        // The error type of `start_ai_server` / `start_ai_download`, which are generic and so
        // missing from the collected commands: the frontend branches on its `type`.
        .typ::<crate::ai::server::LocalAiError>()
        // Reaches the frontend through the platform init script, not a command
        // (`platform/frontend.rs`); exported so `#lib/platform` types what it reads.
        .typ::<crate::platform::PlatformCapabilities>()
        .typ::<crate::platform::PlatformConventions>()
        // What the generic `set_mcp_*`, `configure_ai`, and `show_main_window` answer or take, and
        // what `stream_folder_suggestions` sends: exported so the frontend's wrappers can't drift.
        .typ::<crate::mcp::McpServerOutcome>()
        .typ::<crate::ai::manager::ConfigureAiOutcome>()
        .typ::<crate::commands::window_ordering::ShowReason>()
        .typ::<crate::ai::suggestions::SuggestionStreamEvent>()
        // What `about_start` streams over its channel, which specta can't describe from the
        // command: exported so the card's state slice types every event.
        .typ::<crate::about::AboutEvent>()
        // The kinds the card's model projection carries, one line of the cloud AI
        // consent copy each: exported so the disclosure is a `Record` over them,
        // and a new kind fails the typecheck until it has words.
        .typ::<cmdr_about::model::AboutDisclosure>()
        // The roles an open rule names an app for: `OpenRule` spells them as fields, and the
        // frontend walks them, so a new role fails the typecheck until it has words.
        .typ::<crate::file_system::open_rules::RuleRole>()
}

/// Returns the [`tauri_specta::Builder`] holding every command and event the app
/// exposes. Call once from [`crate::run`] and pass
/// `.invoke_handler(builder.invoke_handler())` to `tauri::Builder::default()`.
pub fn builder() -> Builder<tauri::Wry> {
    let handlers = command_handlers();
    let runtime_handler: Box<tauri::ipc::InvokeHandler<tauri::Wry>> =
        Box::new(move |invoke| match handlers.get(invoke.message.command()) {
            Some(handler) => handler(invoke),
            None => false,
        });

    // Build the final Commands combining the runtime handler with all type info.
    // `internal::command` takes the handler fn and the type-collector fn pointer.
    #[cfg(any(test, debug_assertions))]
    let combined_commands = tauri_specta::internal::command(runtime_handler, collect_all_types);
    // A shipped build exports no bindings, so it describes no command: see `collect_all_types`.
    #[cfg(not(any(test, debug_assertions)))]
    let combined_commands = tauri_specta::internal::command(runtime_handler, |_| Vec::new());

    let builder = Builder::<tauri::Wry>::new()
        // One TS type per Rust type, the shape the backend sends. Phase mode splits any type
        // carrying a serde codec (`deserialize_with`, `with`) into `X_Serialize` /
        // `X_Deserialize`, even under a `#[specta(type = …)]` that makes both sides the same
        // (`specta-serde` 0.0.11's `field_has_local_difference`): `FileEntry.path`'s listed-row
        // door split `FileEntry`, `DiffChange`, and the `directory-diff` payload. Unified mode
        // validates instead, so a field whose two directions really differ fails the export
        // until it names its wire type.
        .disable_serde_phases()
        .commands(combined_commands);

    #[cfg(any(test, debug_assertions))]
    let builder = with_uncollected_types(builder);

    builder
        // Typed events. Each registered struct derives `tauri_specta::Event`;
        // its kebab-cased name is the wire event name and its TS type + a typed
        // `events.<name>.listen(...)` helper are generated into `bindings.ts`.
        // Mounted onto the app via `mount_events` in `crate::run`.
        .events(collect_events![
            VolumeSpaceChanged,
            // Write-operations sink (host_wiring/operations/sinks.rs `TauriEventSink`), each engine
            // payload wrapped for the wire (operations_host/wire.rs).
            wire::WriteProgress,
            wire::WriteComplete,
            wire::WriteCancelled,
            wire::WriteError,
            wire::WriteConflict,
            wire::WriteConflictCompareProgress,
            wire::WriteConflictCompared,
            wire::WriteConflictResolved,
            wire::WriteSourceItemsDone,
            wire::WriteSourcesGone,
            wire::WriteLockedSources,
            wire::WriteUnopenableArchive,
            wire::WriteSettled,
            // An instant mutation (new folder, new file, rename) that outlived its
            // reply deadline (crates/cmdr-operations/src/mutation_reply.rs).
            wire::MutationSettled,
            ClipboardPasteSettled, // clipboard-paste-settled (the same, for paste-as-file)
            // The leftover sweep, which belongs to no operation
            // (crates/cmdr-operations/src/in_flight_sweep.rs).
            wire::LeftoversKept,
            // An item a batch rename had left hidden has a name again; the main window drains
            // the queue (operations_host/renamed_items_back.rs).
            crate::operations_host::RenamedItemsBackQueued,
            // The operation log opened, so what a crash cut off can be asked for (operation_log_host/mod.rs).
            crate::operation_log_host::InterruptedJobsFound,
            crate::commands::clipboard_rest::CutRestLeft,
            crate::commands::clipboard_rest::PasteChecksPhone,
            // A tree-summary backfill's progress and end (commands/operation_log.rs).
            wire::OperationLogTreeBackfill,
            // The journal's folder-index build settled, so a waiting item tree reads again
            // (operation_log_host/mod.rs).
            crate::operation_log_host::OperationLogTreeIndexesSettled,
            // An "Open with" click on a file inside an archive that couldn't be copied
            // out, so no app launched (file_viewer/open_with_extract.rs).
            OpenWithCopyRefused,
            // The same launch that did go ahead, on read-only copies the app got.
            OpenWithCopyLaunched,
            // An "Open with" click on a file whose volume has no macOS mount behind
            // its paths, so no app launched (crates/cmdr-file-tools/src/default_app.rs).
            crate::window_events::OpenWithNotOnThisMac,
            crate::window_events::OpenWithNoPlainPath,
            // "Open with > Other…"'s picker never appeared: macOS refused its panel
            // (native_picker.rs).
            crate::native_picker::NativePickerRefused,
            // Cmdr's own open rules changed: Settings and the menu read the new list
            // (crates/cmdr-file-tools/src/open_rules/).
            crate::file_system::tool_wiring::open_rules::OpenRulesChanged,
            // The context menu's "Cmdr rule for .ext files" set or stopped a rule: a toast
            // (crates/cmdr-file-tools/src/open_rules/platform/always.rs).
            crate::file_system::tool_wiring::open_rules::OpenRuleSetByMenu,
            // "Open with"'s remembered "Send to" apps changed: Settings reads the new list
            // (crates/cmdr-file-tools/src/send_to/).
            crate::file_system::tool_wiring::send_to::SendToChanged,
            // A question for a person, and its withdrawal (crates/cmdr-tools/src/ask.rs).
            cmdr_tools::ask::ToolAskRequested,
            cmdr_tools::ask::ToolAskDismissed,
            // Operation manager registry snapshot (crates/cmdr-operations/src/manager.rs).
            wire::OperationsChanged,
            SuggestionsChanged,
            // The activity view's history moved (crates/cmdr-agent/src/activity/).
            cmdr_agent::activity::wire::ActivityChanged,
            // How far a rename review's check has got (crates/cmdr-tools/src/propose/rename/check.rs).
            BulkRenameCheckProgress,
            // Every Ask Cmdr turn's progress, keyed by conversation: rail sends and wakes
            // alike (crates/cmdr-agent/src/chat/stream.rs).
            AskCmdrTurn,
            // What the status corner's wake indicator shows: a wake thinking, and which gate is
            // in the way when it can't (crates/cmdr-agent/src/wake/indicator.rs).
            AgentWakeStatus,
            // A wake left proposals behind, so the main window can say so once
            // (crates/cmdr-agent/src/wake/staged.rs).
            AgentWakeStaged,
            // Something refused for the person's safety that they should hear about now: a web
            // page at the MCP server, a refused server reply, a fake update (security_notices/).
            SecurityNoticeRaised,
            // A state file Cmdr couldn't read was set aside; the main window drains the queue
            // (state_recovery/).
            StateRecoveryQueued,
            // A change to a list the person built didn't save, or did since; the main window asks
            // (cmdr-state-recovery's unsaved.rs).
            UnsavedListsChanged,
            // A proxy setting Cmdr can't use stopped a connection; the main window takes the notice
            // (proxy.rs).
            RefusedProxyQueued,
            // The quit gate holding an exit while operations run, and the same quit
            // being called off from a surface that isn't holding the prompt (quit/).
            QuitRequested,
            QuitCalledOff,
            // "Upload and quit" is uploading, and until when (quit/).
            QuitWaitsForUploads,
            // Files on servers being edited in the person's own apps (remote_edit/).
            RemoteEditsChanged,
            RemoteEditOpenEnded,
            RemoteEditNotice,
            RemoteEditListRequested,
            // The main window's first close in background mode (background/).
            crate::background::BackgroundCloseAsked,
            // Listing sink (crates/cmdr-listing/src/streaming.rs `TauriListingEventSink`).
            ListingOpeningEvent,
            ListingStalledEvent,
            ListingProgressEvent,
            ListingReadCompleteEvent,
            ListingCompleteEvent,
            ListingErrorEvent,
            ListingCancelledEvent,
            // A listing's folder sizes moved in the index (listing_index_sizes/).
            ListingIndexSizesChanged,
            // Scan-preview (crates/cmdr-operations/src/scan_preview.rs).
            wire::ScanPreviewProgress,
            wire::ScanPreviewComplete,
            wire::ScanPreviewError,
            wire::ScanPreviewCancelled,
            // Volumes + disk space (volumes/, space_poller/,
            // crates/cmdr-operations/src/state.rs busy set, menu eject action).
            VolumesChanged,
            VolumeMounted,
            VolumeUnmounted,
            // A volume's root or landing moved: an edit to a connected SFTP or WebDAV
            // place (crates/cmdr-network/src/live_server_edit.rs), or a renamed drive (crates/cmdr-drives/src/platform/lifecycle.rs).
            VolumeRootChanged,
            // A saved server moved to a new address, so its places have new ids
            // (server_move.rs).
            ServerPlaceMoved,
            // A saved SMB server was forgotten, so its places leave the panes' memory (commands/servers.rs).
            ServerForgotten,
            VolumesBusyChanged,
            // The volumes with an eject still running (crates/cmdr-drives/src/eject/in_flight.rs).
            VolumesEjectingChanged,
            VolumeContextAction,
            LowDiskSpacePayload, // event_name = "low-disk-space"
            // Session health of a connecting volume. Backend-neutral: SMB emits it
            // today (crates/cmdr-smb/src/volume/), the next connecting backend
            // reuses it. The type lives in `crates/cmdr-network/src/lib.rs` so it resolves on every
            // platform (see its doc comment).
            VolumeConnectionChanged,
            // Ask Cmdr asking the reconnect manager to take a dropped volume.
            VolumeReconnectRequested,
            // A share Cmdr couldn't take over stays on the macOS kernel mount. Same
            // reason this type lives in `crates/cmdr-network/src/lib.rs`: it has to resolve here on
            // every platform.
            SmbFellBackToOsMount,
            // That notice taken back: its share's direct connection was switched off.
            SmbOsMountNoticeWithdrawn,
            // A reveal from another app just moved a pane ("Reveal in Cmdr").
            // The mechanism is macOS-only but the type resolves everywhere, for
            // the same reason the two above it do.
            RevealDelivered,
            RevealNotShown,
            RevealTabsDropped,
            // Indexing (indexing/, commands/search.rs). Each pins its wire name
            // via `event_name` because the struct names carry an `…Event` suffix
            // (or live in a differently-named module) that wouldn't kebab-case to
            // the existing wire string.
            IndexScanStartedEvent,           // event_name = "index-scan-started"
            IndexScanProgressEvent,          // event_name = "index-scan-progress"
            IndexScanCompleteEvent,          // event_name = "index-scan-complete"
            IndexScanAbortedEvent,           // event_name = "index-scan-aborted"
            IndexNeedsFreshScanEvent,        // event_name = "index-needs-fresh-scan"
            IndexCoverageBranchStartedEvent, // event_name = "index-coverage-branch-started"
            IndexCoveragePhaseStartedEvent,  // event_name = "index-coverage-phase-started"
            IndexCoverageBranchEndedEvent,   // event_name = "index-coverage-branch-ended"
            IndexPhaseChangedEvent,          // event_name = "index-phase-changed"
            IndexReplayProgressEvent,        // event_name = "index-replay-progress"
            IndexReplayCompleteEvent,        // event_name = "index-replay-complete"
            IndexRescanNotificationEvent,    // event_name = "index-rescan-notification"
            AggregationProgressEvent,        // event_name = "index-aggregation-progress"
            IndexAggregationCompleteEvent,   // event_name = "index-aggregation-complete" (payloadless)
            IndexMemoryWarningEvent,         // event_name = "index-memory-warning"
            IndexFreshnessChangedEvent,      // event_name = "index-freshness-changed"
            SearchIndexReadyEvent,           // event_name = "search-index-ready"
            // Live search (search/live/events.rs `TauriSearchEventSink`): one
            // progress stream plus one terminal event, every one stamped with the
            // run it belongs to.
            SearchProgressEvent,
            SearchCompleteEvent,
            SearchCancelledEvent,
            SearchErrorEvent,
            // Image enrichment progress (media_index/events.rs): image
            // indexing joins the top-right indicator as a second publisher.
            MediaEnrichProgressEvent, // event_name = "media-enrich-progress"
            MediaEnrichTerminalEvent, // event_name = "media-enrich-terminal"
            // MTP device events (mtp/connection/, mtp/watcher.rs). Struct names
            // kebab-case directly to the wire names, so no `event_name` override.
            MtpDeviceConnected,
            MtpDeviceDisconnected,
            MtpExclusiveAccessError,
            MtpPermissionError,
            // Network + git (network/, crates/cmdr-drives/src/git/, menu/menu_handlers.rs).
            // Host-found / host-resolved flatten the bare
            // `NetworkHost`; `git-state-changed` pins its wire name via `event_name`
            // (the `…Payload` suffix wouldn't kebab-case to it).
            NetworkHostFound,
            NetworkHostLost,
            NetworkHostResolved,
            NetworkDiscoveryStateChanged,
            GitStateChangedPayload, // event_name = "git-state-changed"
            // AI + system/misc events.
            // AI lifecycle (ai/manager.rs, ai/download.rs). The payloadless ones
            // are unit structs (`type X = null`); `DownloadProgress` pins its
            // wire name via `event_name` (it kebab-cases to `download-progress`).
            DownloadProgress, // event_name = "ai-download-progress"
            AiStarting,
            AiServerReady,
            AiServerDown,
            AiVerifying,
            AiInstalling,
            AiInstallComplete,
            AiExtracting,
            crate::ai::cloud_consent::CloudAiConsentChanged,
            crate::ai::model_capabilities::AiModelCapabilitiesChanged,
            // Appearance / system (system_events.rs, menu/menu_handlers.rs,
            // commands/ui.rs, downloads/global_shortcut.rs). Scalar emits got
            // wrapped in named structs; the drag structs live in the always-compiled
            // `system_events` because their emit sites are macOS-gated.
            AccentColorChanged,
            DisplayAccessibilityChanged,
            GlassTintChanged,
            SystemTextSizeChanged,
            MenuBarRebuilt,
            OsLocalesChanged,
            SettingsChanged,
            ViewModeChanged, // emit_to("main")
            MenuSort,        // emit_to("main")
            crate::menu::page_bar::MenuBarChanged,
            MediaIndexFolderExclusion, // emit_to("main") = "media-index-folder-exclusion"
            MediaIndexFolderChoice,    // emit_to("main") = "media-index-folder-choice"
            GlobalShortcutFired,
            DragImageSize,
            DragModifiers,
            NativeDragDrop,    // emit_to(webview label), Windows only
            DragOutEnded,      // emit_to("main"), Windows only
            QuickLookKeyEvent, // event_name = "quick-look-key"
            QuickLookClosed,   // payloadless
            // Directory watcher (crates/cmdr-drives/src/watcher.rs, listing/diff_emitter.rs).
            DirectoryDiff,
            DirectoryDeletedEvent, // event_name = "directory-deleted"
            ListingRespelledEvent, // event_name = "listing-respelled"
            // Downloads sink (downloads/watcher.rs `AppHandleSink`).
            DownloadDetectedEvent, // event_name = "download-detected"
            // Const-named events (the wire string used to live in a `const`).
            RestrictedPathsChangedPayload, // event_name = "restricted-paths-changed"
            SessionStartedEvent,           // event_name = "drag-out-session-started"
            SessionCompleteEvent,          // event_name = "drag-out-session-complete"
            // Drops from other apps (`drop_in/`): what a drag carries, and a promised drop's lifecycle.
            DragPayloadKindEvent, // event_name = "drag-payload-kind"
            PromiseDropStarted,   // event_name = "promise-drop-started"
            PromiseDropReady,     // event_name = "promise-drop-ready"
            PromiseDropFailed,    // event_name = "promise-drop-failed"
            ErrorReportAutoSent,
            // Window management: `emit_to`-targeted window lifecycle
            // (crates/cmdr-tools/src/actions/, menu/menu_handlers.rs, commands/settings.rs). Struct
            // names kebab-case directly to the wire names, so no `event_name`
            // overrides. `execute-command` is also FE-emitted (LicenseSection).
            ExecuteCommand,
            QueueSelectAll,
            ShowSearchResultInFolder,
            OpenSettings,
            // A `cmdr://settings/…` link from outside Cmdr (settings_link/).
            OpenSettingsLink,
            OpenFileViewer,
            FocusFileViewer,
            FocusAbout,
            FocusConfirmation,
            CloseFileViewer,
            CloseAllFileViewers,
            CloseAbout,
            CloseConfirmation,
            McpSettingsClose,
            ViewerWordWrapToggled,
            // emit_to(viewer label): the viewer bar's Edit > Copy / Select all, which the viewer
            // has to run itself (its selection model isn't in the DOM the responder chain sees).
            ViewerEditAction,
            ViewerContextMenuAction,
            // emit_to(viewer label): the viewer bar's Go > Back / Forward.
            ViewerHistoryAction,
            // emit_to(viewer label): the viewer bar's Go > Previous file / Next file.
            ViewerStepAction,
            // emit_to("main"): a viewer stepped to another file, so its pane's cursor goes along.
            ViewerStepped,
            // emit_to("queue"): a pick from a queue row's right-click menu.
            QueueRowContextAction,
            // emit_to(viewer label): how far a viewer's pull into its preview temp got.
            ViewerPullProgress,
            ViewerCloudDownload,
            // emit_to(viewer label): how a volume-served picture's or PDF's request is going.
            ViewerMediaLoad,
            // emit_to(compare label): how far a compare window's open has got.
            CompareOpenProgress,
            TabContextAction,
            // emit_to("main"): a date picked from a file list header's Sort by popup, for its pane.
            DateSortMenuPick,
            // emit_to("main"): the header popup's row that pins the pane's folder sort, or drops the pin.
            FolderSortMenuPick,
            // emit_to("main"): one of the header popup's column rows (a column, or automatic widths), for its pane.
            FullColumnsPick,
            FunctionKeyBarHideRequested,
            // emit_to("main"): a tag toggle left unreadable files alone; the FE toasts it.
            TagsSkipped,
            // emit_to("main"): rows whose tags to read again, for search results panes.
            TagsMayHaveChanged,
            MouseNav,
            PersistRestrictedSetting,
            // FE-emitted, like `execute-command`: the queue window asks the main
            // window to foreground one operation, and the settings window asks it to show
            // the agent's memory folder in a pane.
            ForegroundOperation,
            RevealPath,
            // FE-emitted: a window without the error-report dialog asks the main window to open it.
            OpenErrorReport,
            // The Dock tile menu opens a favorite by id (dock/menu/).
            OpenFavorite,
            // The organization's managed policy changed while Cmdr runs (managed_policy/effects.rs).
            ManagedPolicyChanged,
            // The license the organization manages came, went, or changed what it's worth
            // (licensing/managed_activation.rs).
            ManagedLicenseChanged,
            // Until when the license's updates run, or what the person chose for afterwards,
            // changed (licensing/update_slot.rs).
            UpdateTermsChanged,
            // The active theme changed: a new selection, a save, a policy change (themes/).
            crate::themes::CmdrThemeChanged,
            // A Multi-Rename session's EXIF and tag read moved on (multi_rename/app_host.rs).
            crate::multi_rename::app_host::MultiRenameMediaProgress,
            // A Synchronize folders session's walk and content pass moved on (sync/session.rs).
            crate::sync::wire::SyncWalkProgress,
            crate::sync::wire::SyncContentProgress,
        ])
}

#[cfg(test)]
#[path = "ipc_dispatch_stack_tests.rs"]
mod dispatch_stack_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// Regenerates `apps/desktop/src/lib/ipc/bindings.ts`.
    ///
    /// Marked `#[ignore]` so it doesn't fire on every `cargo nextest run`:
    /// it has the side effect of writing to disk, which would silently mutate
    /// the working tree on every test run. The canonical entry point is
    /// `pnpm bindings:regen` (from the desktop app dir or repo root via the
    /// dev script), which runs this test and then `oxfmt` on the output so
    /// the result lands in project format.
    ///
    /// CI's `bindings-fresh` check runs the same flow and fails if the
    /// committed `bindings.ts` differs from a fresh regen.
    #[test]
    #[ignore = "side-effect: rewrites bindings.ts; run via `pnpm bindings:regen` or with --run-ignored=ignored-only"]
    fn export_bindings_test() {
        use specta_typescript::Typescript;

        let b = builder();
        let out_path = "../src/lib/ipc/bindings.ts";
        b.export(
            Typescript::default().header("// AUTO-GENERATED: do not edit. Regenerate with `pnpm bindings:regen`.\n"),
            out_path,
        )
        .expect("Failed to export bindings");
    }

    /// A volume id is a type in Rust and plain text to the frontend. A field that carries it
    /// through a serde codec has to name its wire type, so this also fails when one doesn't.
    #[test]
    fn a_volume_id_is_a_string_in_the_bindings() {
        let dir = crate::test_support::TestDir::new("bindings-volume-id");
        let out = dir.join("bindings.ts");
        builder()
            .export(specta_typescript::Typescript::default(), &out)
            .expect("the bindings export");
        let exported = std::fs::read_to_string(&out).expect("the exported bindings");
        for (name, field) in [
            ("LocationInfo", "\tid: string,"),
            ("SavedShareMeta", "\tvolumeId: string,"),
        ] {
            let row = exported
                .split(&format!("export type {name} = {{"))
                .nth(1)
                .and_then(|rest| rest.split("\n}").next())
                .expect("the type is exported");
            assert!(row.contains(field), "{name}: {row}");
        }
        assert!(!exported.contains("VolumeId ="), "a volume id is no type of its own");
    }

    fn exported_command_names() -> Vec<String> {
        let mut types = specta::Types::default();
        collect_all_types(&mut types)
            .iter()
            .map(|f| f.name().to_string())
            .collect()
    }

    /// The exported bindings must not move when a lane turns on `virtual-mtp`, or the whole
    /// point of every cargo lane sharing one feature set collapses: the regen would produce a
    /// file that disagrees with the committed one, and `bindings-fresh` would "fix" it by
    /// committing three commands a real build doesn't answer. This test runs in exactly the
    /// build where the export runs, which is what the manifest's `unless cfg(test)` covers.
    #[test]
    fn the_exported_surface_leaves_out_the_test_only_virtual_mtp_commands() {
        let names = exported_command_names();
        for held_back in [
            "rescan_virtual_mtp",
            "pause_virtual_mtp_watcher",
            "resume_virtual_mtp_watcher",
        ] {
            assert!(
                !names.contains(&held_back.to_string()),
                "`{held_back}` reached the specta collector in a test build, so \
                 `pnpm bindings:regen` would write it into bindings.ts"
            );
        }
    }

    /// Two manifest groups claiming the same command would emit it twice into `bindings.ts`,
    /// which is a broken TypeScript object literal rather than a loud failure.
    #[test]
    fn no_command_reaches_the_exported_surface_twice() {
        let mut names = exported_command_names();
        names.sort();
        let mut deduped = names.clone();
        deduped.dedup();
        assert_eq!(names, deduped, "a command appears in more than one manifest group");
    }

    macro_rules! define_stood_in_for {
        ($(
            cfg($cfg:meta) {
                typed $(unless cfg($held_back:meta))?: [$($($typed:ident)::+,)*]
                dispatch_only: [$($($dispatch_only:ident)::+,)*]
                $(stand_ins: [$($stand_in:ident),*])?
            }
        )*) => {
            /// The commands of other OSes this build exports through a stand-in.
            const STOOD_IN_FOR: &[&str] = &[
                $($($(#[cfg(not($cfg))] stringify!($stand_in),)*)?)*
            ];
        };
    }
    ipc_command_manifest!(define_stood_in_for);

    /// One manifest group, read as text, so every OS sees the groups it doesn't compile too.
    #[derive(Debug)]
    struct ManifestGroup {
        cfg: &'static str,
        typed: &'static [&'static str],
        stand_ins: &'static [&'static str],
    }

    impl ManifestGroup {
        fn typed_names(&self) -> Vec<&'static str> {
            let last_segment = |path: &&'static str| path.rsplit("::").next().unwrap_or(path).trim();
            self.typed.iter().map(last_segment).collect()
        }
    }

    macro_rules! manifest_groups {
        ($(
            cfg($cfg:meta) {
                typed $(unless cfg($held_back:meta))?: [$($($typed:ident)::+,)*]
                dispatch_only: [$($($dispatch_only:ident)::+,)*]
                $(stand_ins: [$($stand_in:ident),*])?
            }
        )*) => {
            &[$(ManifestGroup {
                cfg: stringify!($cfg),
                typed: &[$(stringify!($($typed)::+)),*],
                stand_ins: &[$($(stringify!($stand_in)),*)?],
            }),*]
        };
    }

    /// Whether a group's predicate asks anything but a cargo feature or the build profile. An
    /// unknown word counts as an OS, so a new spelling (`unix`, `target_family`) can't slip by.
    fn is_os_gated(cfg: &str) -> bool {
        cfg.split('"')
            .step_by(2) // Outside the quotes: a feature's name says nothing about the OS.
            .flat_map(|code| code.split(|c: char| !c.is_alphanumeric() && c != '_'))
            .any(|word| {
                !matches!(
                    word,
                    "" | "all" | "any" | "not" | "feature" | "debug_assertions" | "test"
                )
            })
    }

    /// The OS-gated groups whose `stand_ins:` list isn't their `typed` commands, in order.
    fn groups_without_their_stand_ins(groups: &[ManifestGroup]) -> Vec<&ManifestGroup> {
        groups
            .iter()
            .filter(|group| is_os_gated(group.cfg) && group.typed_names() != group.stand_ins)
            .collect()
    }

    /// Without a stand-in, the OSes that lack a command drop it from `bindings.ts` on a regen, and
    /// the OS that has it sees nothing wrong. This reads the list itself, so it fails on both.
    #[test]
    fn every_os_gated_command_has_a_stand_in() {
        let missing = groups_without_their_stand_ins(ipc_command_manifest!(manifest_groups));
        assert!(
            missing.is_empty(),
            "give each `typed` command of these groups a signature in `ipc_stand_ins_test.rs` and \
             its name in the group's `stand_ins:` list, in the same order: {missing:#?}"
        );
    }

    #[test]
    fn a_planted_group_without_its_stand_ins_is_caught() {
        let planted: &[ManifestGroup] = manifest_groups! {
            cfg(all()) { typed: [a::everywhere,] dispatch_only: [] }
            cfg(any(debug_assertions, feature = "macos-fixtures")) { typed: [a::not_an_os,] dispatch_only: [] }
            cfg(target_os = "macos") { typed: [a::paired, a::b::also,] dispatch_only: [a::raw,] stand_ins: [paired, also] }
            cfg(target_os = "macos") { typed: [a::no_list,] dispatch_only: [] }
            cfg(any(target_os = "macos", target_os = "windows")) {
                typed: [a::listed, a::forgotten,]
                dispatch_only: []
                stand_ins: [listed]
            }
            cfg(target_os = "linux") { typed: [a::first, a::second,] dispatch_only: [] stand_ins: [second, first] }
            cfg(unix) { typed: [a::other_spelling,] dispatch_only: [] }
        };
        let caught: Vec<_> = groups_without_their_stand_ins(planted)
            .iter()
            .flat_map(|group| group.typed_names())
            .collect();
        assert_eq!(
            caught,
            ["no_list", "listed", "forgotten", "first", "second", "other_spelling"]
        );
    }

    /// Dispatch finds a command by its function's name, so the name Tauri knows it by has to be that
    /// one, and no two commands may share it. What the bindings hold beyond dispatch is exactly the
    /// other OSes' commands, so a stand-in is never something the invoke handler answers.
    #[test]
    fn every_command_answers_to_its_own_name() {
        let handlers = command_handlers();
        assert_eq!(handlers.len(), COMMAND_HANDLERS.len(), "two commands share a name");
        let unanswered: Vec<_> = exported_command_names()
            .into_iter()
            .filter(|name| !handlers.contains_key(name.as_str()))
            .collect();
        assert_eq!(
            unanswered, STOOD_IN_FOR,
            "the bindings and dispatch differ by more than the other OSes' commands"
        );
    }
}

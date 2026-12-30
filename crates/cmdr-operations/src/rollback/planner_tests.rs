//! The operation log's rollback planner, driven end to end by this module's
//! production executor (`Reversal`) over a real writer and volume registry.
//!
//! The planner lives in `cmdr-operation-log`, which can't see the executor, so
//! these cells live here, beside it. Its pure decision helpers are unit-tested in
//! that crate.

mod analytics_tests;
mod attributes_tests;
mod between_local_drives_tests;
#[cfg(target_os = "macos")] // BSD file flags (Locked) and `deny delete` ACLs
mod blocked_items_tests;
mod came_home_tests;
mod case_twin_tests;
mod compress_originals_tests;
mod control_tests;
mod copy_original_tests;
mod dir_sweep_tests;
mod escape_names_tests;
mod in_use_tests;
mod landed_node_tests;
mod lifecycle_tests;
mod move_back_cost_tests;
mod page_error_tests;
mod pending_tests;
mod redo_tests;
mod remembering_phone_tests;
mod rename_states_tests;
mod resume_tests;
mod root_move_tests;
mod root_reach_tests;
mod selection_tests;
mod shared_flush_tests;
mod tag_tests;
mod test_support;
mod tests;
mod trash_identity_tests;
mod undo_queue_tests;
mod undo_tests;
mod unreadable_path_tests;

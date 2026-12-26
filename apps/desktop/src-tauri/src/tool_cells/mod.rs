//! The tool cells that need the running app: its volume registry with the archive, `.git`, and restic routes, its write
//! engine with every hook, its sync sessions, its saved servers, its preview copies. The tools are `cmdr-tools`; each
//! cell sits here under its module's path there, and reaches it through `cmdr_tools::testing`. A cell that needs none of
//! this belongs beside its tool.

mod app_answers_tests;
#[cfg(all(test, unix))] // It places real folders and links.
mod grant_rig;
mod path_write_tests;
mod registry_volumes;
#[cfg(all(test, unix))] // Real temp folders under `/`, as `path_write_tests`.
mod rollback_ask_tests;
mod visit_signal_tests;

mod actions {
    mod compare_test;
    mod find_copies_test;
    mod multi_rename_test;
    mod same_file_test;
    mod sync_test;
}
mod agent_path {
    #[cfg(all(test, target_os = "macos"))] // It attaches an APFS image.
    #[path = "scoped_real_image.rs"]
    mod real_image;
    #[cfg(all(test, unix))] // The cells place real folders and links.
    mod scoped_tests;
}
#[cfg(all(test, unix))] // The cells place real folders and links.
#[path = ""]
mod granted {
    #[path = "granted_escape_tests.rs"]
    mod escape_tests;
    #[path = "granted_jobs_tests.rs"]
    mod jobs_tests;
    #[path = "granted_reads_tests.rs"]
    mod reads_tests;
    #[path = "granted_search_tests.rs"]
    mod search_tests;
    #[path = "granted_tests.rs"]
    mod tests;
    #[path = "granted_views_tests.rs"]
    mod views_tests;
    #[path = "granted_volumes_tests.rs"]
    mod volumes_tests;
}
mod hosted {
    mod operation_credit_tests;
}
mod read {
    pub(super) mod inspect {
        mod archive_entries_tests;
        mod archive_tests;
        mod exif_tests;
        mod git_snapshot_tests;
        #[cfg(all(test, unix))] // The cells swap real folders for links.
        mod held_tests;
        mod one_pass_tests;
        mod pdf_in_zip_tests;
        mod photo_dates_tests;
        mod restic_snapshot_tests;
        mod sensitive_tests;
        mod spreadsheet {
            mod tests;
        }
    }
}
mod resources {
    mod read_tool_tests;
    mod volumes_tests;
}
mod tests {
    mod about_item_golden_tests;
    mod about_item_tests;
    mod folder_sizes_golden_tests;
    mod list_dir_golden_tests;
    mod list_dir_host_tests;
    mod operation_log_golden_tests;
    mod queue_golden_tests;
    mod recent_errors_tests;
    mod resource_log_tests;
    mod search_golden_tests;
    mod tool_platform_tests;
    mod visits_stay_home_tests;
    mod tool_registry_tests {
        mod reach;
    }
}

# The close's row classes, for `docs/specs/app-path-gate/cut-decisions.pl` (a hunk's
# `before` and `after` in, `(class, note)` out). The classes and their forms:
# `docs/specs/app-path-close.md` § "The forms". Run from the repo root:
#   perl docs/specs/app-path-gate/cut-decisions.pl <base> docs/specs/app-path-close/classes.pl <file>... > waveN-decisions.tsv
use strict;
use warnings;

our $classify = sub {
    my ($before, $after) = @_;
    my @rules = (
        # Item 6, the local crossing: the flip, then the text exits.
        [qr/match os_key\(path\)|AppPathBuf::from_native\(path\)|A start's typed path as the engine|a path this host reported reads/,
            'C16-local-flip', '`engine_path` crosses a canonical path this host spells at `os_key`, `seam_path` reads `from_native` first'],
        [qr/path_text|withoutEscapes|friendlyMessageFor|failed_path_text\((?:root|routed)/,
            'C15-text-exit', 'a native body\'s path text leaves through `wire_paths::path_text` (the wire spelling), ❌ never `display()`'],
        # Wave 3e, the volume delete and the rollback executor.
        [qr/VolumeDeleteEntry|SourceCountdown|source_of|scan_volume_recursive|delete_volume_files|top_level_entry|listed_in_parent_listing|split_on|split_local|GoneName|finish_split|named\(|first_locked_file|delete_batch|delete_entry|into_error|open_folder|snapshot\(|current_dir_str|current_file|start_volume_delete|DeferredDelete|run_volume_delete|path_summary_at|retain_bound_sources_on|retain_bound_app_sources_on|kept_positions_on|kept_app_positions_on|matches_on|record_volume_leaf|forget_restored|std_seam_path|impl FailedAt|refuse_deleting_a_volume_mount|refuse_a_volume_mount_point|on_local_disk|entry_in_parent_listing|take_cached_scan_result|from_native_row\(native\)|kept\.of|original_app\.clone|delete_volume\(|deletes_on_a_workers_stack|typed_sources\.iter\(\)\.map\(\|source\| start_key|start_key\(&item\.path\)|path_app|child_path|descend|volume_location|volume_items/,
            'C14-delete-typed', 'the volume delete and the rollback executor hold their app paths end to end (keyed by `start_key`); a text exit reads `failed_path_text`, an OS call `os_key_under`'],
        [qr/app_paths?_of\(|app_path_buf\(/,
            'T9-typed-input', 'a cell hands the typed engine its path typed: `testing::app_path_of` for a `std::path` value, `app_path_buf` for canonical text'],
        # Wave 3c, the archive edit.
        [qr/archive_and_inner|archive_path|archive_landing|ArchiveEditRequest|route_archive|pull_apply_upload_swap|normalize_inner_path|join_inner_path|ensure_zip_writable|creatable_format|read_only_error|spool_path|stage_path|validate_stage|validate_aliases|PlanProgress|plan_sources|settle_tops|produce_into|pipeline_failure|volume_write_error|io_write_error|volume_read_error|run_managed_edit|show_the_edit|archive_app_path|notified_parent|record_compress_archive|materialize_sources|pull_one_source|delete_originals|inner_by_source|compress_start|local_app|reap_remote_temps|place_local_file|upload_archive|StepError::at|wait_out|landing_failure|publish_failure|read_through_outages|rerun_through_outages|zip_path|archive_inner_exists/,
            'C13-archive-typed', 'the archive edit holds its archive and sources as app paths from the start; a local working copy crosses at the start\'s `engine_path` (item 6)'],
        # Wave 3c, shared callees' typed doors.
        [qr/skips_at|unlock_at|anchored_on|native_key|announce_app_on|record_named|note_named|leftover_folder_name|volume_items_at|_at\(|spelled_new_path|folder_and_name|ListedFolders|entries_in|entry_in_parent_listing|resolve_on|probe_for_volume|name_rules_on|Unanswerable|unprobed_local_rules|mount|RefusedItem|on_local_disk|find_on_disk/,
            'C12-typed-doors', 'a shared callee gains an app-path door beside its native one; the app path crosses to the OS once, at `native_if_any`'],
        # Wave 3c, the volume transfer engine.
        [qr/std_of|into_std|on_volume|_std\b|failed_native|failed_path_text|RefusalSubject|begin_task|set_driver_phase_at|LinkCarry|selected_target|target_of_listed|disagrees_with_preview|dest_root|stamp_source|stamp_file|sweep_carried_source|sweep_moved_folder|SweptFolder|SweepLevel|doomed|husk|source_not_removed|LandingSource|holds_the_source|landed_at_final_name|put_on|source_reads|watch\(|label\(|move_file_across_volumes|pull_path_to_local|note_source_landed_clean|emit_source_outcome|landed_under|own_name|root_name|shown_under|at_or_under|hard_abort_error|from_landing|map_finalize_failure|leaf_bytes|leaf_of|delete_clearing_blockers|recheck_volume|remove_unstaged_partial|FileRun|source_app|dest_app|resolve_local_path|look_alike_in|is_look_alike_clash|landed_clean/,
            'C11-volume-engine-typed', 'the volume engine holds its app paths end to end: a text exit reads `failed_path_text`, a log the app path, an OS call `native_if_any`'],
        # Wave 3b, the preview store's typed keys.
        [qr/take_cached_transfer_scan_at|take_cached_scan_result|take_cached_delete_scan|take_cached_transfer_scan|from_volume_batch|from_local_walk|per_path|seed_incoherent|same_path_set|by_path|one_photo|fn typed|fn native|stored_key|take_native|ScanResult<|disagrees_with_preview|from_listed_row\("(?:dir|src)|from_native\(&link\)/,
            'C10-preview-keys-typed', 'the preview store keys a preview typed, as the start held its sources; a native engine reads its `std::path` sources back through `seam_path`'],
        # Wave 3b, the leaf check's two path spaces.
        [qr/LeafPath|validate_transfer_leaves|validate_leaves_for_route|per_source_names|refuse_per_source_leaves_here|validate_path_length|LandingClash|landing_clash|LeafIdentity|typed_sources,|dest_app,/,
            'C9-leaf-spaces', 'the leaf check runs in the space its route walks: the native engines\' `Path`, or a typed route\'s `AppPath` (`leaf_validation::LeafPath`)'],
        # Wave 3b, the start key.
        [qr/start_key|engine_twin|let _sources: Vec<PathBuf>/,
            'C8-start-key-typed', 'a start keys its sources by their canonical twin, typed (`wire_paths::start_key`), ❌ never the bridge round trip'],
        # Wave 3a, the scan seam and the transfer tree's two path spaces.
        [qr/legacy_unchecked\(&std::path::PathBuf::from|app_path_of_native\(&root\.join/,
            'T8-volume-rooted', 'a cell that handed the engine a relative bridge source names it volume-rooted, typed (the WAIT (f) flip, decided)'],
        [qr/TreePath|TreeSources|LandingFolders|native_source|under_native|node_at_failure|from_sources::|TreeModel::shown|model\.shown|names_below|installed_native/,
            'C7-tree-spaces', 'the transfer tree keys each engine in its own path space (`transfer_tree/keys.rs`)'],
        [qr/ScanRecorder|ScanOutages|ScanRecording|Recorded::|recorder\.|boundary\.(?:file|dir|subtree|through_outages)|for_boundary|std_path_for_host|EntryNames|spell_below|app_spelling_below|note_path|note_native|TreeRecorder|from_per_path|scan_subtree_with_oracle|run_oracle_aware_batch_scan|run_volume_scan_preview|lost_connection|map_failure_after_wait/,
            'C6-scan-seam-typed', 'the scan seam (recorder, boundary, outage judge) takes the walk app paths as they are'],
        [qr/patch_display_path|patch_(?:mutation|created|modified|deleted|renamed)_at|display_path_for/,
            'C1-seam-typed', 'the `std::path` twin of a typed seam goes; the typed form keeps the base name'],
        [qr/scan_(?:tree|one|trees|conflicts)_at|fold_batch_at|\bbridged\(/,
            'C1-seam-typed', 'the `std::path` twin of a typed seam goes; the typed form keeps the base name'],
        [qr/\b(?:overlay_row|write_into|sync_into|commit_rows_with_counts|on_volume|host_app_path|app_path_of|host_path_of|portal_row|materialize_markdown_image|VolumeImage)\b/,
            'C1-seam-typed', 'the `std::path` twin of a typed seam goes; the typed form keeps the base name'],
        [qr/MountRoot|from_native_row|rerooted|root_app|app_root_for|dot_git/,
            'C2-remote-root', 'a root the OS or a minted prefix spelled is held at the native-row or listed-row door'],
        [qr/BridgedPath|app_root\(\)|app_root_path/,
            'C2-remote-root', '`RemoteRoot` holds its root as a listed app path plus the `std::path` text its std callers anchor'],
        [qr/root_echo/, 'C3-typed-arithmetic', 'the root echo reads its two spellings by app-path arithmetic, POSIX on every host'],
        [qr/volume_path_leads_to|create_directory\(dir\)|ancestor/,
            'C3-typed-arithmetic', '`create_directory_all` walks its ancestors by `parent()`, errors carry `wire()`'],
        [qr/canonicali[sz]e|app_verbatim|app_of|os_text|resolve_(?:links|spelled)/,
            'C4-fixture-door', 'the in-memory fixture reads a `std::path` argument at `from_native_row` and a link target as its text'],
        [qr/lane_key|LaneKey|SourceChanged/, 'C5-text-exit', 'text that left through `as_std_legacy` + lossy now leaves through `wire()`'],
        [qr/from_listed_row/, 'T6-listed-row', 'a cell pinning a non-canonical or relative spelling builds it at the listed-row door'],
        [qr/allowed-native-text/, 'T7-pin-directive', 'a `std::path` helper pin takes the per-site directive'],
    );
    for my $rule (@rules) {
        my ($re, $class, $note) = @$rule;
        return ($class, $note) if $before =~ $re || $after =~ $re;
    }
    return ('T1-typed-literal', 'a cell names its path typed: `app_path!`, `app_path_of_wire`, or the volume root') if $after =~ /app_path!|app_path_of_wire|\.root\(\)/;
    return ('F-fallout', 'an import, a doc line, or a type the rows above changed');
};
1;

//! `reach`: what a tool can reveal, and the hand-written lists that pin it. Every table entry declares one
//! (the macro refuses an entry without `reach:`, so a new tool can't forget); these lists make the choice
//! deliberate, because a new name fails `every_tool_has_a_pinned_reach` until someone writes it into one.
//! `policy::admit` and the scoped dispatch (`../../granted.rs`) read `reach` for a caller with a grant, and for
//! nobody else.

use std::collections::BTreeSet;

use cmdr_tools::testing::{Reach, ToolId, tool_reach};

/// Names and touches no place.
const EXPECTED_NOTHING_REACH_TOOL_NAMES: &[&str] = &[
    "toggle_hidden",
    "switch_pane",
    "swap_panes",
    "quit",
    "set_setting",
    "indexing",
    "eject",
    "remove_manual_server",
    "open_search_dialog",
    "memory_diagnostics",
    "cpu_diagnostics",
    "tool_details",
    "use_tool",
    "nothing_to_suggest",
    "memory_write",
    "memory_edit",
    "dialog_confirm",
    "resolve_conflict",
    "queue_move_locked",
    "connect_to_server",
];

/// Reads and changes only under its declared path fields, which the door checks against the scope.
const EXPECTED_INPUTS_REACH_TOOL_NAMES: &[&str] = &[
    "nav_to_path",
    "dialog",
    "propose_sync",
    "list_dir",
    "folder_sizes",
    "inspect_file",
    "image_facts",
    "folder_importance",
    "propose_rename_plan",
    "create_folder",
    "create_file",
    "tag",
    "copy",
    "move",
    "extract_archive",
    "trash",
    "rename",
    "compress",
];

/// Acts on or reveals a pane, so refused unless that pane's folder is inside the scope.
const EXPECTED_PANE_REACH_TOOL_NAMES: &[&str] = &[
    "multi_rename",
    "select_volume",
    "nav_to_parent",
    "nav_back",
    "nav_forward",
    "scroll_to",
    "move_cursor",
    "open_under_cursor",
    "select",
    "initiate_copy",
    "initiate_move",
    "initiate_compress",
    "initiate_delete",
    "initiate_change_attributes",
    "initiate_rename",
    "create_folder_in_pane",
    "create_file_in_pane",
    "tag_in_pane",
    "refresh",
    "tab",
    "go_to_latest_download",
    "list_pane_files",
    "sort",
    "set_view_mode",
];

/// How a scope-filtering tool's filter stands: `Pending` until the commit that implements it names the cell that
/// proves it, under `cmdr_tools::granted`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScopeFilter {
    Pending,
    ProvenBy(&'static str),
}

/// Names places it wasn't given, so it filters every row by the caller's scope itself. The ONE list of these:
/// each G4b part flips its names with the cell that proves the filter, and G6a's `no_scope_filter_is_pending`
/// keeps a grant from existing while any is `Pending`.
const EXPECTED_SCOPE_FILTERING_TOOLS: &[(&str, ScopeFilter)] = &[
    (
        "search",
        ScopeFilter::ProvenBy("search_tests::a_search_never_finds_or_counts_what_the_grant_leaves_out"),
    ),
    (
        "operations_list",
        ScopeFilter::ProvenBy("jobs_tests::each_agent_lists_only_its_own_operations"),
    ),
    (
        "operations_get",
        ScopeFilter::ProvenBy("jobs_tests::anothers_operation_reads_like_one_that_never_was"),
    ),
    (
        "operation_status",
        ScopeFilter::ProvenBy("jobs_tests::anothers_operation_reads_like_one_that_never_was"),
    ),
    (
        "queue",
        ScopeFilter::ProvenBy("jobs_tests::anothers_operation_reads_like_one_that_never_was"),
    ),
    (
        "list_volumes",
        ScopeFilter::ProvenBy("volumes_tests::the_list_of_volumes_holds_only_whats_inside"),
    ),
    (
        "app_state",
        ScopeFilter::ProvenBy("views_tests::a_pane_outside_is_withheld_whatever_is_in_it"),
    ),
    (
        "read_resource",
        ScopeFilter::ProvenBy("views_tests::a_pane_outside_is_withheld_whatever_is_in_it"),
    ),
    (
        "await",
        ScopeFilter::ProvenBy("jobs_tests::await_says_nothing_about_a_pane_outside"),
    ),
    (
        "connect_volume",
        ScopeFilter::ProvenBy("volumes_tests::a_volume_outside_connects_like_one_nobody_has"),
    ),
    (
        "upgrade_smb_to_direct",
        ScopeFilter::ProvenBy("volumes_tests::a_volume_outside_connects_like_one_nobody_has"),
    ),
    (
        "favorites",
        ScopeFilter::ProvenBy("volumes_tests::a_favorite_outside_reads_like_one_that_never_was"),
    ),
];

/// Can't keep to a scope yet, so every socket caller is refused. Each name gives its reason, and gets a
/// follow-up issue to become scope-aware.
const EXPECTED_UNSCOPED_TOOLS: &[(&str, &str)] = &[
    ("find_copies", "matches anywhere in the index, unfiltered"),
    ("search_photos", "matches anywhere in the index, unfiltered"),
    (
        "important_folders",
        "Cmdr's own sweep names places anywhere, unfiltered",
    ),
    ("list_suggestions", "Cmdr's own sweep names places anywhere, unfiltered"),
    (
        "get_suggestion_group",
        "Cmdr's own sweep names places anywhere, unfiltered",
    ),
    (
        "operations_rollback",
        "undoes any operation, writing and naming wherever it touched, until G10 scopes it to the caller's own",
    ),
    (
        "about_item",
        "names the Library data, repo root, and copy source around its path, unfiltered",
    ),
    ("ai_search", "runs a search anywhere, unfiltered"),
    (
        "compare_folders",
        "walks both trees whole, past the folders a grant leaves out",
    ),
    (
        "propose_suggestions",
        "a selector matches a whole tree, past the folders a grant leaves out",
    ),
    (
        "propose_server",
        "says which servers are saved, and rewrites a waiting suggestion by its id",
    ),
    ("list_ssh_hosts", "names servers from the user's SSH config"),
    (
        "unlock",
        "its refusal names the archive that's asking, wherever that is",
    ),
];

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

/// The name of every table entry whose reach satisfies `matches_reach`.
fn names_with(matches_reach: impl Fn(Reach) -> bool) -> BTreeSet<String> {
    ToolId::KNOWN
        .iter()
        .map(|tool| tool.as_wire_name())
        .filter(|name| tool_reach(name).is_some_and(&matches_reach))
        .map(str::to_owned)
        .collect()
}

/// Every table entry declares a reach, and every name is in exactly one of the five lists: a new tool fails
/// here until someone reads its handler and picks a value. (Leaving `reach:` out of an entry fails to compile.)
#[test]
fn every_tool_has_a_pinned_reach() {
    let listed: Vec<&str> = [
        EXPECTED_NOTHING_REACH_TOOL_NAMES,
        EXPECTED_INPUTS_REACH_TOOL_NAMES,
        EXPECTED_PANE_REACH_TOOL_NAMES,
    ]
    .concat()
    .into_iter()
    .chain(EXPECTED_SCOPE_FILTERING_TOOLS.iter().map(|(name, _)| *name))
    .chain(EXPECTED_UNSCOPED_TOOLS.iter().map(|(name, _)| *name))
    .collect();
    let unique: BTreeSet<&str> = listed.iter().copied().collect();
    assert_eq!(unique.len(), listed.len(), "a name sits in two reach lists");
    let table: BTreeSet<&str> = ToolId::KNOWN.iter().map(ToolId::as_wire_name).collect();
    assert_eq!(unique, table, "the reach lists and the table name different tools");
    for name in table {
        assert!(tool_reach(name).is_some(), "'{name}' declares no reach");
    }
    assert_eq!(tool_reach("no_such_tool"), None);
}

/// Each of the three plain values equals its allowlist, so tagging an entry without listing it fails.
#[test]
fn each_plain_reach_is_exactly_its_allowlist() {
    for (reach, allowlist) in [
        (Reach::Nothing, EXPECTED_NOTHING_REACH_TOOL_NAMES),
        (Reach::Inputs, EXPECTED_INPUTS_REACH_TOOL_NAMES),
        (Reach::Pane, EXPECTED_PANE_REACH_TOOL_NAMES),
    ] {
        assert_eq!(
            names_with(|r| r == reach),
            set(allowlist),
            "{reach:?} drifted from its allowlist"
        );
    }
}

#[test]
fn each_scope_filtering_tool_is_exactly_its_allowlist() {
    let listed: Vec<&str> = EXPECTED_SCOPE_FILTERING_TOOLS.iter().map(|(name, _)| *name).collect();
    assert_eq!(
        names_with(|r| r == Reach::Filters),
        set(&listed),
        "Filters drifted from its allowlist"
    );
    assert_eq!(listed.len(), 12, "the plan names twelve scope-filtering tools");
    let pending = |(_, filter): &&(&str, ScopeFilter)| *filter == ScopeFilter::Pending;
    assert_eq!(EXPECTED_SCOPE_FILTERING_TOOLS.iter().filter(pending).count(), 0);
}

/// The cell a filter names is one that's there. Read from the source: a renamed cell would leave the list
/// pointing at nothing.
#[test]
fn every_scope_filter_names_a_cell_that_exists() {
    for (tool, filter) in EXPECTED_SCOPE_FILTERING_TOOLS {
        let ScopeFilter::ProvenBy(cell) = filter else { continue };
        let source = match cell.split_once("::") {
            Some(("search_tests", _)) => include_str!("../../granted_search_tests.rs"),
            Some(("jobs_tests", _)) => include_str!("../../granted_jobs_tests.rs"),
            Some(("volumes_tests", _)) => include_str!("../../granted_volumes_tests.rs"),
            Some(("views_tests", _)) => include_str!("../../granted_views_tests.rs"),
            _ => panic!("'{tool}' names no module of `cmdr_tools::granted`: {cell}"),
        };
        let name = cell.rsplit("::").next().unwrap_or_default();
        assert!(
            source.contains(&format!("async fn {name}()")),
            "'{tool}' names a cell that isn't there: {cell}"
        );
    }
}

#[test]
fn each_unscoped_tool_is_exactly_its_allowlist() {
    let listed: Vec<&str> = EXPECTED_UNSCOPED_TOOLS.iter().map(|(name, _)| *name).collect();
    assert_eq!(
        names_with(|r| matches!(r, Reach::Unscoped(_))),
        set(&listed),
        "Unscoped drifted from its allowlist"
    );
    for (name, reason) in EXPECTED_UNSCOPED_TOOLS {
        assert!(
            !reason.trim().is_empty() && !reason.contains('\n'),
            "'{name}' needs a one-line reason"
        );
        assert_eq!(
            tool_reach(name),
            Some(Reach::Unscoped(reason)),
            "'{name}' carries another reason in the table"
        );
    }
}

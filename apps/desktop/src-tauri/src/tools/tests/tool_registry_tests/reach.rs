//! `reach`: what a tool can reveal, and the hand-written lists that pin it. Every table entry declares one
//! (the macro refuses an entry without `reach:`, so a new tool can't forget); these lists make the choice
//! deliberate, because a new name fails `every_tool_has_a_pinned_reach` until someone writes it into one.
//! `policy::admit` and the scoped dispatch (`../../granted.rs`) read `reach` for a caller with a grant, and for
//! nobody else.

use std::collections::BTreeSet;

use crate::tools::{Reach, ToolId, tool_reach};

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
    "tag_items",
    "copy_items",
    "move_items",
    "extract_archive",
    "trash_items",
    "rename_items",
    "compress_items",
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
    "copy",
    "move",
    "compress",
    "delete",
    "change_attributes",
    "rename",
    "mkdir",
    "mkfile",
    "tag",
    "refresh",
    "tab",
    "go_to_latest_download",
    "list_pane_files",
    "sort",
    "set_view_mode",
];

/// How a scope-filtering tool's filter stands. `Pending` until the commit that implements the filter sets it
/// to that filter's cell name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScopeFilter {
    Pending,
}

/// Names places it wasn't given, so it filters every row by the caller's scope itself. The ONE list of these:
/// each G4b part flips its names with the cell that proves the filter, and G6a's `no_scope_filter_is_pending`
/// keeps a grant from existing while any is `Pending`.
const EXPECTED_SCOPE_FILTERING_TOOLS: &[(&str, ScopeFilter)] = &[
    ("search", ScopeFilter::Pending),
    ("operations_list", ScopeFilter::Pending),
    ("operations_get", ScopeFilter::Pending),
    ("operation_status", ScopeFilter::Pending),
    ("queue", ScopeFilter::Pending),
    ("list_volumes", ScopeFilter::Pending),
    ("app_state", ScopeFilter::Pending),
    ("read_resource", ScopeFilter::Pending),
    ("await", ScopeFilter::Pending),
    ("connect_volume", ScopeFilter::Pending),
    ("upgrade_smb_to_direct", ScopeFilter::Pending),
    ("favorites", ScopeFilter::Pending),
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
    assert!(
        EXPECTED_SCOPE_FILTERING_TOOLS
            .iter()
            .all(|(_, filter)| *filter == ScopeFilter::Pending),
        "no filter exists yet: G4b flips a name with its cell"
    );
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

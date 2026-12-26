//! The read-only tool handlers, one file per family:
//!
//! - [`state`]: `app_state` — the live pane + volume snapshot.
//! - `list_dir` (drive-index listing, sortable by size) lives in `cmdr-agent-tools`: `crates/cmdr-agent-tools/src/read/listing/`.
//! - [`importance`]: `important_folders` + `folder_importance` — the offline importance signal.
//! - [`volumes`]: `list_volumes` — every volume with its root, freshness, and
//!   connectivity, plus the favorites.
//! - [`inspect`]: `inspect_file` — up to 200 files' metadata, the kind their bytes really are, and a bounded
//!   content window per kind, read through the viewer's own core.
//!
//! The `operations_list` / `operations_get` family lives in `actions/operation_log.rs`, so it has no
//! file here.
//!
//! Each handler REUSES a shipped, deterministic core (the indexing queries, the
//! importance read API, `snapshot_volumes`) rather than re-deriving listing or
//! scoring logic, and voices its coverage caveats in the typed result (spec §2.4:
//! honesty is load-bearing). See `crates/cmdr-tools/DETAILS.md` for the catalog and the
//! reuse/honesty rules.

pub mod importance;
pub mod inspect;
pub mod pane_listing;
pub(crate) mod state;
pub(crate) mod volumes;

/// Expand a leading `~` to the home folder's app path (agents routinely send `~/Documents`).
/// Only the tilde prefix, no `~user` form. `cmdr_fs::tilde`'s, so it reads the OS's home: Windows
/// sets no `HOME`, which expanded `~/Documents` to `/Documents` there.
pub fn expand_tilde(path: &str) -> String {
    cmdr_fs::tilde::expand_tilde(path)
}

// The model-facing JSON's serde helpers, shared with `cmdr-agent-tools`' handlers, which own
// them: the terse-field predicates and the shown form of an app path's text.
pub(crate) use cmdr_agent_tools::{holds_escape, is_false, shown, shown_opt};

// `serde(serialize_with)` for a result's `location`: the crate's, shared with the pane tools here.
pub(crate) use cmdr_agent_tools::shown_location;

/// Join a child name onto a parent directory path, avoiding a doubled slash at the
/// filesystem root. The parent is already tilde-expanded and index-normalized.
pub fn join_child_path(parent: &str, name: &str) -> String {
    if parent.ends_with('/') {
        format!("{parent}{name}")
    } else {
        format!("{parent}/{name}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_child_path_never_doubles_the_root_slash() {
        assert_eq!(join_child_path("/", "Users"), "/Users");
        assert_eq!(join_child_path("/Users/x", "Documents"), "/Users/x/Documents");
    }
}

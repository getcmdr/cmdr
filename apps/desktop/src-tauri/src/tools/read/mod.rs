//! The read-only tool handlers, one file per family:
//!
//! - [`state`]: `app_state` — the live pane + volume snapshot.
//! - [`listing`]: `list_dir` — drive-index listing, sortable by size (the disk-usage question).
//! - [`importance`]: `important_folders` + `folder_importance` — the offline importance signal.
//! - [`volumes`]: `list_volumes` — every volume with its root, freshness, and
//!   connectivity, plus the favorites.
//! - [`inspect`]: `inspect_file` — up to 200 files' metadata, the kind their bytes really are, and a bounded
//!   content window per kind, read through the viewer's own core.
//! - [`about`]: `about_item` — one item's "Tell me about this" facts, through the card's own host.
//!
//! The `operations_list` / `operations_get` family lives in `actions/operation_log.rs`, so it has no
//! file here.
//!
//! Each handler REUSES a shipped, deterministic core (the indexing queries, the
//! importance read API, `snapshot_volumes`) rather than re-deriving listing or
//! scoring logic, and voices its coverage caveats in the typed result (spec §2.4:
//! honesty is load-bearing). See `../DETAILS.md` for the catalog and the
//! reuse/honesty rules.

pub mod about;
pub mod importance;
pub mod inspect;
pub mod listing;
pub mod pane_listing;
pub mod state;
pub mod volumes;

/// Expand a leading `~` to the home folder's app path (agents routinely send `~/Documents`).
/// Only the tilde prefix, no `~user` form. `cmdr_fs::tilde`'s, so it reads the OS's home: Windows
/// sets no `HOME`, which expanded `~/Documents` to `/Documents` there.
pub(crate) fn expand_tilde(path: &str) -> String {
    cmdr_fs::tilde::expand_tilde(path)
}

/// `serde(skip_serializing_if)` predicate for a `bool` field that should only
/// serialize when `true` (keeps the model-facing JSON terse). The stdlib `Not::not`
/// takes `bool` by value, not `&bool`, so serde needs this shim.
pub(crate) fn is_false(b: &bool) -> bool {
    !*b
}

/// Whether an app path's or name's wire text holds an escape (a byte or unit no text spells), so
/// an agent reads it in its shown form ([`shown`]) and can't address it by that text: the DTO
/// marks the entry `unaddressable: true`. A model can't be trusted to echo a plane-16 code point
/// back intact, and the shown form's U+FFFD names no file (`../agent_path.rs` refuses it typed when
/// a sibling shows as it). `tools/DETAILS.md` § "An agent's path".
pub(crate) fn holds_escape(text: &str) -> bool {
    text.chars().any(cmdr_fs::app_path::is_escape)
}

/// `serde(serialize_with)` for an app path's or name's wire text an agent reads: every escape as
/// U+FFFD (`cmdr_fs::app_path::shown_name`), byte for byte the text itself when it holds none.
/// The field keeps the real text, so a size join or a sort still reads the row's own name.
pub(crate) fn shown<S: serde::Serializer>(text: &str, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&cmdr_fs::app_path::shown_name(text))
}

/// [`shown`] for an optional name.
pub(crate) fn shown_opt<S: serde::Serializer>(text: &Option<String>, serializer: S) -> Result<S::Ok, S::Error> {
    match text {
        Some(text) => shown(text, serializer),
        None => serializer.serialize_none(),
    }
}

/// `serde(serialize_with)` for a result's `location`: `{ volumeId, path }` with `path` [`shown`]
/// and `unaddressable: true` beside it when the path holds an escape, so a folder the agent can't
/// name back says so. Byte for byte `Location`'s own shape for every path holding none.
pub(crate) fn shown_location<S: serde::Serializer>(
    location: &crate::location::Location,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct ShownLocation<'a> {
        volume_id: &'a str,
        #[serde(serialize_with = "shown")]
        path: &'a str,
        #[serde(skip_serializing_if = "is_false")]
        unaddressable: bool,
    }
    serde::Serialize::serialize(
        &ShownLocation {
            volume_id: &location.volume_id,
            path: &location.path,
            unaddressable: holds_escape(&location.path),
        },
        serializer,
    )
}

/// `serde(skip_serializing_if)` predicate for a count that carries no information
/// when it's zero (an `offset` nobody paged past).
pub(crate) fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// Join a child name onto a parent directory path, avoiding a doubled slash at the
/// filesystem root. The parent is already tilde-expanded and index-normalized.
pub(crate) fn join_child_path(parent: &str, name: &str) -> String {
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

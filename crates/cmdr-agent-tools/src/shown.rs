//! Serde helpers for the model-facing JSON: the terse-field predicates, and the shown
//! form of an app path's or name's text. `crates/cmdr-tools/DETAILS.md` § "An agent's path".

/// `serde(skip_serializing_if)` predicate for a `bool` field that should only
/// serialize when `true` (keeps the model-facing JSON terse). The stdlib `Not::not`
/// takes `bool` by value, not `&bool`, so serde needs this shim.
pub fn is_false(b: &bool) -> bool {
    !*b
}

/// `serde(skip_serializing_if)` predicate for a count that carries no information
/// when it's zero (an `offset` nobody paged past).
pub(crate) fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// Whether an app path's or name's wire text holds an escape (a byte or unit no text spells), so
/// an agent reads it in its shown form ([`shown`]) and can't address it by that text: the DTO
/// marks the entry `unaddressable: true`. A model can't be trusted to echo a plane-16 code point
/// back intact, and the shown form's U+FFFD names no file (the app's path door refuses it typed
/// when a sibling shows as it).
pub fn holds_escape(text: &str) -> bool {
    text.chars().any(cmdr_fs::app_path::is_escape)
}

/// `serde(serialize_with)` for an app path's or name's wire text an agent reads: every escape as
/// U+FFFD (`cmdr_fs::app_path::shown_name`), byte for byte the text itself when it holds none.
/// The field keeps the real text, so a size join or a sort still reads the row's own name.
pub fn shown<S: serde::Serializer>(text: &str, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&cmdr_fs::app_path::shown_name(text))
}

/// [`shown`] for an optional name.
pub fn shown_opt<S: serde::Serializer>(text: &Option<String>, serializer: S) -> Result<S::Ok, S::Error> {
    match text {
        Some(text) => shown(text, serializer),
        None => serializer.serialize_none(),
    }
}

/// `serde(serialize_with)` for a result's `location`: `{ volumeId, path }` with `path` [`shown`]
/// and `unaddressable: true` beside it when the path holds an escape, so a folder the agent can't
/// name back says so. Byte for byte `Location`'s own shape for every path holding none.
pub fn shown_location<S: serde::Serializer>(
    location: &crate::place::Location,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_predicates_skip_only_the_empty_value() {
        assert!(is_false(&false));
        assert!(!is_false(&true));
        assert!(is_zero(&0));
        assert!(!is_zero(&3));
    }

    #[test]
    fn plain_text_holds_no_escape_and_shows_as_itself() {
        assert!(!holds_escape("photos/2024 trip.jpg"));
        let shown_text = shown("photos/2024 trip.jpg", serde_json::value::Serializer).expect("serializes");
        assert_eq!(shown_text, serde_json::json!("photos/2024 trip.jpg"));
        let none = shown_opt(&None, serde_json::value::Serializer).expect("serializes");
        assert_eq!(none, serde_json::Value::Null);
    }
}

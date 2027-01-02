//! How much of an executable's machine code each crate is behind, for the size budget to name what
//! grew (`scripts/mac-app-size/CLAUDE.md`).

use std::collections::BTreeMap;

use cmdr_symbols::Functions;

/// Bytes of machine code per crate, as a JSON object. A function runs until the next one starts.
pub(crate) fn by_crate(read: &Functions) -> String {
    let ends = read
        .functions
        .iter()
        .skip(1)
        .map(|&(start, _)| start)
        .chain([read.text_end]);
    let mut sizes: BTreeMap<&str, u64> = BTreeMap::new();
    for ((start, name), end) in read.functions.iter().zip(ends) {
        *sizes.entry(crate_behind(name)).or_default() += u64::from(end.saturating_sub(*start));
    }
    // Crate names are identifiers, so there's nothing to escape.
    let lines: Vec<String> = sizes
        .iter()
        .map(|(name, bytes)| format!("  \"{name}\": {bytes}"))
        .collect();
    format!("{{\n{}\n}}\n", lines.join(",\n"))
}

/// Whose function this is, going by its name: the first of our crates in it, since a library's generic
/// code is there because of the type we gave it (`core::ptr::drop_in_place::<cmdr_index::Scan>`), else
/// the first crate that isn't Rust's own, else `std`. A C function has no path, and reads as `c`.
fn crate_behind(name: &str) -> &str {
    let mut first_library = None;
    let mut any = false;
    for root in path_roots(name) {
        any = true;
        if root.starts_with("cmdr") {
            return root;
        }
        if first_library.is_none() && !matches!(root, "core" | "alloc" | "std") {
            first_library = Some(root);
        }
    }
    first_library.unwrap_or(if any { "std" } else { "c" })
}

/// The first segment of each path in a demangled name: `core` and `tokio` in
/// `core::ptr::drop_in_place::<tokio::task::Id>`.
fn path_roots(name: &str) -> impl Iterator<Item = &str> {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    name.match_indices("::").filter_map(move |(at, _)| {
        let before = name.get(..at)?;
        let word_at = before.rfind(|c: char| !is_word(c)).map_or(0, |i| i + 1);
        let word = before.get(word_at..)?;
        let starts_a_path = !before.get(..word_at)?.ends_with("::");
        (starts_a_path && !word.is_empty()).then_some(word)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_function_counts_for_the_crate_behind_it() {
        for (name, expected) in [
            ("cmdr_lib::run", "cmdr_lib"),
            ("core::ptr::drop_in_place::<cmdr_index::scan::Scan>", "cmdr_index"),
            (
                "<alloc::vec::Vec<tokio::task::Id> as core::ops::drop::Drop>::drop",
                "tokio",
            ),
            ("<serde_json::Value as core::fmt::Debug>::fmt", "serde_json"),
            ("core::slice::sort::stable::driftsort_main::<u32>", "std"),
            ("sqlite3_step", "c"),
            ("-[CmdrView drawRect:]", "c"),
        ] {
            assert_eq!(crate_behind(name), expected, "{name}");
        }
    }

    #[test]
    fn a_function_runs_until_the_next_one() {
        let read = Functions {
            uuid: [0; 16],
            text_end: 100,
            functions: vec![
                (10, "cmdr_lib::a".to_string()),
                (30, "sqlite3_step".to_string()),
                (40, "cmdr_lib::b".to_string()),
            ],
        };
        assert_eq!(by_crate(&read), "{\n  \"c\": 10,\n  \"cmdr_lib\": 80\n}\n");
    }
}

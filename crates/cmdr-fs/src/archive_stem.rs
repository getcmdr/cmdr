//! What an archive is called without its suffix: the name of the folder an
//! extract makes for it.

use super::{ArchiveExtensions, SNIFFED_SUFFIXES, extensions, matching_suffix_in};

/// The name of the folder an archive called `name` unpacks into: `name` without
/// its archive suffix (built in or added), and without a RAR set's part number
/// (`photos.tar.gz`, `photos.part01.rar`, and `photos.rar` are all `photos`), in
/// the case it's spelled in.
///
/// ❗ Always usable as a folder's name wherever `name` is usable as a file's: the
/// spaces and dots a cut leaves at the end go too (`photos .zip`), because Windows
/// and an SMB server refuse them in a folder's name, and when nothing is left the
/// answer is `name` whole.
pub fn archive_stem(name: &str) -> &str {
    extensions::with_table(|table| stem_in(table, name))
}

/// [`archive_stem`] under `table` rather than the table in force.
fn stem_in<'a>(table: &ArchiveExtensions, name: &'a str) -> &'a str {
    let cut = matching_suffix_in(table, name)
        .map(|(length, _)| length)
        .or_else(|| sniffed_suffix_length(name));
    let Some((stem, suffix)) = cut.and_then(|cut| name.split_at_checked(name.len().checked_sub(cut)?)) else {
        return name;
    };
    let stem = if [".rar", ".exe"].iter().any(|one| suffix.eq_ignore_ascii_case(one)) {
        without_part_number(stem)
    } else {
        stem
    };
    match stem.trim_end_matches(|c: char| c == '.' || c.is_whitespace()) {
        "" => name,
        usable => usable,
    }
}

/// How long the sniff-confirmed suffix of `name` is (a self-extracting `.exe`),
/// with a real stem in front of it.
fn sniffed_suffix_length(name: &str) -> Option<usize> {
    SNIFFED_SUFFIXES
        .iter()
        .map(|(suffix, _)| suffix)
        .find(|suffix| before_ending(name, suffix).is_some_and(|stem| !stem.is_empty()))
        .map(|suffix| suffix.len())
}

/// `name` without the ASCII `ending` it carries in any case.
fn before_ending<'a>(name: &'a str, ending: &str) -> Option<&'a str> {
    let (before, tail) = name.split_at_checked(name.len().checked_sub(ending.len())?)?;
    tail.eq_ignore_ascii_case(ending).then_some(before)
}

/// `stem` without a RAR set's `.partN`, when something is left of it.
fn without_part_number(stem: &str) -> &str {
    let numbered = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    match before_ending(numbered, ".part") {
        Some(before) if !before.is_empty() && numbered.len() < stem.len() => before,
        _ => stem,
    }
}

#[cfg(test)]
#[path = "archive_stem_test.rs"]
mod tests;

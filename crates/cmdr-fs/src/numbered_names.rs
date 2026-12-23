//! The ` (N)` numbering every new name that would clash takes: `photo (1).jpg`, `w (2).zip`.
//! The rule alone, no disk: whoever numbers a name probes or claims each candidate itself (the
//! write engine's `unique_name.rs`, the Compress dialog's suggestion).

use std::ffi::{OsStr, OsString};

/// Builds the `counter`-th candidate name under the shared ` (N)` dedup
/// convention: `counter == 0` is the bare `stem[.ext]`, `1..` appends ` (N)`
/// before the extension. This is the ONE place the convention is written: every
/// search in the write engine, the clipboard-paste writer, and the Compress
/// dialog's suggestion go through it, so the numbering paths can't drift.
pub fn numbered_name(stem: &str, ext: Option<&str>, counter: u32) -> String {
    numbered_native_name(stem.as_ref(), ext.map(AsRef::as_ref), counter)
        .into_string()
        .expect("text parts joined with ASCII stay text")
}

/// [`numbered_name`] for a native name, which may not be text (a Linux name that
/// isn't UTF-8): the parts' own bytes, joined.
pub fn numbered_native_name(stem: &OsStr, ext: Option<&OsStr>, counter: u32) -> OsString {
    let mut name = stem.to_os_string();
    if counter > 0 {
        name.push(format!(" ({counter})"));
    }
    if let Some(ext) = ext {
        name.push(".");
        name.push(ext);
    }
    name
}

/// The names a NEW file called `leaf` may take instead while its own is taken, in order:
/// `w.zip`, then `w (1).zip`, `w (2).zip`, and `photos (1).zip` goes on at `photos (2).zip`.
/// For a caller that only suggests a name (the Compress dialog's archive), on any volume:
/// it probes each itself and claims none.
pub fn numbered_file_names(leaf: &str) -> impl Iterator<Item = String> + use<'_> {
    let (stem, extension) = split_extension(leaf);
    let (base, first) = split_sequence(stem);
    (first..=u32::MAX).map(move |counter| numbered_name(base, extension, counter))
}

/// Reads a trailing ` (N)` off a file stem so a search *continues* the series
/// rather than nesting inside it: duplicating `photo (1).jpg` gives
/// `photo (2).jpg`, never `photo (1) (1).jpg`. Returns the base to number from
/// and the first counter to try.
///
/// The only rule for what a sequence IS. The write engine's searches reach it
/// through their own `NameCandidates` rather than calling it directly.
///
/// What counts as a sequence is deliberately narrow, because everything else is
/// somebody's filename:
/// - The separating space is required, and the digits must be ASCII, so
///   `Report (final).pdf`, `photo(1).jpg`, and `photo (+1).jpg` are all plain text.
/// - Zero padding isn't a format to preserve: `photo (007)` continues at `(8)`.
/// - A number with no `u32` successor (too large to parse, or `u32::MAX`) is
///   plain text too, which also keeps the returned counter always advanceable.
pub fn split_sequence(stem: &str) -> (&str, u32) {
    let (base_len, next) = split_sequence_bytes(stem.as_bytes());
    // The cut sits just before an ASCII ` (`, always a char boundary.
    (&stem[..base_len], next)
}

/// [`split_sequence`] for a native stem: the base, its own bytes, and the counter.
pub fn split_native_sequence(stem: &OsStr) -> (&OsStr, u32) {
    let bytes = stem.as_encoded_bytes();
    let (base_len, next) = split_sequence_bytes(bytes);
    // SAFETY: `bytes` came from `as_encoded_bytes` on a valid `OsStr`, and the cut
    // sits immediately before the ASCII ` (` that `split_sequence_bytes` matched (or
    // at the end), which `OsStr::from_encoded_bytes_unchecked` documents as a valid
    // split: just before a non-empty valid UTF-8 substring.
    (unsafe { OsStr::from_encoded_bytes_unchecked(&bytes[..base_len]) }, next)
}

/// The one sequence rule, on bytes: the base's length and the first counter to try.
/// The sequence is ASCII, so this reads a stem's text and a native name's encoded
/// bytes alike.
fn split_sequence_bytes(stem: &[u8]) -> (usize, u32) {
    if let Some(without_close) = stem.strip_suffix(b")")
        && let Some(open) = without_close.windows(2).rposition(|pair| pair == b" (")
        && let digits = &without_close[open + 2..]
        && !digits.is_empty()
        && digits.iter().all(u8::is_ascii_digit)
        && let Ok(current) = std::str::from_utf8(digits).unwrap_or_default().parse::<u32>()
        && let Some(next) = current.checked_add(1)
    {
        return (open, next);
    }
    (stem.len(), 1)
}

/// `name` split at its extension's dot, as `Path::file_stem` and `Path::extension` split it.
pub fn split_extension(name: &str) -> (&str, Option<&str>) {
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && name != ".." => (stem, Some(extension)),
        _ => (name, None),
    }
}

#[cfg(test)]
#[path = "numbered_names_test.rs"]
mod tests;

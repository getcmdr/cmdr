//! Reads the records `GetFileInformationByHandleEx(FileStreamInfo)` writes: one per stream, each
//! a header and the stream's full name (`::$DATA` for the file's own bytes, `:tags:$DATA` for a
//! named one). Pure and bounds-checked, so every OS tests it.

use std::ffi::OsStr;

use super::super::is_windows_own;
use crate::metadata::is_sync_note;

/// Where `FILE_STREAM_INFO`'s fields sit (asserted against `windows-sys` in the Windows arm).
pub(super) const NEXT_ENTRY_OFFSET: usize = 0;
pub(super) const STREAM_NAME_LENGTH: usize = 4;
pub(super) const STREAM_NAME: usize = 24;

/// Whether `records` name a stream beside the file's own bytes and mere [bookkeeping](is_bookkeeping). `None`
/// once a record makes no sense: what the caller makes of that depends on what it decides.
pub(super) fn names_an_extra_stream(records: &[u8]) -> Option<bool> {
    let word = |at: usize| -> Option<usize> {
        let bytes = records.get(at..at.checked_add(4)?)?;
        usize::try_from(u32::from_le_bytes(bytes.try_into().ok()?)).ok()
    };
    let mut at = 0;
    loop {
        let next = word(at + NEXT_ENTRY_OFFSET)?;
        let length = word(at + STREAM_NAME_LENGTH)?;
        let start = at.checked_add(STREAM_NAME)?;
        if is_extra(records.get(start..start.checked_add(length)?)?)? {
            return Some(true);
        }
        if next == 0 {
            return Some(false);
        }
        at = at.checked_add(next)?;
    }
}

/// Whether the UTF-16 stream name `:name:$TYPE` is one that counts; `None` for text of another
/// shape. An empty name is a list with nothing in it.
fn is_extra(name: &[u8]) -> Option<bool> {
    let units: Vec<u16> = name
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let text = String::from_utf16_lossy(&units);
    if text.is_empty() {
        return Some(false);
    }
    let name = text.strip_prefix(':')?.split(':').next()?;
    Some(!name.is_empty() && !is_bookkeeping(name))
}

/// Whether the stream called `name` says nothing a person would miss: Windows' own, or a sync app's
/// note on a file it holds, which Dropbox puts on every one.
fn is_bookkeeping(name: &str) -> bool {
    // allowed-native-text: a stream's name, not a path
    is_windows_own(name) || is_sync_note(OsStr::new(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The records Windows writes for `names`, each 8-byte aligned.
    fn records(names: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        for (i, name) in names.iter().enumerate() {
            let units: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let length = STREAM_NAME + units.len();
            let padded = length.next_multiple_of(8);
            let next = if i + 1 == names.len() { 0 } else { padded };
            out.extend(u32::try_from(next).unwrap().to_le_bytes());
            out.extend(u32::try_from(units.len()).unwrap().to_le_bytes());
            out.extend([0; 16]);
            out.extend(units);
            out.resize(out.len() + padded - length, 0);
        }
        out
    }

    #[test]
    fn a_named_stream_counts_and_the_files_own_bytes_and_windows_and_sync_apps_own_marks_dont() {
        for (names, extra) in [
            (&["::$DATA"][..], false),
            (&["::$DATA", ":Zone.Identifier:$DATA"], false),
            (&["::$DATA", ":zone.identifier:$DATA"], false),
            (&["::$DATA", ":extra:$DATA"], true),
            (&["::$DATA", ":Zone.Identifier:$DATA", ":extra:$DATA"], true),
            // A folder has no bytes of its own.
            (&[":tags:$DATA"], true),
            (&["::$DATA", ":Zone.Identifier.bak:$DATA"], true),
            // What Edge adds to a download, and Explorer to its thumbnail cache.
            (&["::$DATA", ":Zone.Identifier:$DATA", ":SmartScreen:$DATA"], false),
            (&["::$DATA", ":encryptable:$DATA"], false),
            (&["::$DATA", ":SmartScreen:$DATA", ":extra:$DATA"], true),
            // What Dropbox puts on every file it syncs, and the tags it keeps for a Mac there.
            (&["::$DATA", ":com.dropbox.attrs:$DATA"], false),
            (
                &[
                    "::$DATA",
                    ":com.dropbox.attributes:$DATA",
                    ":com.dropbox.internal:$DATA",
                ],
                false,
            ),
            (
                &["::$DATA", ":com.dropbox.attrs:$DATA", ":com.dropbox.ignored:$DATA"],
                true,
            ),
            (&["::$DATA", ":com.dropbox.apple.metadata._kMDItemUserTags:$DATA"], true),
        ] {
            assert_eq!(names_an_extra_stream(&records(names)), Some(extra), "{names:?}");
        }
    }

    /// A buffer that ends early, or holds nothing, says nothing: ❌ never "no stream", which a
    /// permanent delete would act on.
    #[test]
    fn a_record_that_makes_no_sense_is_no_answer() {
        let whole = records(&["::$DATA", ":extra:$DATA"]);
        assert_eq!(names_an_extra_stream(&[]), None);
        assert_eq!(names_an_extra_stream(&whole[..whole.len() - 8]), None);
        let mut far = records(&["::$DATA"]);
        far[..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(names_an_extra_stream(&far), None);
        assert_eq!(names_an_extra_stream(&records(&["no colon"])), None);
        // A stream found before the nonsense still counts.
        let mut found = records(&[":extra:$DATA", "::$DATA"]);
        found.truncate(found.len() - 8);
        assert_eq!(names_an_extra_stream(&found), Some(true));
    }

    /// A list the filesystem filled nothing into: every byte is still zero.
    #[test]
    fn an_empty_list_names_no_stream() {
        assert_eq!(names_an_extra_stream(&[0; 64]), Some(false));
    }
}

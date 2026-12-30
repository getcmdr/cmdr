//! Reads the records `GetFileInformationByHandleEx(FileStreamInfo)` writes: one per stream, each
//! a header and the stream's full name (`::$DATA` for the file's own bytes, `:tags:$DATA` for a
//! named one). Pure and bounds-checked, so every OS tests it.

use std::ffi::OsStr;
use std::ops::ControlFlow;

use super::super::is_windows_own;
use crate::metadata::is_sync_note;
use crate::metadata::stream_names::{is_cleared, xattr_of_stream};

/// Where `FILE_STREAM_INFO`'s fields sit (asserted against `windows-sys` in the Windows arm).
pub(super) const NEXT_ENTRY_OFFSET: usize = 0;
pub(super) const STREAM_NAME_LENGTH: usize = 4;
pub(super) const STREAM_SIZE: usize = 8;
pub(super) const STREAM_NAME: usize = 24;

/// One stream of an item beside its own bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NamedStream {
    /// Its name alone (`Zone.Identifier`), in the units NTFS holds, which needn't be text.
    pub(crate) name: Vec<u16>,
    /// How many bytes are in it.
    pub(crate) size: u64,
}

/// Walks `records`, handing `visit` each stream's name as Windows spells it (`:tags:$DATA`) and its
/// size, until it breaks. `None` once a record makes no sense.
fn walk<B>(records: &[u8], mut visit: impl FnMut(&[u16], u64) -> ControlFlow<B>) -> Option<ControlFlow<B>> {
    let word = |at: usize| -> Option<usize> {
        let bytes = records.get(at..at.checked_add(4)?)?;
        usize::try_from(u32::from_le_bytes(bytes.try_into().ok()?)).ok()
    };
    let mut at = 0;
    loop {
        let next = word(at + NEXT_ENTRY_OFFSET)?;
        let length = word(at + STREAM_NAME_LENGTH)?;
        let size = records.get(at + STREAM_SIZE..at + STREAM_SIZE + 8)?;
        let size = u64::from_le_bytes(size.try_into().ok()?);
        let start = at.checked_add(STREAM_NAME)?;
        let units: Vec<u16> = records
            .get(start..start.checked_add(length)?)?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        if let ControlFlow::Break(found) = visit(&units, size) {
            return Some(ControlFlow::Break(found));
        }
        if next == 0 {
            return Some(ControlFlow::Continue(()));
        }
        at = at.checked_add(next)?;
    }
}

/// Whether `records` name a stream beside the file's own bytes and mere [bookkeeping](is_bookkeeping). `None`
/// once a record makes no sense: what the caller makes of that depends on what it decides.
pub(super) fn names_an_extra_stream(records: &[u8]) -> Option<bool> {
    let walked = walk(records, |name, size| match is_extra(name, size) {
        Some(false) => ControlFlow::Continue(()),
        answer => ControlFlow::Break(answer),
    })?;
    match walked {
        ControlFlow::Break(answer) => answer,
        ControlFlow::Continue(()) => Some(false),
    }
}

/// Whether `records` name a stream that counts and that no attribute is kept in
/// (`crate::metadata::stream_names`). `None` once a record makes no sense.
pub(super) fn names_another_programs_stream(records: &[u8]) -> Option<bool> {
    let streams = named_streams(records)?;
    // ❗ A name that is no text is no attribute's: nothing carries it as one.
    Some(streams.iter().any(|stream| match String::from_utf16(&stream.name) {
        Ok(name) => counts(&name, stream.size) && xattr_of_stream(&name).is_none(),
        Err(_) => true,
    }))
}

/// Every named stream of data in `records`. `None` once a record makes no sense.
pub(super) fn named_streams(records: &[u8]) -> Option<Vec<NamedStream>> {
    const COLON: u16 = b':' as u16;
    let mut streams = Vec::new();
    let walked = walk(records, |full, size| {
        if full.is_empty() {
            return ControlFlow::Continue(());
        }
        let mut parts = full.split(|unit| *unit == COLON);
        let (Some([]), Some(name), Some(kind), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
            return ControlFlow::Break(());
        };
        if !name.is_empty() && kind.iter().copied().eq("$DATA".encode_utf16()) {
            streams.push(NamedStream {
                name: name.to_vec(),
                size,
            });
        }
        ControlFlow::Continue(())
    })?;
    walked.is_continue().then_some(streams)
}

/// Whether `name` can only be read as one stream's name, whatever path it's put behind. ❗ An empty
/// one is the item's own bytes, and a separator leads somewhere else.
pub(super) fn names_one_stream(name: &[u16]) -> bool {
    !name.is_empty()
        && !name
            .iter()
            .any(|unit| [0, b'/', b'\\', b':'].map(u16::from).contains(unit))
}

/// Whether the UTF-16 stream name `:name:$TYPE`, `size` bytes long, is one that counts; `None` for
/// text of another shape. An empty name is a list with nothing in it.
fn is_extra(name: &[u16], size: u64) -> Option<bool> {
    let text = String::from_utf16_lossy(name);
    if text.is_empty() {
        return Some(false);
    }
    let name = text.strip_prefix(':')?.split(':').next()?;
    Some(!name.is_empty() && counts(name, size))
}

/// Whether a person could miss the stream called `name`, of `size` bytes: not mere
/// [bookkeeping](is_bookkeeping), nor an attribute that was [cleared](is_cleared).
pub(super) fn counts(name: &str, size: u64) -> bool {
    !is_bookkeeping(name) && !xattr_of_stream(name).is_some_and(|xattr| is_cleared(&xattr, size))
}

/// Whether the stream called `name` says nothing a person would miss: Windows' own, or a sync app's
/// note on a file it holds, which Dropbox puts on every one. ❌ Not a Mac's quarantine: an app without
/// it is one Gatekeeper never checks.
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
            // What makes Gatekeeper check a downloaded app, and all an unzipped one wears.
            (&["::$DATA", ":com.apple.quarantine:$DATA"], true),
            (&["::$DATA", ":com.apple.metadata\u{F022}_kMDItemUserTags:$DATA"], true),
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

    #[test]
    fn every_named_stream_of_data_is_listed_with_its_size() {
        let mut bytes = records(&[
            "::$DATA",
            ":Zone.Identifier:$DATA",
            ":user.a:$DATA",
            "::$INDEX_ALLOCATION",
        ]);
        let second = usize::try_from(u32::from_le_bytes(bytes[..4].try_into().unwrap())).unwrap();
        bytes[second + STREAM_SIZE..second + STREAM_SIZE + 8].copy_from_slice(&26u64.to_le_bytes());
        let named = |name: &str, size| NamedStream {
            name: name.encode_utf16().collect(),
            size,
        };
        assert_eq!(
            named_streams(&bytes),
            Some(vec![named("Zone.Identifier", 26), named("user.a", 0)])
        );
        assert_eq!(named_streams(&[0; 64]), Some(Vec::new()), "a list with nothing in it");
        assert_eq!(named_streams(&records(&["no colon"])), None);
        assert_eq!(named_streams(&records(&[":a:b:$DATA"])), None);
        assert_eq!(named_streams(&bytes[..bytes.len() - 8]), None, "cut short");
    }

    /// A Mac clears Finder Info or a fork over a share by emptying its stream, so nobody lacks one.
    #[test]
    fn a_cleared_finder_info_or_fork_is_no_stream_to_lose() {
        for name in [":AFP_AfpInfo:$DATA", ":AFP_Resource:$DATA"] {
            let mut bytes = records(&[name]);
            assert_eq!(names_an_extra_stream(&bytes), Some(false), "{name}, empty");
            bytes[STREAM_SIZE] = 60;
            assert_eq!(
                names_an_extra_stream(&bytes),
                Some(true),
                "{name}, with something in it"
            );
        }
        assert_eq!(names_an_extra_stream(&records(&[":extra:$DATA"])), Some(true));
    }

    /// ❗ What a server says a stream is called goes into a path, on this computer's disk too.
    #[test]
    fn a_name_that_could_lead_anywhere_but_to_a_stream_is_none() {
        let named = |name: &str| names_one_stream(&name.encode_utf16().collect::<Vec<_>>());
        for name in ["", ":$DATA", "a:$DATA", "..\\..\\other.txt", "a/b", "a\0"] {
            assert!(!named(name), "{name:?}");
        }
        for name in [
            "Zone.Identifier",
            "com.apple.metadata\u{F022}_kMDItemUserTags",
            "$DATA",
            "..",
            "a. ",
        ] {
            assert!(named(name), "{name:?}");
        }
    }

    /// Finder tags, comments, and the rest of a Mac's attributes travel as attributes (#1375), so a copy
    /// that carries those leaves only the others behind (#2321).
    #[test]
    fn only_a_stream_that_holds_no_attribute_is_another_programs() {
        for (names, others) in [
            (&["::$DATA"][..], false),
            (&["::$DATA", ":Zone.Identifier:$DATA"], false),
            (&["::$DATA", ":com.dropbox.attrs:$DATA"], false),
            (&["::$DATA", ":com.apple.metadata\u{F022}_kMDItemUserTags:$DATA"], false),
            (
                &[
                    "::$DATA",
                    ":com.apple.metadata\u{F022}kMDItemFinderComment:$DATA",
                    ":user.note:$DATA",
                ],
                false,
            ),
            (&["::$DATA", ":AFP_AfpInfo:$DATA", ":AFP_Resource:$DATA"], false),
            (&["::$DATA", ":extra:$DATA"], true),
            (&[":AFP_AfpInfo:$DATA", ":extra:$DATA"], true),
        ] {
            assert_eq!(
                names_another_programs_stream(&records(names)),
                Some(others),
                "{names:?}"
            );
        }
        assert_eq!(names_another_programs_stream(&records(&["no colon"])), None);
        assert_eq!(names_another_programs_stream(&[0; 64]), Some(false));
        // Half a character, which nobody reads as an attribute's name.
        let mut half = records(&[":user.x:$DATA"]);
        half[STREAM_NAME + 12..STREAM_NAME + 14].copy_from_slice(&0xD800u16.to_le_bytes());
        assert_eq!(names_another_programs_stream(&half), Some(true));
    }

    /// A list the filesystem filled nothing into: every byte is still zero.
    #[test]
    fn an_empty_list_names_no_stream() {
        assert_eq!(names_an_extra_stream(&[0; 64]), Some(false));
    }
}

//! Reads the records `GetFileInformationByHandleEx(FileStreamInfo)` writes: one per stream, each
//! a header and the stream's full name (`::$DATA` for the file's own bytes, `:tags:$DATA` for a
//! named one). Pure and bounds-checked, so every OS tests it.

use super::super::ZONE_IDENTIFIER;

/// Where `FILE_STREAM_INFO`'s fields sit (asserted against `windows-sys` in the Windows arm).
pub(super) const NEXT_ENTRY_OFFSET: usize = 0;
pub(super) const STREAM_NAME_LENGTH: usize = 4;
pub(super) const STREAM_NAME: usize = 24;

/// Whether `records` name a stream beside the file's own bytes and [`ZONE_IDENTIFIER`]. A record
/// that makes no sense ends the read: a wrong "yes" would warn a person about nothing.
pub(super) fn names_an_extra_stream(records: &[u8]) -> bool {
    let word = |at: usize| -> Option<usize> {
        let bytes = records.get(at..at.checked_add(4)?)?;
        usize::try_from(u32::from_le_bytes(bytes.try_into().ok()?)).ok()
    };
    let mut at = 0;
    loop {
        let record = (|| {
            let next = word(at + NEXT_ENTRY_OFFSET)?;
            let length = word(at + STREAM_NAME_LENGTH)?;
            let start = at.checked_add(STREAM_NAME)?;
            Some((next, records.get(start..start.checked_add(length)?)?))
        })();
        let Some((next, name)) = record else {
            return false;
        };
        if is_extra(name) {
            return true;
        }
        if next == 0 {
            return false;
        }
        at += next;
    }
}

/// Whether the UTF-16 stream name `:name:$TYPE` is one that counts.
fn is_extra(name: &[u8]) -> bool {
    let units: Vec<u16> = name
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let text = String::from_utf16_lossy(&units);
    let Some(name) = text.strip_prefix(':').and_then(|rest| rest.split(':').next()) else {
        return false;
    };
    !name.is_empty() && !name.eq_ignore_ascii_case(ZONE_IDENTIFIER)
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
    fn a_named_stream_counts_and_the_files_own_bytes_and_the_download_mark_dont() {
        for (names, extra) in [
            (&["::$DATA"][..], false),
            (&["::$DATA", ":Zone.Identifier:$DATA"], false),
            (&["::$DATA", ":zone.identifier:$DATA"], false),
            (&["::$DATA", ":extra:$DATA"], true),
            (&["::$DATA", ":Zone.Identifier:$DATA", ":extra:$DATA"], true),
            // A folder has no bytes of its own.
            (&[":tags:$DATA"], true),
            (&["::$DATA", ":Zone.Identifier.bak:$DATA"], true),
        ] {
            assert_eq!(names_an_extra_stream(&records(names)), extra, "{names:?}");
        }
    }

    /// A buffer that ends early, or holds nothing, says nothing.
    #[test]
    fn a_record_that_makes_no_sense_is_no_stream() {
        let whole = records(&["::$DATA", ":extra:$DATA"]);
        assert!(!names_an_extra_stream(&[]));
        assert!(!names_an_extra_stream(&whole[..whole.len() - 8]));
        let mut far = records(&["::$DATA"]);
        far[..4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(!names_an_extra_stream(&far));
    }
}

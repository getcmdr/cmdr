//! The records `GetFileInformationByHandleEx(FileIdExtdDirectoryInfo)` packs into a buffer
//! (`FILE_ID_EXTD_DIR_INFO`), read with every offset checked, and what each entry is by its
//! attributes. Pure arithmetic over bytes, compiled into every OS's tests; `windows.rs`
//! fills the buffer and holds the layout against `windows-sys`'s struct.

use super::super::Kind;

/// Where each field sits in a record.
pub(crate) const NEXT_ENTRY_OFFSET: usize = 0;
pub(crate) const END_OF_FILE: usize = 40;
pub(crate) const FILE_ATTRIBUTES: usize = 56;
pub(crate) const FILE_NAME_LENGTH: usize = 60;
pub(crate) const REPARSE_POINT_TAG: usize = 68;
pub(crate) const FILE_ID: usize = 72;
pub(crate) const FILE_NAME: usize = 88;

const ATTRIBUTE_DIRECTORY: u32 = 0x10;
const ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
/// The name-surrogate bit of a reparse tag: the entry names ANOTHER one, so it's a link.
const NAME_SURROGATE: u32 = 0x2000_0000;

/// One entry as the folder's own records hold it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Record {
    /// The name, in UTF-16 units.
    pub(crate) name: Vec<u16>,
    pub(crate) kind: Kind,
    pub(crate) len: u64,
    /// The 128-bit file id, zero and all ones included (`FileId::from_listing` refuses those).
    pub(crate) node: u128,
}

/// Every record in `buffer`, without `.` and `..`, or `None` when one runs past its bounds or
/// makes no sense: the caller lists the folder another way, ❌ never with part of it.
pub(crate) fn records(buffer: &[u8]) -> Option<Vec<Record>> {
    let mut out = Vec::new();
    let mut rest = buffer;
    loop {
        let name_len = usize::try_from(u32_at(rest, FILE_NAME_LENGTH)?).ok()?;
        let name_end = FILE_NAME.checked_add(name_len)?;
        let (units, odd) = rest.get(FILE_NAME..name_end)?.as_chunks::<2>();
        if units.is_empty() || !odd.is_empty() {
            return None;
        }
        let name: Vec<u16> = units.iter().map(|unit| u16::from_le_bytes(*unit)).collect();
        if !is_dot_entry(&name) {
            out.push(Record {
                name,
                kind: kind_of(u32_at(rest, FILE_ATTRIBUTES)?, u32_at(rest, REPARSE_POINT_TAG)?)?,
                len: u64::try_from(i64::from_le_bytes(bytes_at(rest, END_OF_FILE)?)).ok()?,
                node: u128::from_le_bytes(bytes_at(rest, FILE_ID)?),
            });
        }
        match usize::try_from(u32_at(rest, NEXT_ENTRY_OFFSET)?).ok()? {
            0 => return Some(out),
            // Past this record's own end, so the loop always moves on.
            next if next >= name_end => rest = rest.get(next..)?,
            _ => return None,
        }
    }
}

/// Blanks the first record's fixed fields, so [`records`] refuses the buffer until a call fills
/// it: one that succeeds and writes nothing must not hand out its last answer again, forever.
pub(crate) fn forget(buffer: &mut [u64]) {
    let head = FILE_NAME.div_ceil(size_of::<u64>()).min(buffer.len());
    buffer[..head].fill(0);
}

fn is_dot_entry(name: &[u16]) -> bool {
    const DOT: u16 = b'.' as u16;
    matches!(name, [DOT] | [DOT, DOT])
}

fn u32_at(record: &[u8], at: usize) -> Option<u32> {
    bytes_at(record, at).map(u32::from_le_bytes)
}

fn bytes_at<const N: usize>(record: &[u8], at: usize) -> Option<[u8; N]> {
    record.get(at..)?.first_chunk().copied()
}

/// What an entry wearing `attributes` is, by `std`'s own rule for a Windows `FileType`: a
/// reparse point is a link only when its tag names another entry (a symlink, a junction), so a
/// OneDrive placeholder or a deduplicated file stays the file it is. `None` for a reparse point
/// with no tag: a server that left it out may mean a link, and a folder link read as a plain
/// folder sends the walk through it, round and round when it points back up.
fn kind_of(attributes: u32, tag: u32) -> Option<Kind> {
    let reparse = attributes & ATTRIBUTE_REPARSE_POINT != 0;
    if reparse && tag == 0 {
        return None;
    }
    Some(if reparse && tag & NAME_SURROGATE != 0 {
        Kind::Symlink
    } else if attributes & ATTRIBUTE_DIRECTORY != 0 {
        Kind::Dir
    } else {
        Kind::File
    })
}

#[cfg(test)]
#[path = "bulk_records_tests.rs"]
mod tests;

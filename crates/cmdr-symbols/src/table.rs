//! The symbol file: every function's start and name, compressed. Layout: `DETAILS.md` § The file.
//!
//! ❌ The reading half may not panic: the panic hook calls it. Every length is bounds-checked, and
//! the checksum is taken before the decoder sees a byte, so the decoder only ever runs on exactly
//! what [`encode`] wrote, which the writing command has already read back in full.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};

const MAGIC: &[u8; 8] = b"CMDRSYM1";
/// The fixed header's length: what a caller reads to learn whose symbols a file holds.
pub const HEAD_LEN: usize = 40;
/// The header's own checksum sits at its end and covers everything else in the file.
const CRC_AT: usize = 36;
/// What a file may be before we stop believing it: about 1.2 MB in a real release.
const MAX_FILE_LEN: u64 = 32 << 20;
/// Functions past this are a damaged count, not a real app (about 216,000 in 0.66.0).
const MAX_FUNCTIONS: u32 = 4_000_000;
/// The decoder's memory ceiling, over the 8 MiB dictionary of [`PRESET`].
const MEMORY_LIMIT_KIB: u32 = 32 << 10;
/// Preset 6: an 8 MiB dictionary, which is what decoding holds in memory at a panic.
const PRESET: u32 = 6;

/// The function an address falls in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name {
    /// The name as a Rust backtrace prints it, generics included, without the hash.
    pub name: String,
    /// Where the function starts, from the start of the image.
    pub start: u32,
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let field = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(field.try_into().ok()?))
}

/// The `LC_UUID` of the executable a symbol file was written for, from the file's first
/// [`HEAD_LEN`] bytes. `None` for anything that isn't a symbol file.
pub fn file_uuid(head: &[u8]) -> Option<[u8; 16]> {
    (head.get(..8)? == MAGIC).then_some(())?;
    head.get(8..24)?.try_into().ok()
}

/// How long the whole file says it is, from its first [`HEAD_LEN`] bytes.
pub fn file_len(head: &[u8]) -> Option<u64> {
    file_uuid(head)?;
    let len = (HEAD_LEN as u64).checked_add(u64::from(u32_at(head, 24)?))?;
    (len <= MAX_FILE_LEN).then_some(len)
}

fn checksum(file: &[u8]) -> Option<u32> {
    let mut crc = crc32fast::Hasher::new();
    crc.update(file.get(..CRC_AT)?);
    crc.update(file.get(HEAD_LEN..)?);
    Some(crc.finalize())
}

/// Writes the symbol file of the executable `uuid`. `functions` holds each function's start and
/// name, sorted by start with no start twice; `text_end` is where the last one ends.
pub fn encode(uuid: [u8; 16], text_end: u32, functions: &[(u32, String)]) -> io::Result<Vec<u8>> {
    let mut table = Vec::new();
    let mut names = Vec::new();
    let mut ids: HashMap<&str, usize> = HashMap::new();
    let mut previous_start = 0u32;
    let mut previous_name: Option<&str> = None;
    let mut count = 0u32;
    for (start, name) in functions {
        if name.as_bytes().contains(&0) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a symbol name holds a NUL"));
        }
        // Neighbors with one name read the same as one function, and there are many.
        if previous_name == Some(name.as_str()) {
            continue;
        }
        let delta = start
            .checked_sub(previous_start)
            .filter(|&delta| delta > 0 || count == 0)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the functions aren't sorted by start"))?;
        put_varint(&mut table, delta);
        // 0 for a name not seen before, else how many names back it is.
        let known = ids.len();
        match ids.get(name.as_str()) {
            Some(&id) => put_varint(&mut table, u32::try_from(known - id).map_err(io::Error::other)?),
            None => {
                put_varint(&mut table, 0);
                ids.insert(name, known);
                names.extend_from_slice(name.as_bytes());
                names.push(0);
            }
        }
        previous_start = *start;
        previous_name = Some(name);
        count += 1;
    }

    let mut writer = lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::with_preset(PRESET))?;
    writer.write_all(&table)?;
    writer.write_all(&names)?;
    let payload = writer.finish()?;

    let mut file = Vec::with_capacity(HEAD_LEN + payload.len());
    file.extend_from_slice(MAGIC);
    file.extend_from_slice(&uuid);
    for field in [
        u32::try_from(payload.len()).map_err(io::Error::other)?,
        count,
        text_end,
        0,
    ] {
        file.extend_from_slice(&field.to_le_bytes());
    }
    file.extend_from_slice(&payload);
    let crc = checksum(&file).ok_or_else(|| io::Error::other("the header is short"))?;
    if let Some(field) = file.get_mut(CRC_AT..HEAD_LEN) {
        field.copy_from_slice(&crc.to_le_bytes());
    }
    Ok(file)
}

/// The function holding each of `offsets` (from the start of the image), in order. `None` for the
/// whole call when `file` isn't the intact symbol file of the executable `uuid`; `None` for an
/// offset no function holds.
///
/// Pass a return address minus one, so a call that ends its function doesn't name the next.
///
/// It reads the names in one pass and keeps only the ones asked for, so it holds the decoder's
/// dictionary and the table of starts, never the 28 MB of names.
pub fn names_at(file: &[u8], uuid: [u8; 16], offsets: &[u64]) -> Option<Vec<Option<Name>>> {
    (file_uuid(file)? == uuid).then_some(())?;
    (file_len(file)? == u64::try_from(file.len()).ok()?).then_some(())?;
    (checksum(file)? == u32_at(file, CRC_AT)?).then_some(())?;
    let count = u32_at(file, 28)?;
    (count <= MAX_FUNCTIONS).then_some(())?;
    let text_end = u32_at(file, 32)?;

    let decoder = lzma_rust2::XzReader::new_mem_limit(file.get(HEAD_LEN..)?, false, MEMORY_LIMIT_KIB);
    let mut payload = BufReader::with_capacity(64 << 10, decoder);

    // `(start, name id)`, sorted by start as written.
    let mut functions: Vec<(u32, u32)> = Vec::with_capacity(usize::try_from(count).ok()?);
    let mut start = 0u32;
    let mut known = 0u32;
    for _ in 0..count {
        start = start.checked_add(take_varint(&mut payload)?)?;
        let id = match take_varint(&mut payload)? {
            0 => {
                known = known.checked_add(1)?;
                known - 1
            }
            back => known.checked_sub(back)?,
        };
        functions.push((start, id));
    }

    let found: Vec<Option<(u32, u32)>> = offsets
        .iter()
        .map(|&offset| {
            let offset = u32::try_from(offset).ok().filter(|&offset| offset < text_end)?;
            let index = functions
                .partition_point(|&(start, _)| start <= offset)
                .checked_sub(1)?;
            functions.get(index).copied()
        })
        .collect();

    let mut wanted: Vec<u32> = found.iter().flatten().map(|&(_, id)| id).collect();
    wanted.sort_unstable();
    wanted.dedup();
    let mut texts: HashMap<u32, String> = HashMap::with_capacity(wanted.len());
    let mut next_id = 0u32;
    let mut text = Vec::new();
    for id in wanted {
        while next_id < id {
            skip_name(&mut payload)?;
            next_id = next_id.checked_add(1)?;
        }
        text.clear();
        payload.read_until(0, &mut text).ok()?;
        (text.pop()? == 0).then_some(())?;
        next_id = next_id.checked_add(1)?;
        texts.insert(id, String::from_utf8(text.clone()).ok()?);
    }

    Some(
        found
            .into_iter()
            .map(|hit| {
                let (start, id) = hit?;
                let name = texts.get(&id)?.clone();
                Some(Name { name, start })
            })
            .collect(),
    )
}

/// Reads past one NUL-terminated name without keeping it.
fn skip_name(payload: &mut impl BufRead) -> Option<()> {
    loop {
        let buffer = payload.fill_buf().ok()?;
        if buffer.is_empty() {
            return None;
        }
        let (used, done) = match buffer.iter().position(|&byte| byte == 0) {
            Some(at) => (at + 1, true),
            None => (buffer.len(), false),
        };
        payload.consume(used);
        if done {
            return Some(());
        }
    }
}

fn put_varint(out: &mut Vec<u8>, mut value: u32) {
    while value > 0x7f {
        out.push((value & 0x7f) as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn take_varint(payload: &mut impl Read) -> Option<u32> {
    let mut value = 0u64;
    for shift in [0, 7, 14, 21, 28] {
        let mut byte = [0u8; 1];
        payload.read_exact(&mut byte).ok()?;
        value |= u64::from(byte[0] & 0x7f) << shift;
        if byte[0] & 0x80 == 0 {
            return u32::try_from(value).ok();
        }
    }
    None
}

#[cfg(test)]
#[path = "table_tests.rs"]
mod tests;

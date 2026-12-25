//! The records of a pax header, read by the length each one gives, and the numbers a tar's
//! headers spell.
//!
//! A record is `<length> <key>=<value>\n`, where the length counts the whole
//! record. ❗ Only that length says where it ends: a value is any bytes, so a
//! file name or an xattr may hold a newline. The `tar` crate cuts records at
//! newlines (0.4.47), loses such a one, and falls back to the header's own
//! fields, where a long name is cut off and a big size is 0. So the crate never
//! gets to see one ([`super::tar_input`]).

/// The records of one pax header, in its own bytes.
#[derive(Default)]
pub(super) struct PaxRecords(Vec<u8>);

/// One that isn't `<length> <key>=<value>\n`. What comes after it is lost too.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Malformed;

impl PaxRecords {
    pub(super) fn new(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    /// Every record's key and value, in order, up to the first malformed one.
    pub(super) fn iter(&self) -> impl Iterator<Item = Result<(&[u8], &[u8]), Malformed>> {
        let mut rest = self.0.as_slice();
        std::iter::from_fn(move || {
            // Some writers pad with NULs inside the size they give.
            if matches!(rest.first(), None | Some(0)) {
                return None;
            }
            let Some((record, after)) = split_record(rest) else {
                rest = &[];
                return Some(Err(Malformed));
            };
            rest = after;
            Some(Ok(record))
        })
    }

    /// The value `key` ends up with: the last one counts. `None` for an empty
    /// one too, which takes back an earlier one.
    pub(super) fn get(&self, key: &str) -> Option<&[u8]> {
        self.last(key).filter(|value| !value.is_empty())
    }

    /// Whether some record can't be read, so whatever it said is missing.
    pub(super) fn is_damaged(&self) -> bool {
        self.iter().any(|record| record.is_err())
    }

    /// The `size` record: `None` when there's none, and `Err` for one that is no
    /// size. ❗ Never the header's size for that: the header says 0 where the
    /// record matters.
    pub(super) fn size(&self) -> Option<Result<u64, Malformed>> {
        self.last("size").map(|value| number(value).ok_or(Malformed))
    }

    fn last(&self, key: &str) -> Option<&[u8]> {
        self.iter()
            .map_while(Result::ok)
            .filter(|(name, _)| *name == key.as_bytes())
            .last()
            .map(|(_, value)| value)
    }
}

/// A size or offset as pax spells it: decimal digits alone, and within what a
/// file can have (`tar` refuses the same).
pub(super) fn number(digits: &[u8]) -> Option<u64> {
    if !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let number: u64 = std::str::from_utf8(digits).ok()?.parse().ok()?;
    i64::try_from(number).is_ok().then_some(number)
}

/// `number`, which the `tar` crate read from `field`, when it's what the field says
/// and a file can have it. GNU tar's binary form holds more than that, and the
/// crate reads only its low eight bytes, so more is damage, as `tar -x` has it.
pub(super) fn field_number(field: &[u8; 12], number: u64) -> Option<u64> {
    let is_whole = field[0] & 0x80 == 0 || field[..4] == [0x80, 0, 0, 0];
    (is_whole && i64::try_from(number).is_ok()).then_some(number)
}

/// The first record of `bytes` as its key and value, and what comes after it.
#[allow(
    clippy::type_complexity,
    reason = "a key, a value, and the rest, all slices of one buffer"
)]
fn split_record(bytes: &[u8]) -> Option<((&[u8], &[u8]), &[u8])> {
    let space = bytes.iter().take(20).position(|byte| *byte == b' ')?;
    let len = usize::try_from(number(&bytes[..space])?).ok()?;
    let (record, after) = bytes.split_at_checked(len)?;
    let body = record.get(space + 1..)?.strip_suffix(b"\n")?;
    let equals = body.iter().position(|byte| *byte == b'=')?;
    Some(((&body[..equals], &body[equals + 1..]), after))
}

#[cfg(test)]
#[path = "tar_pax_test.rs"]
mod tar_pax_test;

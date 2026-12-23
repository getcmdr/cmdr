//! Decodes the member names a tar or a cabinet records as bytes, with no
//! reliable say on their encoding: all of them in one encoding they share, once
//! the parser has seen every name. `DETAILS.md` § "Filename encoding".

use super::name_detect;
use super::name_encoding::ByteEncoding;
use super::raw::RawEntry;

/// A member name still in the archive's own bytes.
pub(super) struct UndecodedName {
    /// The index of its entry in the parse's output.
    pub(super) entry: usize,
    pub(super) bytes: Vec<u8>,
}

/// Decodes `undecoded` in one encoding they share, into their entries' names.
/// Only they vote on it, and only they change.
pub(super) fn decode_names<H>(entries: &mut [(RawEntry, H)], undecoded: &[UndecodedName]) {
    let encoding = shared_encoding(undecoded.iter().map(|name| &name.bytes));
    for name in undecoded {
        entries[name.entry].0.name = encoding.decode(&name.bytes);
    }
}

/// The encoding `names` read in. Shift_JIS needs one name only it explains, since
/// most accented names decode as it too; another encoding has to be recognized;
/// and Windows-1252 is the answer when unsure.
fn shared_encoding<B: AsRef<[u8]>>(names: impl Iterator<Item = B> + Clone) -> ByteEncoding {
    ByteEncoding::plainly_shared_by(names.clone())
        .or_else(|| name_detect::detect(names).map(ByteEncoding::Detected))
        .unwrap_or(ByteEncoding::Windows1252)
}

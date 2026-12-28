//! An extended attribute as an NTFS stream: which name it goes by there, which streams are one,
//! and the 60 bytes Finder Info sits in. Pure, so every OS tests it. Rule and sources:
//! `DETAILS.md` § "Extended attributes on Windows".
//!
//! **One rule for both directions.** [`xattr_of_stream`] takes a stream only when
//! [`stream_of_xattr`] gives back that same name, so a list, a read, a write, and a removal can't
//! disagree about whose a stream is, and none of them reaches another program's.

/// Finder's flags, a file's type and creator, and an icon's place: 32 bytes.
pub const FINDER_INFO_XATTR: &str = "com.apple.FinderInfo";
/// The resource fork.
pub const RESOURCE_FORK_XATTR: &str = "com.apple.ResourceFork";

/// The stream that holds Finder Info, 32 of its 60 bytes.
pub const AFP_INFO_STREAM: &str = "AFP_AfpInfo";
/// The stream that is the resource fork.
pub const AFP_RESOURCE_STREAM: &str = "AFP_Resource";

/// NTFS's own limit on a stream's name, in UTF-16 units.
const LONGEST_NAME: usize = 255;

/// The namespaces kept as streams: Apple's, and the one every Linux attribute of a user's is in.
/// ❌ No other: a program's own stream can go by any name (`com.dropbox.attrs` is one).
const NAMESPACES: [&str; 2] = ["com.apple.", "user."];

/// What macOS stamps on every file a process writes, and lets nobody copy.
const PROVENANCE: &str = "com.apple.provenance";

/// The stream the attribute `name` is kept in, or `None` for one that has no place in a stream:
/// outside [`NAMESPACES`], or a name that couldn't be read back as itself.
#[must_use]
pub fn stream_of_xattr(name: &str) -> Option<String> {
    let kept = NAMESPACES
        .iter()
        .any(|namespace| name.strip_prefix(namespace).is_some_and(|rest| !rest.is_empty()));
    if !kept || name == PROVENANCE {
        return None;
    }
    match name {
        FINDER_INFO_XATTR => return Some(AFP_INFO_STREAM.to_string()),
        RESOURCE_FORK_XATTR => return Some(AFP_RESOURCE_STREAM.to_string()),
        _ => {}
    }
    // A `/` becomes the `:`'s character on a Mac, and a character that already stands for another
    // reads back as that one: each would come back as a different attribute.
    if name
        .chars()
        .any(|c| c == '/' || c == '\0' || character_it_stands_for(c).is_some())
    {
        return None;
    }
    let last = name.chars().count() - 1;
    let stream: String = name
        .chars()
        .enumerate()
        .map(|(at, c)| stand_in(c, at == last).unwrap_or(c))
        .collect();
    (stream.encode_utf16().count() <= LONGEST_NAME).then_some(stream)
}

/// The attribute the stream called `stream` holds, or `None` when it isn't one: Windows' own
/// (`Zone.Identifier`), another program's, or one no Mac would have named that way.
#[must_use]
pub fn xattr_of_stream(stream: &str) -> Option<String> {
    // Stream names ignore case, and Macs look for these two that way.
    if stream.eq_ignore_ascii_case(AFP_INFO_STREAM) {
        return Some(FINDER_INFO_XATTR.to_string());
    }
    if stream.eq_ignore_ascii_case(AFP_RESOURCE_STREAM) {
        return Some(RESOURCE_FORK_XATTR.to_string());
    }
    let name: String = stream
        .chars()
        .map(|c| character_it_stands_for(c).unwrap_or(c))
        .collect();
    (stream_of_xattr(&name).as_deref() == Some(stream)).then_some(name)
}

/// Whether the attribute `xattr`, in a stream of `size` bytes, was cleared: an empty fork or Finder
/// Info is how that looks, and Macs show neither.
#[must_use]
pub fn is_cleared(xattr: &str, size: u64) -> bool {
    size == 0 && (xattr == FINDER_INFO_XATTR || xattr == RESOURCE_FORK_XATTR)
}

/// The private-use character that stands for `c` in a stream's name, for one Windows refuses there.
/// A space and a period are refused only at the end.
fn stand_in(c: char, is_last: bool) -> Option<char> {
    let code = match c {
        '\u{1}'..='\u{1F}' => c as u32,
        '"' => 0x20,
        '*' => 0x21,
        ':' => 0x22,
        '<' => 0x23,
        '>' => 0x24,
        '?' => 0x25,
        '\\' => 0x26,
        '|' => 0x27,
        ' ' if is_last => 0x28,
        '.' if is_last => 0x29,
        _ => return None,
    };
    char::from_u32(0xF000 + code)
}

/// The character `c` stands for, when it's one of [`stand_in`]'s.
fn character_it_stands_for(c: char) -> Option<char> {
    let code = (c as u32).checked_sub(0xF000)?;
    match code {
        0x01..=0x1F => char::from_u32(code),
        0x20 => Some('"'),
        0x21 => Some('*'),
        0x22 => Some(':'),
        0x23 => Some('<'),
        0x24 => Some('>'),
        0x25 => Some('?'),
        0x26 => Some('\\'),
        0x27 => Some('|'),
        0x28 => Some(' '),
        0x29 => Some('.'),
        _ => None,
    }
}

const FINDER_INFO_LEN: usize = 32;
/// Where Finder Info starts in its stream.
const FINDER_INFO_AT: usize = 16;
const AFP_INFO_LEN: usize = 60;
/// `AFP`, a zero, then version 0x00000100, big-endian: Samba refuses a stream that starts otherwise.
const AFP_INFO_START: [u8; 8] = [b'A', b'F', b'P', 0, 0, 0, 1, 0];
/// "Never backed up", in the four bytes from 12.
const NEVER_BACKED_UP: [u8; 4] = [0x80, 0, 0, 0];

/// The Finder Info in the bytes of an [`AFP_INFO_STREAM`]; `None` when they aren't one.
#[must_use]
pub fn finder_info_in(stream: &[u8]) -> Option<Vec<u8>> {
    if stream.len() < AFP_INFO_LEN || !stream.starts_with(&AFP_INFO_START[..4]) {
        return None;
    }
    Some(stream[FINDER_INFO_AT..FINDER_INFO_AT + FINDER_INFO_LEN].to_vec())
}

/// The [`AFP_INFO_STREAM`] that holds `finder_info`, everything else in it as in `existing` (empty
/// for a file that has none). `None` when either has the wrong shape: nothing there is ours to
/// replace.
#[must_use]
pub fn afp_info_with(existing: &[u8], finder_info: &[u8]) -> Option<Vec<u8>> {
    if finder_info.len() != FINDER_INFO_LEN {
        return None;
    }
    let mut stream = if existing.is_empty() {
        let mut fresh = vec![0; AFP_INFO_LEN];
        fresh[12..16].copy_from_slice(&NEVER_BACKED_UP);
        fresh
    } else {
        finder_info_in(existing)?;
        existing[..AFP_INFO_LEN].to_vec()
    };
    stream[..AFP_INFO_START.len()].copy_from_slice(&AFP_INFO_START);
    stream[FINDER_INFO_AT..FINDER_INFO_AT + FINDER_INFO_LEN].copy_from_slice(finder_info);
    Some(stream)
}

#[cfg(test)]
#[path = "stream_names_tests.rs"]
mod tests;

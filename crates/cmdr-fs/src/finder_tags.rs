//! Finder tags as data: the [`FINDER_TAGS_XATTR`] codec, the one answer to "is this the
//! same tag?", and the two edits a tag write makes (add or remove by name, and rename).
//!
//! Pure but for [`read_tags`] and [`try_read_tags`], which read one attribute of a local file, so the app's writers
//! (`apps/desktop/src-tauri/src/file_system/tags_io.rs`) and the engine's tag rename
//! (`cmdr-operations`) share one codec and one rule. The value is a
//! **binary** plist array of `"Name\nN"` strings, `N` the color index (`0` none, `1` gray,
//! `2` green, `3` purple, `4` blue, `5` yellow, `6` red, `7` orange); a colorless tag may
//! omit the `\nN` suffix. The browser build has no `plist` and no local files, so it gets the
//! names and edits without the codec and [`read_tags`].
//!
//! **Same tag, by Finder's rule** ([`tag_key`]): case-insensitive and blind to Unicode form
//! (NFC or NFD), every other character exact, spaces included. Evidence and the one gap:
//! `crates/cmdr-fs/DETAILS.md` § "Finder tag names".

use std::borrow::Cow;
#[cfg(not(target_family = "wasm"))]
use std::path::Path;

#[cfg(not(target_family = "wasm"))]
mod platform;

pub use crate::entry::{FINDER_TAGS_XATTR, TagRef};

/// The highest color index Finder writes.
pub const MAX_TAG_COLOR: u8 = 7;

/// A tag value that isn't a plist array of strings, so a writer can't put it back whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Undecodable;

/// Decodes a raw tags value for display: a bad plist or a non-array root reads as no
/// tags, and a non-string element is dropped. Never panics on malformed input.
#[cfg(not(target_family = "wasm"))]
pub fn decode(bytes: &[u8]) -> Vec<TagRef> {
    let Ok(value) = plist::Value::from_reader(std::io::Cursor::new(bytes)) else {
        return Vec::new();
    };
    let Some(array) = value.as_array() else {
        return Vec::new();
    };
    array
        .iter()
        .filter_map(plist::Value::as_string)
        .map(parse_tag_string)
        .collect()
}

/// Reads and parses a LOCAL path's Finder tags through `getxattr`, for a caller that
/// already works in OS paths (a custom folder's icon). Returns an empty vec when the
/// xattr is absent, on any read error, or off macOS. ❌ A row in a pane goes through
/// the app's `tags_io` instead, which also works with no mount under it.
#[cfg(not(target_family = "wasm"))]
pub fn read_tags(path: &Path) -> Vec<TagRef> {
    try_read_tags(path).unwrap_or_default()
}

/// [`read_tags`] for a caller that must tell "no tags" from "couldn't ask": the drive index's tag
/// pass, which would otherwise clear a file's tags because its drive went away.
///
/// # Errors
///
/// What the OS answered: the path is gone, unreadable, or (with downloads off) only in the cloud.
#[cfg(not(target_family = "wasm"))]
pub fn try_read_tags(path: &Path) -> std::io::Result<Vec<TagRef>> {
    platform::try_read_tags(path)
}

/// Whether files carry Finder tags on this OS at all.
#[cfg(not(target_family = "wasm"))]
pub const HOST_HAS_FINDER_TAGS: bool = platform::HAS_FINDER_TAGS;
/// Whether files carry Finder tags on this OS at all.
#[cfg(target_family = "wasm")]
pub const HOST_HAS_FINDER_TAGS: bool = false;

/// [`decode`], but every element must decode: what a read-modify-write needs, since
/// writing back a value it only half understood would drop the rest (#541).
///
/// # Errors
///
/// [`Undecodable`] for a bad plist, a non-array root, or any non-string element.
#[cfg(not(target_family = "wasm"))]
pub fn decode_strict(bytes: &[u8]) -> Result<Vec<TagRef>, Undecodable> {
    let value = plist::Value::from_reader(std::io::Cursor::new(bytes)).map_err(|_| Undecodable)?;
    let array = value.as_array().ok_or(Undecodable)?;
    array
        .iter()
        .map(|v| v.as_string().map(parse_tag_string).ok_or(Undecodable))
        .collect()
}

/// Encodes tags as Finder writes them: a binary plist (`plist` defaults to XML, which
/// Finder doesn't read) of `"Name\nN"` strings, always with the color suffix, even `0`.
/// An empty set is macOS's own 42-byte empty array, which is how tags clear.
///
/// # Errors
///
/// Only what the plist writer reports, which an in-memory buffer never does in practice.
#[cfg(not(target_family = "wasm"))]
pub fn encode(tags: &[TagRef]) -> std::io::Result<Vec<u8>> {
    let array: Vec<plist::Value> = tags
        .iter()
        .map(|t| plist::Value::String(format!("{}\n{}", t.name, t.color)))
        .collect();
    let mut buf = Vec::new();
    plist::Value::Array(array)
        .to_writer_binary(&mut buf)
        .map_err(std::io::Error::other)?;
    Ok(buf)
}

/// Splits one `"Name\nN"` string on its FINAL newline, so a name may hold newlines; a
/// trailing token that isn't a `0..=7` color makes the whole string a colorless name.
#[cfg(not(target_family = "wasm"))]
fn parse_tag_string(s: &str) -> TagRef {
    if let Some((name, color)) = s.rsplit_once('\n')
        && let Ok(color) = color.parse::<u8>()
        && color <= MAX_TAG_COLOR
    {
        return TagRef {
            name: name.to_string(),
            color,
        };
    }
    TagRef {
        name: s.to_string(),
        color: 0,
    }
}

/// The key two tag names share when Finder takes them for one tag: case and Unicode form
/// folded away (`name_fold::fold_name`), nothing else. ❌ A comparison key only: a file
/// keeps the spelling it was given.
pub fn tag_key(name: &str) -> Cow<'_, str> {
    crate::name_fold::fold_name(name)
}

/// Whether `a` and `b` name the same tag ([`tag_key`]).
pub fn same_tag_name(a: &str, b: &str) -> bool {
    tag_key(a) == tag_key(b)
}

/// Whether `tags` carry a tag named `name` ([`tag_key`]).
pub fn carries(tags: &[TagRef], name: &str) -> bool {
    let key = tag_key(name);
    tags.iter().any(|tag| tag_key(&tag.name) == key)
}

/// Why a tag name can't be written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidTagName {
    /// Empty, or only spaces: Finder offers no such tag.
    Blank,
    /// Holds a line break, which the `"Name\nN"` format reads as the color separator.
    LineBreak,
}

/// Checks a name a person or an agent typed before any file gets it.
///
/// # Errors
///
/// [`InvalidTagName`] says which rule it breaks.
pub fn check_tag_name(name: &str) -> Result<(), InvalidTagName> {
    if name.trim().is_empty() {
        return Err(InvalidTagName::Blank);
    }
    if name.contains(['\n', '\r']) {
        return Err(InvalidTagName::LineBreak);
    }
    Ok(())
}

/// One change to a file's tags, by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TagEdit {
    /// Add this tag. A file already carrying a tag of that name ([`tag_key`]) keeps its own
    /// spelling and color, so a pick never makes a near-duplicate.
    Add(TagRef),
    /// Remove every tag of this name, whatever its color.
    Remove(String),
}

/// `tags` after `edits`, applied in order. The rest of the file's tags keep their order;
/// an added tag goes last, where Finder puts a new one.
pub fn edited(tags: &[TagRef], edits: &[TagEdit]) -> Vec<TagRef> {
    let mut out = tags.to_vec();
    for edit in edits {
        match edit {
            TagEdit::Add(tag) => {
                if !carries(&out, &tag.name) {
                    out.push(tag.clone());
                }
            }
            TagEdit::Remove(name) => {
                let key = tag_key(name);
                out.retain(|tag| tag_key(&tag.name) != key);
            }
        }
    }
    out
}

/// Renaming one tag across files. Only [`TagRename::new`] makes one, so a writer never meets
/// a name Finder can't hold or a color past its seven.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagRename {
    from: String,
    to: String,
    merge_color: Option<u8>,
}

/// Why a rename can't be made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidTagRename {
    /// The old or the new name breaks [`check_tag_name`].
    Name(InvalidTagName),
    /// A merge color past Finder's seven.
    NotAColor(u8),
}

impl TagRename {
    /// `from` renamed to `to`. `merge_color` is the color a renamed tag takes when the rename
    /// MERGES into a tag that already exists (`Some`); `None` keeps each file's own color for
    /// the tag. A respell (`to` is `from` in another case or form) never merges, so its
    /// `merge_color` is dropped. Decision/Why: `crates/cmdr-fs/DETAILS.md` § "Finder tag names".
    ///
    /// # Errors
    ///
    /// [`InvalidTagRename`] for a name Finder can't hold or a color past its seven.
    pub fn new(from: &str, to: &str, merge_color: Option<u8>) -> Result<Self, InvalidTagRename> {
        check_tag_name(from).map_err(InvalidTagRename::Name)?;
        check_tag_name(to).map_err(InvalidTagRename::Name)?;
        if let Some(color) = merge_color.filter(|c| *c > MAX_TAG_COLOR) {
            return Err(InvalidTagRename::NotAColor(color));
        }
        let respells = same_tag_name(from, to);
        Ok(Self {
            from: from.to_string(),
            to: to.to_string(),
            merge_color: if respells { None } else { merge_color },
        })
    }

    /// The tag's current name. Matched by [`tag_key`], so every spelling of it renames.
    pub fn from(&self) -> &str {
        &self.from
    }

    /// The new name, written as given.
    pub fn to(&self) -> &str {
        &self.to
    }

    /// The color a merge gives the renamed tag, `None` to keep each file's own.
    pub fn merge_color(&self) -> Option<u8> {
        self.merge_color
    }

    /// Whether the new name is only another spelling of the old one (case or form), which
    /// rewrites the spelling and never merges.
    pub fn respells(&self) -> bool {
        same_tag_name(&self.from, &self.to)
    }
}

/// One file's tags after `rename`, or `None` when the file doesn't carry the tag.
///
/// The renamed tag takes the place of the file's first `from`, and every other spelling of
/// `from` goes. A file that already carries `to` (a merge) keeps its own `to` as it is and
/// loses `from`, so it never holds the name twice. The answer can equal `tags` (a respell
/// to the same bytes), which a writer skips.
pub fn renamed(tags: &[TagRef], rename: &TagRename) -> Option<Vec<TagRef>> {
    let from = tag_key(&rename.from);
    let first = tags.iter().position(|tag| tag_key(&tag.name) == from)?;
    let already_has_target = !rename.respells() && carries(tags, &rename.to);
    let mut out = Vec::with_capacity(tags.len());
    for (i, tag) in tags.iter().enumerate() {
        if tag_key(&tag.name) != from {
            out.push(tag.clone());
        } else if i == first && !already_has_target {
            out.push(TagRef {
                name: rename.to.clone(),
                color: rename.merge_color.unwrap_or(tag.color),
            });
        }
    }
    Some(out)
}

#[cfg(test)]
#[path = "finder_tags_test.rs"]
mod tests;

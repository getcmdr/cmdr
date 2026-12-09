//! A person's edit of a SHOWN name or path, read back to an address: the one backend door
//! for the rename editor and the transfer dialog's destination box, which both show an
//! escape as U+FFFD (`shown`) and hand back what the person left in the box.
//!
//! What the person left untouched keeps the original's own code points, escapes included;
//! only what they typed is read through the literal door, so a pasted escape-range character
//! stays text. With no escape in the original the edit is exactly the literal read of the
//! edited text, which for plain text is the text itself. `crates/cmdr-fs/DETAILS.md` §
//! "App paths" ("An edit keeps what the person left").

use super::escape::{self, Namer};
use super::{AppName, AppNameBuf, NotAChildName};

impl AppNameBuf {
    /// The name a person meant by editing `original`'s shown form into `edited`: the longest
    /// common prefix and suffix of `edited` and `original.shown()` (by code point, never
    /// overlapping) take `original`'s own code points, and the middle is read as typed
    /// ([`Self::from_typed`]'s literal reading, through the alphabet `original`'s escapes
    /// use, else `namer`). So renaming only the extension of `caf\xE9.txt` keeps the byte.
    ///
    /// # Errors
    ///
    /// As [`Self::from_typed`]: the result isn't one plain name.
    pub fn from_edit(original: &AppName, edited: &str, namer: Namer) -> Result<AppNameBuf, NotAChildName> {
        let spelled = edit_spelling(original.spelling(), edited, namer);
        AppName::from_app_spelling(&spelled).map(|name| AppNameBuf(name.spelling().to_owned()))
    }
}

/// The transfer box's text mapped back to the address it means, `/`-separated name by name:
/// `edited`'s name at each place a name of `prefill` sits is [`AppNameBuf::from_edit`]'s
/// composition against that name (so an untouched one is the prefill's own), a leaf equal to
/// a source's shown name (and not to the prefill's leaf) is that source's own name, and every
/// name past the prefill's is read as typed. Text, not an [`super::AppPathBuf`]: the box holds
/// whatever a person is typing, a relative path, `~`, or a trailing `/` that means "into this
/// folder", which the dialog reads on from here as it read the box before. With no escape in
/// `prefill` or a source and none typed, this is `edited` itself.
///
/// `namer` spells a typed escape-range character: the alphabet of the volume the text names
/// (`typed_path::namer_of`).
pub fn edited_address(prefill: &str, edited: &str, sources: &[&AppName], namer: Namer) -> String {
    let prefill_names: Vec<&str> = prefill.split('/').collect();
    let names: Vec<&str> = edited.split('/').collect();
    let last = names.len() - 1;
    let mapped: Vec<String> = names
        .iter()
        .enumerate()
        .map(|(at, typed)| {
            let own = prefill_names.get(at).copied();
            if at == last && own.is_none_or(|own| escape::shown_name(own) != *typed) {
                let source = sources.iter().find(|source| source.shown() == *typed);
                if let Some(source) = source {
                    return source.spelling().to_owned();
                }
            }
            match own {
                Some(own) => edit_spelling(own, typed, namer),
                None => escape::literal(typed, namer).into_owned(),
            }
        })
        .collect();
    mapped.join("/")
}

/// A person's edit of text they saw in its OWN spelling, escapes as their raw code points
/// (Multi-Rename's Results file, which an editor shows as it was written): [`AppNameBuf::from_edit`]'s
/// composition, with every code point compared as itself, ❌ never through U+FFFD. Text in app
/// spelling, which may not be one plain name yet (the caller judges it).
pub fn edited_spelling(original: &str, edited: &str, namer: Namer) -> String {
    compose(original, edited, namer, |c| c)
}

/// `edited` composed over `original`'s own spelling ([`AppNameBuf::from_edit`]'s rule), in
/// its one canonical spelling. Any text: a box's piece can be empty or a root's.
fn edit_spelling(original: &str, edited: &str, namer: Namer) -> String {
    compose(original, edited, namer, |c| {
        if escape::is_escape(c) {
            char::REPLACEMENT_CHARACTER
        } else {
            c
        }
    })
}

/// The composition both edits share: the longest common prefix and suffix of `edited` and
/// `original` as the person saw it (`shown`, per code point) keep `original`'s own code
/// points, and the middle reads literally.
fn compose(original: &str, edited: &str, namer: Namer, shown: impl Fn(char) -> char) -> String {
    let own: Vec<char> = original.chars().collect();
    let typed: Vec<char> = edited.chars().collect();
    let prefix = own.iter().zip(&typed).take_while(|(o, t)| shown(**o) == **t).count();
    let room = own.len().min(typed.len()) - prefix;
    let suffix = own
        .iter()
        .rev()
        .zip(typed.iter().rev())
        .take(room)
        .take_while(|(o, t)| shown(**o) == **t)
        .count();
    // The middle spells through the alphabet the original's escapes use: a volume's names
    // have one, and mixing two is no name at all.
    let alphabet = if own.iter().any(|c| escape::byte_of(*c).is_some()) {
        Namer::Bytes
    } else if own.iter().any(|c| escape::unit_of(*c).is_some()) {
        Namer::Units
    } else {
        namer
    };
    let middle: String = typed[prefix..typed.len() - suffix].iter().collect();
    let mut spelled: String = own[..prefix].iter().collect();
    escape::push_literal(&middle, alphabet, &mut spelled);
    spelled.extend(&own[own.len() - suffix..]);
    // Two kept escapes the edit joined may spell valid text now (`\xC3` then `\xA9` is `é`).
    match escape::canonical_name(&spelled) {
        Ok(canonical) => canonical.into_owned(),
        Err(_) => spelled,
    }
}

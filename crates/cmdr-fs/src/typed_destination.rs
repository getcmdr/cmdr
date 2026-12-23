//! A write's destination as a person typed it in the transfer dialog's box, turned into the app
//! path on its volume the write lands on. One rule for every host (the desktop's
//! `commands/wire_path.rs` and the browser demo's write commands), so the dialog's checks, the
//! conflict scan, and the start all name one place, and no two hosts can drift.
//!
//! The box's text is VOLUME-RELATIVE or absolute, so it hangs off the volume's root
//! ([`anchored`]). A `..` in it is the person's: the part before the first one is anchored, and
//! the typed-path resolver ([`crate::typed_path`]) asks the host about the rest, so
//! `x/link/../dst` lands on the link target's sibling, where `ls` reads it.
//!
//! What stays with the host: which volume, a deadline, `~` (a local volume's only, so expanded
//! before the text gets here), and how a refusal reads.

use std::borrow::Cow;

use crate::app_path::app_text::has_dot_dot_name_in;
use crate::app_path::{AppPath, AppPathBuf, PathFlavor, is_scheme_url};
use crate::typed_path::{TypedBy, TypedPathHost, TypedPathRefusal, first_dot_dot, resolve_typed_with};
use crate::volume::anchor_at_root;

/// Why a destination box's text names no place on its volume ([`resolve_destination`]).
#[derive(Debug, Clone, thiserror::Error)]
pub enum TypedDestinationRefusal {
    /// No path on this volume: another volume's, or no app path at all.
    #[error("no path on this volume")]
    NoAnchor,
    /// The volume couldn't say what a `..` means there (a hung mount, a link loop).
    #[error("{0}")]
    Unresolved(TypedPathRefusal),
    /// A `..` led off the volume: through a link to another disk, or above a share's root.
    #[error("a `..` led off this volume")]
    OffVolume,
}

/// The destination box's `text` as the app path a write lands on, on the volume rooted at `root`.
/// Text with no `..` is [`anchored`]. Each `..` is answered by `host`, which must ask the volume
/// doing the write. One above `/` (or a drive's root) stays there; one above the root of a volume
/// that sits deeper, a mounted share's, leads off it and is refused.
///
/// # Errors
///
/// [`TypedDestinationRefusal`]: no anchor on this volume, a volume that couldn't answer a `..`,
/// or a `..` that led off the volume.
pub async fn resolve_destination(
    root: &AppPath,
    text: &str,
    host: &impl TypedPathHost,
) -> Result<AppPathBuf, TypedDestinationRefusal> {
    let flavor = host.flavor();
    if !has_dot_dot_name_in(text, flavor) {
        return anchored(root, text, flavor).ok_or(TypedDestinationRefusal::NoAnchor);
    }
    let slashed = if flavor == PathFlavor::Windows && !is_scheme_url(text) {
        Cow::Owned(text.replace('\\', "/"))
    } else {
        Cow::Borrowed(text)
    };
    let (head, rest) = slashed.split_at(first_dot_dot(&slashed).unwrap_or(slashed.len()));
    // A bare leading `..` (the box anchors relative text on the root) starts at the root.
    let head = if head.split('/').all(|name| name.is_empty() || name == ".") {
        "/"
    } else {
        head
    };
    let anchor = anchored(root, head, flavor).ok_or(TypedDestinationRefusal::NoAnchor)?;
    let typed_text = format!("{}/{rest}", anchor.wire().trim_end_matches('/'));
    let typed = resolve_typed_with(&typed_text, None, TypedBy::Person, host)
        .await
        .map_err(TypedDestinationRefusal::Unresolved)?;
    if !typed.path.is_on_volume(root) {
        return Err(TypedDestinationRefusal::OffVolume);
    }
    Ok(typed.path)
}

/// `text` with no `..` anchored on the volume rooted at `root`, through [`anchor_at_root`]:
/// `/photos` on a share is `<root>/photos`, and on Windows the root volume's `C:/` takes a POSIX
/// `/Users/x` as `C:/Users/x`. A trailing `/` goes. `flavor` is the host's.
///
/// `None` for text holding a `..` (only [`resolve_destination`] answers one), text that names
/// another volume, and text that's no app path.
pub fn anchored(root: &AppPath, text: &str, flavor: PathFlavor) -> Option<AppPathBuf> {
    if has_dot_dot_name_in(text, flavor) {
        return None;
    }
    // `anchor_at_root` reads app spelling, so text that parses goes in as its own spelling;
    // other text (relative to the root) stays as typed.
    let spelled: Cow<'_, str> = match AppPathBuf::parse(text, flavor) {
        Ok(path) => Cow::Owned(path.wire().into_owned()),
        Err(_) => Cow::Borrowed(text),
    };
    anchor_at_root(root, &spelled).ok()
}

#[cfg(test)]
#[path = "typed_destination_test.rs"]
mod tests;

//! One listed name on its way into a destination path ([`ListedName`], the app path's
//! own typed join), and the last name a top-level source lands under. A leaf: it depends
//! on nothing in the transfer engine, so the stale-temp reaps (`cleanup.rs`, the remote zip
//! edit's) join through it without closing a module cycle through `landing.rs`.
//! `DETAILS.md` § "Listed names are untrusted".

use cmdr_fs::app_path::{
    AppName, AppPath, AppPathBuf, ListedFolder, Namer, PathArithmetic, PathFlavor, PathKind, is_escape, unescape_bytes,
};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{NotAChildName, VolumeError};
use std::borrow::Cow;

use crate::types::TransferLeaves;
use crate::wire_paths::app_below;

/// One listed name, checked as one plain name before anything joins it: the
/// text its listing spelled (what the destination's name index and the
/// look-alike rules compare), and the app spelling the typed join takes.
///
/// ❗ A SOURCE listing comes from whoever answers it, and a hostile server or
/// device can list `../x` or `/x`: this is the one way such a name reaches a
/// destination path, so it lands inside the folder or is refused
/// (`VolumeError::InvalidName`), ❌ never joined raw.
pub(crate) struct ListedName<'a> {
    /// The text as listed, `None` for a native name that isn't UTF-8.
    pub(super) text: Option<Cow<'a, str>>,
    pub(super) app: Cow<'a, AppName>,
}

impl<'a> ListedName<'a> {
    /// A name off a listing row (`FileEntry.name`), refused unless it's one
    /// plain name on every host (the empty name, `.`, `..`, a `/`, a NUL). A
    /// name holding `\` or `:` (a POSIX server's `a\b`, `12:00 notes`) is one
    /// name here on Windows too: the typed join keeps it whole and the leaf
    /// bodies take the app path, so a local NTFS destination refuses it by its
    /// rules, per item (`name_rules::DestinationNames`), and a remote one holds
    /// it.
    pub(crate) fn new(text: &'a str) -> Result<Self, NotAChildName> {
        Ok(Self {
            text: Some(Cow::Borrowed(text)),
            app: AppName::from_listed_text(text)?,
        })
    }

    /// The last name of an app path a driver hands in (a top-level
    /// destination), in the app's spelling: one plain name on every host, so a
    /// POSIX server's `a\b.txt` stays one (#1457). Its listed text is its app
    /// spelling, as a row's is, `None` for a name that isn't Unicode text, as a
    /// `std::path` name had none.
    pub(super) fn app(app: &'a AppName) -> Self {
        Self {
            text: app.native_text().map(|_| app.wire()),
            app: Cow::Borrowed(app),
        }
    }

    /// This name as a volume naming things in `namer`'s units spells it
    /// (`AppName::respelled_for`): what a destination is asked about and lands. A name with
    /// no text in that alphabet stays as listed, for the destination to refuse.
    pub(super) fn respelled_for(&self, namer: Namer) -> ListedName<'_> {
        let app = self.app.respelled_for(namer);
        let text = self.text.as_deref().map(|listed| match &app {
            Cow::Borrowed(_) => Cow::Borrowed(listed),
            Cow::Owned(respelled) => Cow::Owned(respelled.wire().into_owned()),
        });
        ListedName { text, app }
    }

    /// `dir/<name>`, the typed join, for a caller that names the place the
    /// child would take (a refusal's question, a failure's path).
    pub(crate) fn under(&self, dir: &AppPath) -> Result<AppPathBuf, VolumeError> {
        join_under(&ListedFolder::new(dir), &self.app)
    }
}

/// The last name of `path` as a progress event shows it: the app path's own split
/// (a POSIX server's `a\b.txt` is one name), read as the lossy native text the
/// `std::path` name showed, so a Linux name that isn't UTF-8 reads as it did.
pub(crate) fn label_of(path: &AppPath) -> Option<String> {
    Some(own_name(path)?.lossy())
}

/// A top-level source's own last name ([`own_name`]).
#[derive(Debug)]
pub(crate) enum OwnName<'a> {
    /// One plain name: the app path's last name, or a root's `std::path` name an `AppName`
    /// holds.
    Name(Cow<'a, AppName>),
    /// A root's `std::path` name no `AppName` holds, as its text: it lands nowhere
    /// ([`TopLevel::Refused`]), ❌ never in the destination folder itself, which would merge
    /// the root's contents into it.
    Unholdable(String),
}

impl OwnName<'_> {
    /// The native text this name spells, `None` for one that isn't UTF-8, as a
    /// `std::path` name's `to_str` read it.
    pub(crate) fn native_text(&self) -> Option<Cow<'_, str>> {
        match self {
            Self::Name(name) => name.native_text(),
            Self::Unholdable(text) if !text.chars().any(is_escape) => Some(Cow::Borrowed(text)),
            Self::Unholdable(text) => String::from_utf8(unescape_bytes(text).ok()?.into_owned())
                .ok()
                .map(Cow::Owned),
        }
    }

    /// The lossy native text, as the `std::path` name's `to_string_lossy` read it.
    fn lossy(&self) -> String {
        match self {
            Self::Name(name) => String::from_utf8_lossy(&name.native_bytes()).into_owned(),
            Self::Unholdable(text) => match unescape_bytes(text) {
                Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
                Err(_) => text.clone(),
            },
        }
    }
}

/// A top-level source's own last name: the app path's split (a POSIX server's `a\b.txt` is
/// one name), and at a ROOT, which has no last name to the app path, the one `std::path`
/// read there, so a root keeps the name it always landed under: `sftp://u@h:22/` lands as
/// `u@h:22`, `smb://nas/share/` as `share`, and on macOS and Linux `C:/` as `C:` and
/// `//server/share` as `share`. `/`, a Windows drive or UNC root, and a row-spelled value ending
/// in `..` have none.
pub(crate) fn own_name(path: &AppPath) -> Option<OwnName<'_>> {
    if let Some(name) = path.file_name() {
        return Some(OwnName::Name(Cow::Borrowed(name)));
    }
    if !path.is_root() {
        return None;
    }
    let name = root_name(path)?;
    Some(match AppName::from_app_spelling(&name) {
        Ok(typed) => OwnName::Name(Cow::Owned(typed.to_owned())),
        Err(_) => OwnName::Unholdable(name),
    })
}

/// The name `Path::file_name` read for `root` on this host: its text's last name, which a
/// Windows host reads as part of a drive's or a UNC share's prefix (so none there), and `/`
/// has none anywhere.
fn root_name(root: &AppPath) -> Option<String> {
    let windows_prefix = matches!(root.kind(), PathKind::Drive | PathKind::Unc);
    if windows_prefix && PathFlavor::HOST == PathFlavor::Windows {
        return None;
    }
    let text = root.wire();
    let name = text.trim_end_matches('/').rsplit('/').next()?;
    (!name.is_empty()).then(|| name.to_owned())
}

/// `name` in `dir`. The join refuses only on Windows: a drive or UNC folder
/// takes no name holding `\` (a POSIX server's `a\b`), which is the destination
/// refusing that name, per item.
pub(super) fn join_under(dir: &ListedFolder<'_>, name: &AppName) -> Result<AppPathBuf, VolumeError> {
    dir.join(name)
        .map_err(|_| VolumeError::from(NotAChildName(name.shown().into_owned())))
}

/// Where a TOP-LEVEL source lands in the destination folder a driver was handed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TopLevel {
    /// At this path: the folder itself for a source with no name of its own (a
    /// volume's root), else its chosen name or its own, joined typed.
    At(AppPathBuf),
    /// The folder can't hold the name (a drive or UNC folder takes no `\`: a POSIX
    /// server's `a\b.txt` copied onto NTFS). The path is display text only, for
    /// the per-item question; nothing is written for it.
    Refused(AppPathBuf),
}

/// Where `source` lands in `dest_root`, as `chosen` (a name its caller picked:
/// `TransferLeaves`, a rename's target name) or its own last name: the app path's
/// split, so a POSIX server's `a\b.txt` is one name on every host, where
/// `std::path`'s Windows split landed it as `b.txt` (#1457).
///
/// A chosen name is app text (`TransferLeaves::chosen_name_at`, `TargetNames::chosen_for`),
/// read as one name by the app path's rules; one the folder can't hold answers
/// [`TopLevel::Refused`], ❌ never the source's own name: landing it under a name the
/// person didn't pick is worse than asking.
pub(crate) fn top_level(dest_root: &AppPath, source: &AppPath, chosen: Option<&str>) -> TopLevel {
    match chosen {
        Some(text) => landing(dest_root, AppName::from_listed_text(text).ok().as_deref(), text),
        None => own_landing(dest_root, own_name(source)),
    }
}

/// [`top_level`] by `leaves`, else by `renamed` (a rename's target name): the one a driver asks. A Retry's
/// source lands at its place below `dest_root`, folders and all ([`TransferLeaves::headed`]).
pub(crate) fn lands_at(
    dest_root: &AppPath,
    source: &AppPath,
    leaves: &TransferLeaves,
    renamed: Option<&str>,
) -> TopLevel {
    match leaves.headed_below(source) {
        Some((below, _)) => match app_below(dest_root, below) {
            Ok(place) => TopLevel::At(place),
            Err(_) => TopLevel::Refused(shown_under(dest_root, below)),
        },
        None => top_level(dest_root, source, leaves.chosen_name_at(source).or(renamed)),
    }
}

/// [`top_level`] for a source's own name: the folder itself for a source with none, and
/// [`TopLevel::Refused`] for a root's name no `AppName` holds.
fn own_landing(dest_root: &AppPath, own: Option<OwnName<'_>>) -> TopLevel {
    match own {
        Some(OwnName::Name(name)) => landing(dest_root, Some(&name), &name.wire()),
        Some(OwnName::Unholdable(text)) => landing(dest_root, None, &text),
        None => TopLevel::At(dest_root.to_owned()),
    }
}

/// `name` joined under `dest_root`, or [`TopLevel::Refused`] (showing `shown`) when there's
/// no name or the folder can't hold it.
fn landing(dest_root: &AppPath, name: Option<&AppName>, shown: &str) -> TopLevel {
    match name.and_then(|name| ListedFolder::new(dest_root).join(name).ok()) {
        Some(path) => TopLevel::At(path),
        None => TopLevel::Refused(shown_under(dest_root, shown)),
    }
}

/// `name` under `dir` as display text only, for the question about a name `dir`
/// can't hold: the folder's text and the name as listed. ❌ Never written to.
///
/// The text reads at the listed-row door, which keeps it as spelled; one that climbs (a
/// picked `..`, which the leaf check refuses before any start) shows as the folder itself.
pub(crate) fn shown_under(dir: &AppPath, name: &str) -> AppPathBuf {
    let text = format!("{}/{name}", dir.wire().trim_end_matches('/'));
    AppPath::from_listed_row(&text).map_or_else(|_| dir.to_owned(), Cow::into_owned)
}

/// A listed child's own path (`FileEntry.path`, which the backend that listed it
/// built), typed: the one way a walk reads a child it descends into or acts on
/// (`AppPath::from_listed_row`), ❌ never `Path::new(&entry.path)` and back,
/// which re-escapes a live escape as literal text.
/// Borrowed for a plain row; byte for byte the `std::path` value of canonical text.
///
/// A row holding a `..` name (a climbing path a hostile server or archive listed) never
/// reaches here: the row door refuses it where the backend lists it
/// (`FileEntry::from_listed_text`), so the field is the typed value already. An archive's
/// relative inner row (`dir/a.txt`) walks as spelled. ❗ An absolute row
/// outside the listed folder passes as it always did (#1444).
pub(crate) fn listed_path(entry: &FileEntry) -> Result<Cow<'_, AppPath>, VolumeError> {
    Ok(Cow::Borrowed(entry.path.as_app_path()))
}

#[cfg(test)]
#[path = "listed_name_tests.rs"]
mod tests;

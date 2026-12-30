//! The one guard every mutating start runs its caller's paths through: a trailing
//! `/` (or `/.`) is dropped, so the path names the entry its last name says.
//!
//! POSIX resolves `x/link/` and `x/link/.` THROUGH a symlink, so a delete of either
//! walked and emptied the link's target, and a move or rename took the target
//! along. Rows never carry one (they're built by `join`), but a raw IPC call or a
//! backend caller can, and the engine must be safe whatever it's sent. Lexical
//! only, ❌ never a `..` fold (the OS reads `link/..` as the target's parent, and
//! a lexical fold would retarget the op). A start's typed path crosses at its canonical
//! twin ([`start_native`]), and the app's command edge drops it at `from_wire`
//! (`apps/desktop/src-tauri/src/commands/DETAILS.md` § "Sent paths").
//!
//! Also where a local start's typed paths cross into the native engines ([`start_native`]) and
//! back ([`engine_app`], [`engine_text`]), and where a start's source list loses its repeats ([`distinct_sources`]), keyed by
//! [`start_key`], the canonical twin a trailing `/` doesn't survive.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppPath, AppPathBuf, NativeRefusal, NotAnAppPath};

use crate::types::WriteOperationError;

/// `path` with its trailing `/` and `/.` runs dropped. Unchanged when nothing
/// trails, or when dropping would leave a root: `/`, `mtp://`, or a scheme
/// authority such as `sftp://host/`, which have no last name to name.
#[must_use]
pub(crate) fn without_trailing_separators(path: &Path) -> Cow<'_, Path> {
    // Read-only bytes, to find what trails; the rebuild below is the kept text, or
    // for a name that isn't UTF-8 stays in `OsStr`, so it survives byte for byte.
    if trimmed_end(path.as_os_str().as_encoded_bytes()).is_none() {
        return Cow::Borrowed(path);
    }
    // The kept text, cut out as text: a `Path::join` of its parent and name would put a
    // `\` between a POSIX volume's folder and the name on Windows (`/x/link/` came back
    // `/x\link`, a name no volume holds). A trailing `..` keeps what it names, as below.
    if let Some(text) = path.to_str() {
        return trimmed_text(text).map_or(Cow::Borrowed(path), |kept| Cow::Owned(PathBuf::from(kept)));
    }
    // Not valid text (a Linux name that isn't UTF-8): the join, in `OsStr`, byte for byte.
    // `file_name` skips the trailing `/` and `.` the OS would resolve through, and
    // `parent` is the original text before that name, so the join is the kept text.
    // `None` is a trailing `..`, which already names what the OS resolves.
    match (path.parent(), path.file_name()) {
        // allowed-std-join: a path that isn't UTF-8 is a native one (a macOS or Linux name).
        (Some(parent), Some(name)) => Cow::Owned(parent.join(name)),
        _ => Cow::Borrowed(path),
    }
}

/// A start's typed path as the native engines' `std::path` bodies take it, for a start on the
/// local disk. The public starts take app paths (`AppPathBuf`, read at the caller's edge) and
/// ask their route gates (`OperationVolumes`) with them; this is where a local start hands
/// its paths on to the native bodies (the local copy, move, delete, trash, and rename).
///
/// The path's canonical twin (`x/link/` names the link, ❌ never its target: POSIX resolves
/// `x/link/` THROUGH the link, so a delete would empty the target) at its plain native
/// spelling ([`os_key`]: on Windows `C:\x`, what a walk, a watcher, and the mount table
/// report; on macOS and Linux its exact bytes, each escape decoded). Its text leaves through
/// [`engine_text`], ❌ never `display()`, or Windows would show `\` where the app spells `/`.
///
/// # Errors
///
/// A path this host has no native spelling for (relative or holding a `..`, so no canonical
/// twin; a remote volume's path; a NUL; the other alphabet's escape) is refused typed, as the
/// local volume refuses it (`cmdr-local`'s `located`), ❌ never handed to the OS as its text.
pub(crate) fn start_native(path: &AppPath) -> Result<PathBuf, WriteOperationError> {
    start_native_io(path)
        .map_err(|refusal| crate::error_classification::classify_io_error(&refusal, path.wire().into_owned()))
}

/// [`start_native`] with its refusal as the I/O error a local call would answer, for a caller
/// that words it in its own vocabulary (a rename's `VolumeError`): `InvalidFilename` for a
/// name the OS can't hold, `InvalidInput` for the rest, as the local volume refuses it.
///
/// # Errors
///
/// As [`start_native`].
pub(crate) fn start_native_io(path: &AppPath) -> Result<PathBuf, std::io::Error> {
    let canonical = path
        .to_canonical()
        .map_err(|_| native_refusal(NativeRefusal::NotCanonical))?;
    #[cfg(not(target_family = "wasm"))]
    return canonical.to_native_reported().map_err(native_refusal);
    #[cfg(target_family = "wasm")]
    {
        let _ = canonical;
        Err(native_refusal(NativeRefusal::NotLocal))
    }
}

/// A destination on a local `volume` as the native engines write it: anchored under the
/// volume's root by the app path's rules ([`os_key_under`]: a folder volume's volume-relative
/// `/x` lands under its root, a path already under it stays), as `root_anchored` anchored the
/// native one; a volume with no local root crosses as [`start_native`] does.
///
/// # Errors
///
/// As [`start_native`]: a path with no plain native spelling once anchored (a `..`, a remote
/// spelling) is refused typed.
pub(crate) fn start_native_on(
    volume: &dyn cmdr_fs::volume::Volume,
    path: &AppPath,
) -> Result<PathBuf, WriteOperationError> {
    let Some(root) = volume.local_path() else {
        return start_native(path);
    };
    os_key_under(&root, path).ok_or_else(|| {
        crate::error_classification::classify_io_error(
            &native_refusal(NativeRefusal::NotCanonical),
            path.wire().into_owned(),
        )
    })
}

/// [`start_native`] over a start's sources, refusing at the first that has no native spelling.
///
/// # Errors
///
/// As [`start_native`].
pub(crate) fn start_natives(paths: &[AppPathBuf]) -> Result<Vec<PathBuf>, WriteOperationError> {
    paths.iter().map(|path| start_native(path)).collect()
}

/// A path the OS can't open, refused as the local volume refuses it (`cmdr-local`'s
/// `native_refusal`).
fn native_refusal(why: NativeRefusal) -> std::io::Error {
    let kind = match why {
        NativeRefusal::ForbiddenCharacter | NativeRefusal::TooLong | NativeRefusal::ForeignEscape => {
            std::io::ErrorKind::InvalidFilename
        }
        _ => std::io::ErrorKind::InvalidInput,
    };
    std::io::Error::new(kind, why)
}

/// A `std::path` value a native body holds (a ledger row, a create's parent, a walk's entry, a
/// destination it anchored), as the app path its host's route questions and the typed stores
/// take: a path this host reported reads at `from_native` (on Windows `C:\x` reads as `C:/x`,
/// the listing's spelling; a name that isn't Unicode text keeps its escape); anything else (a
/// relative or non-canonical spelling a test hands) at the native row door, as spelled. The
/// way back from [`start_native`].
///
/// # Errors
///
/// The row door's refusal: an empty path, or one holding a `..`, which no native body holds
/// (the start crosses canonical paths, and a walk joins the names the OS listed).
pub(crate) fn engine_app(path: &Path) -> Result<AppPathBuf, NotAnAppPath> {
    #[cfg(not(target_family = "wasm"))]
    if let Ok(native) = AppPathBuf::from_native(path) {
        return Ok(native);
    }
    AppPathBuf::from_native_row(path)
}

/// A native body's path as the TEXT an error or an event carries: its app path's wire
/// spelling ([`engine_app`], then `wire()`), escapes and all, as every typed carrier spells a
/// path. On Windows the native engines hold `C:\x`, and this reads `C:/x`, the spelling the
/// listing shows; on macOS and Linux it's the `display()` text, but for a name that isn't
/// UTF-8, which keeps its escape (the frontend renders it as U+FFFD, `withoutEscapes`).
/// ❌ Never `display()` for such a text: every native text exit takes this one call.
///
/// A path [`engine_app`] refuses (empty, a `..`) has no app spelling; no native body holds
/// one, and its text is shown as the OS's lossy display, ❌ never read back as a path.
#[must_use]
pub(crate) fn engine_text(path: &Path) -> String {
    match engine_app(path) {
        Ok(app) => app.wire().into_owned(),
        Err(_) => path.to_string_lossy().into_owned(),
    }
}

/// A start's path as the typed value the drivers carry and the key a start files
/// per-source data under: its canonical twin, so `x/link/` names the link (`x/link`), and
/// `x/` and `x` are one source. Typed end to end, so a name holding the other alphabet's
/// escape (an SMB source on a POSIX host) keys as itself. A canonical value is its own twin,
/// and a native body that reads its source back through [`engine_app`] finds it.
///
/// A row-door value with no canonical twin (a relative top, which only a test hands) keys as
/// its text with the trailing `/` and `/.` runs dropped ([`text_without_trailing_separators`]),
/// read back at the row door.
#[must_use]
pub(crate) fn start_key(path: &AppPath) -> AppPathBuf {
    match path.to_canonical() {
        Ok(canonical) => canonical.into_owned(),
        Err(_) => AppPath::from_listed_row(&text_without_trailing_separators(path.wire().into_owned()))
            .map_or_else(|_| path.to_owned(), Cow::into_owned),
    }
}

/// The NEW name `name` (a listing's spelling) inside the folder `dir`, joined the app path's
/// way (`ListedFolder`). ❌ Never a `Path::join`: on Windows that puts a `\` between a POSIX
/// volume's folder and the name (`/docs\photos`), which the volume reads as ONE name in `/`.
///
/// # Errors
///
/// The validation reason the name breaks when it's no plain name (empty, `.`, `..`, a `/`
/// or NUL), or holds a `\` under a drive or UNC folder, where Windows would read a subfolder.
pub(crate) fn app_child(dir: &AppPath, name: &str) -> Result<AppPathBuf, cmdr_fs::validation::ValidationError> {
    let app_name = cmdr_fs::app_path::AppName::from_listed_text(name).map_err(|_| name_refusal(name))?;
    named_child(dir, &app_name)
}

/// The place `below` names under `dir`: names joined by `/`, each joined as [`app_child`] does.
///
/// # Errors
///
/// As [`app_child`], for the first name that breaks.
pub(crate) fn app_below(dir: &AppPath, below: &str) -> Result<AppPathBuf, cmdr_fs::validation::ValidationError> {
    below
        .split('/')
        .try_fold(dir.to_owned(), |dir, name| app_child(&dir, name))
}

/// The NEW name a person TYPED, `text`, inside `dir`: read through the literal door
/// (`AppNameBuf::from_typed`, escape-range code points spelled through `namer`, the
/// folder's volume's alphabet), so a pasted escape-range character lands as the character
/// it is, ❌ never a live escape naming another byte. [`app_child`] is the door for a name a
/// listing spelled.
///
/// # Errors
///
/// As [`app_child`].
pub(crate) fn typed_child(
    dir: &AppPath,
    text: &str,
    namer: cmdr_fs::app_path::Namer,
) -> Result<AppPathBuf, cmdr_fs::validation::ValidationError> {
    let name = cmdr_fs::app_path::AppNameBuf::from_typed(text, namer).map_err(|_| name_refusal(text))?;
    named_child(dir, &name)
}

/// The name `name`, already typed, inside `dir`, joined the app path's way.
///
/// # Errors
///
/// `DisallowedCharacter("\\")`: a `\` under a drive or UNC folder, the one name a canonical
/// folder's join refuses.
/// `path` as the OS spells a path it reports (`AppPath::to_native_plain`: on Windows `D:\x`, ❌ never the
/// verbatim `\\?\D:\x` that `to_native` opens), for a native KEY compared against what a walk, a watcher, or
/// the mount table reports: a Locked plan, an announced write, a reservation, a preview's file list. `None`
/// for a path with no plain native spelling, and always in the browser build.
pub(crate) fn os_key(path: &AppPath) -> Option<PathBuf> {
    #[cfg(not(target_family = "wasm"))]
    return path.to_native_reported().ok();
    #[cfg(target_family = "wasm")]
    {
        let _ = path;
        None
    }
}

/// `path` on a local volume rooted at `root`, as the [`os_key`] of the file the volume writes: anchored
/// under the root by the app path's rules (`anchor_at_root`, the volume-relative `/x` of a folder volume
/// included), then crossed. A path off the root's volume (a drive path on the whole disk's `/`, on
/// Windows) names its own place, as `root_anchored`'s join let an absolute path win. `None` for a `..`
/// or a path with no plain native spelling.
pub(crate) fn os_key_under(root: &AppPath, path: &AppPath) -> Option<PathBuf> {
    match cmdr_fs::volume::anchor_at_root(root, &path.wire()) {
        Ok(anchored) => os_key(&anchored),
        Err(cmdr_fs::volume::AnchorRefusal::OffVolume) => os_key(path),
        Err(cmdr_fs::volume::AnchorRefusal::NotAppPath(_)) => None,
    }
}

/// The OS's path of `path` when `volume` is a local disk.
pub(crate) fn local_file(volume: &dyn cmdr_fs::volume::Volume, path: &AppPath) -> Option<PathBuf> {
    if !volume.supports_local_fs_access() {
        return None;
    }
    os_key_under(&volume.local_path()?, path)
}

/// A path the OS reported (a scratch file this engine made), as the app path a local volume
/// addresses: read at the native row door, lossless, at its canonical twin (on Windows `D:\\x`
/// reads as `D:/x`). `None` for one with neither (empty, a `..`).
pub(crate) fn os_reported(path: &Path) -> Option<AppPathBuf> {
    let row = AppPathBuf::from_native_row(path).ok()?;
    Some(row.to_canonical().ok()?.into_owned())
}

/// A local volume's root (`Volume::local_path`) as the OS spelled it, for the native engines to
/// join and anchor their paths under: [`AppPath::to_native_row`], the row door's exact inverse,
/// since the registry read the mount point at `from_native_row` (`LocalVolume::try_on_mount`), a
/// trailing `/` and a POSIX fixture root on Windows kept as given. `None` for a root holding a
/// NUL or the other alphabet's escape, which no root the OS spelled does, and always in the
/// browser build.
pub(crate) fn native_root(root: &AppPath) -> Option<PathBuf> {
    #[cfg(not(target_family = "wasm"))]
    return root.to_native_row().ok();
    #[cfg(target_family = "wasm")]
    {
        let _ = root;
        None
    }
}

/// [`os_key`] for a volume's root, at its canonical twin (a `local_folder` root keeps its
/// trailing `/`, which no native spelling takes).
pub(crate) fn os_root_key(root: &AppPath) -> Option<PathBuf> {
    os_key(&root.to_canonical().ok()?)
}

pub(crate) fn named_child(
    dir: &AppPath,
    name: &cmdr_fs::app_path::AppName,
) -> Result<AppPathBuf, cmdr_fs::validation::ValidationError> {
    cmdr_fs::app_path::ListedFolder::new(dir)
        .join(name)
        .map_err(|_| disallowed("\\"))
}

/// Why `text` is no plain name, in the validation rules' words.
pub(crate) fn name_refusal(text: &str) -> cmdr_fs::validation::ValidationError {
    use cmdr_fs::validation::ValidationError;
    match text {
        "" => ValidationError::Empty,
        "." | ".." => ValidationError::DotName,
        _ if text.contains('/') => disallowed("/"),
        _ => disallowed("\0"),
    }
}

fn disallowed(character: &str) -> cmdr_fs::validation::ValidationError {
    cmdr_fs::validation::ValidationError::DisallowedCharacter {
        character: character.to_owned(),
    }
}

/// The positions of each source's first appearance, in order: a source a list names
/// twice is ONE item. An app's drag list can repeat a path (wry hands the pasteboard's
/// list on verbatim), and every later stage (the preview's totals, the conflict check,
/// the landing check, the bodies) reads the list as distinct items, so a repeat was
/// counted twice and then refused the whole batch as two sources landing on one name
/// (cr#141). A start keys its sources by [`start_key`], so `x/` and `x` are one source, as
/// the bodies see them. ❌ Never a `..` or case fold: those can name different items.
#[must_use]
pub(crate) fn first_appearances<K: std::hash::Hash + Eq>(keys: impl IntoIterator<Item = K>) -> Vec<usize> {
    let mut seen = std::collections::HashSet::new();
    keys.into_iter()
        .enumerate()
        .filter_map(|(position, key)| seen.insert(key).then_some(position))
        .collect()
}

/// The items at `positions`, in that order.
pub(crate) fn at_positions<T>(items: Vec<T>, positions: &[usize]) -> Vec<T> {
    let mut slots: Vec<Option<T>> = items.into_iter().map(Some).collect();
    positions
        .iter()
        .filter_map(|&position| slots.get_mut(position).and_then(Option::take))
        .collect()
}

/// A start's sources with each repeat dropped ([`first_appearances`]). Every public
/// start that takes a source list runs it first, the preview and the conflict check
/// too, so what the dialog counts is what the operation does.
#[must_use]
pub(crate) fn distinct_sources(sources: Vec<AppPathBuf>) -> Vec<AppPathBuf> {
    distinct_sources_with::<()>(sources, None).0
}

/// [`distinct_sources`] for a start that carries a second list indexed against the
/// same order (trash's `item_sizes`): both halves keep the same positions, so a dropped
/// repeat takes its size with it.
#[must_use]
pub(crate) fn distinct_sources_with<T>(
    sources: Vec<AppPathBuf>,
    beside: Option<Vec<T>>,
) -> (Vec<AppPathBuf>, Option<Vec<T>>) {
    let positions = first_appearances(sources.iter().map(|source| start_key(source)));
    if positions.len() == sources.len() {
        return (sources, beside);
    }
    (
        at_positions(sources, &positions),
        beside.map(|items| at_positions(items, &positions)),
    )
}

/// [`without_trailing_separators`] for a destination the start takes as text.
#[must_use]
pub(crate) fn text_without_trailing_separators(path: String) -> String {
    match trimmed_text(&path) {
        Some(kept) => kept.to_owned(),
        None => path,
    }
}

/// Where a path's text ends once its trailing `/` and `/.` runs are dropped, or `None` when
/// nothing trails or dropping would leave a root ([`is_a_root`]).
fn trimmed_end(text: &[u8]) -> Option<usize> {
    let mut end = text.len();
    // Each step drops one `/`, or the `.` of a trailing `/.`.
    while (end > 1 && text[end - 1] == b'/') || (end > 2 && text[end - 1] == b'.' && text[end - 2] == b'/') {
        end -= 1;
    }
    (end != text.len() && !is_a_root(&text[..end])).then_some(end)
}

/// `text` with its trailing `/` and `/.` runs dropped, or `None` when it stays as is: nothing
/// trails, a root would be left, or the kept text ends in `..`, which already names what the
/// OS resolves. Text arithmetic only, so a destination the start takes as text never makes
/// a `std::path` value. The last name splits as this host's `std::path` splits it: a `\` is a
/// name character on macOS and Linux (`/a/x\..` ends in the one name `x\..`).
fn trimmed_text(text: &str) -> Option<&str> {
    // Only ASCII `/` and `.` are dropped, so the end is a char boundary.
    let kept = &text[..trimmed_end(text.as_bytes())?];
    match kept.rsplit(['/', std::path::MAIN_SEPARATOR]).next() {
        Some("..") => None,
        _ => Some(kept),
    }
}

/// Whether what's left after the trim is a root with no name of its own: all
/// slashes, a bare `scheme:`, or `scheme://authority` with nothing below it.
fn is_a_root(kept: &[u8]) -> bool {
    if kept.iter().all(|&b| b == b'/') || kept.ends_with(b":") {
        return true;
    }
    match kept.windows(3).position(|w| w == b"://") {
        Some(at) => !kept[at + 3..].contains(&b'/'),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trimmed(text: &str) -> String {
        without_trailing_separators(Path::new(text))
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn a_trailing_slash_or_dot_is_dropped() {
        for (given, named) in [
            ("/x/link/", "/x/link"),
            ("/x/link//", "/x/link"),
            ("/x/link/.", "/x/link"),
            ("/x/link/./", "/x/link"),
            ("/x/link/././/", "/x/link"),
            ("x/link/", "x/link"),
            ("mtp://mtp-0-1/65537/DCIM/", "mtp://mtp-0-1/65537/DCIM"),
            ("smb://nas/share/reports/", "smb://nas/share/reports"),
        ] {
            assert_eq!(trimmed(given), named, "{given}");
        }
    }

    #[test]
    fn a_path_with_nothing_trailing_is_borrowed_as_is() {
        for given in ["/x/link", "/x/.hidden", "/x/a.", "/x/..", "/x/link/../y", "x"] {
            assert!(
                matches!(without_trailing_separators(Path::new(given)), Cow::Borrowed(_)),
                "{given}"
            );
        }
    }

    /// `..` is the OS's to resolve through a link, ❌ never folded here.
    #[test]
    fn a_trailing_dot_dot_stays() {
        assert_eq!(trimmed("/x/link/.."), "/x/link/..");
        // A `/` after a `..` changes nothing: both resolve through the link.
        assert_eq!(trimmed("/x/link/../"), "/x/link/../");
    }

    /// On macOS and Linux a `\` is a name character, so `x\..` is one name, ❌ never a
    /// trailing `..`: its trailing `/` goes like any other name's.
    #[test]
    #[cfg(unix)]
    fn a_name_holding_a_backslash_dot_dot_trims_like_any_name() {
        assert_eq!(trimmed("/a/x\\../"), "/a/x\\..");
        assert_eq!(trimmed("/a/..\\b/"), "/a/..\\b");
    }

    /// The kept text is cut out as text, so a POSIX volume's path keeps its `/` on every
    /// host: a Windows `Path::join` of its parent and name made `/x\link`, one name no
    /// volume holds (a delete of `/x/link/` on a share asked for the wrong file).
    #[test]
    fn the_kept_text_keeps_its_own_separators_on_every_host() {
        // An interior `//` or `/./` stays as sent (the same place); only what trails goes.
        assert_eq!(trimmed("/a//b/"), "/a//b");
        assert_eq!(trimmed("/a/./b/."), "/a/./b");
        assert_eq!(trimmed("/x/link/"), "/x/link");
        assert_eq!(trimmed("sftp://h/srv/a b/"), "sftp://h/srv/a b");
        assert_eq!(trimmed("/x/cafe\u{301}/."), "/x/cafe\u{301}");
    }

    /// A start's typed path reaches the native body as the bytes its caller's text held: a
    /// trailing `/` dropped, an NFD name in its form, and a literal escape-range code point
    /// read through `from_external_text` as its own UTF-8, ❌ never an escape's.
    #[test]
    #[cfg(unix)]
    fn a_typed_start_path_crosses_byte_for_byte() {
        use cmdr_fs::app_path::{Namer, PathFlavor};
        for (text, body) in [
            ("/x/link", "/x/link"),
            ("/x/cafe\u{301}.txt", "/x/cafe\u{301}.txt"),
            ("/x/caf\u{10FEE9}.txt", "/x/caf\u{10FEE9}.txt"),
        ] {
            let typed =
                AppPathBuf::from_external_text(text, PathFlavor::Posix, Namer::HOST).expect("literal store text");
            assert_eq!(
                start_native(&typed)
                    .expect("a local path")
                    .as_os_str()
                    .as_encoded_bytes(),
                body.as_bytes(),
                "{text}"
            );
        }
        let slashed = AppPath::from_listed_row("/x/link/").expect("a row spelling");
        assert_eq!(
            start_native(&slashed).expect("its canonical twin"),
            Path::new("/x/link")
        );
    }

    /// A path this host has no native spelling for (a remote volume's, a relative one) is
    /// refused typed before any native body sees it, ❌ never handed to the OS as its text.
    #[test]
    fn a_start_path_with_no_native_spelling_is_refused() {
        use cmdr_fs::app_path::PathFlavor;
        let remote = AppPathBuf::parse("smb://nas/share/a.txt", PathFlavor::Posix).expect("a scheme path");
        let relative = AppPath::from_listed_row("rel/x").expect("a row spelling");
        for path in [&*remote, &*relative] {
            assert!(
                matches!(start_native(path), Err(WriteOperationError::IoError { .. })),
                "{}",
                path.wire()
            );
        }
    }

    /// A start keys a source as its canonical twin: a trailing `/` goes, and a canonical
    /// value keys as itself, a name holding the other alphabet's escape too (an SMB name's
    /// lone surrogate on a POSIX host). A value with no twin keys as its text trimmed.
    #[test]
    fn a_start_keys_a_source_as_its_canonical_twin() {
        use cmdr_fs::app_path::{AppNameBuf, PathFlavor};
        let lone_surrogate = AppNameBuf::from_native_units(&[0x61, 0xD800]).expect("a unit-escaped name");
        let foreign = cmdr_fs::app_path::ListedFolder::new(
            &AppPathBuf::parse("smb://nas/share", PathFlavor::Posix).expect("a scheme folder"),
        )
        .join(&lone_surrogate)
        .expect("joins");
        assert_eq!(start_key(&foreign), foreign);
        let slashed = AppPath::from_listed_row("/x/link/").expect("a row spelling");
        assert_eq!(
            start_key(&slashed),
            AppPathBuf::parse("/x/link", PathFlavor::Posix).unwrap()
        );
        let relative = AppPath::from_listed_row("rel/x/").expect("a row spelling");
        assert_eq!(start_key(&relative).wire(), "rel/x");
    }

    /// A destination the start takes as text trims as its `std::path` value does, byte for
    /// byte, with no `std::path` value made.
    #[test]
    fn a_text_destination_trims_as_its_path_would() {
        for given in [
            "/x/link/",
            "/x/link/././/",
            "x/link/",
            "smb://nas/share/reports/",
            "/x/link",
            "/x/..",
            "/x/link/../",
            "/a/x\\../",
            "/a//b/",
            "/x/cafe\u{301}/.",
            "/x/caf\u{10FEE9}/",
            "/",
            "//",
            "/.",
            "mtp://",
            "sftp://h/",
            "C:/",
        ] {
            assert_eq!(
                text_without_trailing_separators(given.to_owned()),
                trimmed(given),
                "{given}"
            );
        }
    }

    #[test]
    fn a_root_keeps_its_slash() {
        for given in ["/", "//", "/.", "mtp://", "adb://", "sftp://h/", "smb://nas/", "C:/"] {
            assert_eq!(trimmed(given), given, "{given}");
        }
    }

    /// The rebuild stays in `OsStr` (`parent` + `file_name`), so no name passes
    /// through text: an NFD name keeps its form, as a non-UTF-8 one keeps its bytes.
    #[test]
    fn a_name_keeps_its_exact_bytes() {
        let nfd = "/x/cafe\u{301}/";
        assert_eq!(
            without_trailing_separators(Path::new(nfd))
                .as_os_str()
                .as_encoded_bytes(),
            "/x/cafe\u{301}".as_bytes()
        );
    }

    fn typed(text: &str) -> AppPathBuf {
        use cmdr_fs::app_path::{Namer, PathFlavor};
        AppPathBuf::from_external_text(text, PathFlavor::Posix, Namer::HOST).expect("a POSIX path")
    }

    /// A repeat goes wherever it sits, the first appearance keeping its place.
    #[test]
    fn a_repeated_source_is_kept_once_in_first_appearance_order() {
        let sources = ["/m/b.eml", "/m/a.eml", "/m/b.eml", "/m/c.eml", "/m/a.eml"].map(typed);
        assert_eq!(
            distinct_sources(sources.to_vec()),
            ["/m/b.eml", "/m/a.eml", "/m/c.eml"].map(typed)
        );
    }

    /// `x/` and `x` are one source (the typed path reads both as `x`); a case difference
    /// stays apart, as a case-sensitive volume holds both.
    #[test]
    fn a_trailing_separator_is_the_same_source_and_case_is_not() {
        let sources = ["/m/docs/", "/m/docs", "/m/Docs"].map(typed);
        assert_eq!(distinct_sources(sources.to_vec()), ["/m/docs/", "/m/Docs"].map(typed));
    }

    /// A list indexed against the sources drops the same positions.
    #[test]
    fn a_dropped_repeat_takes_its_size_with_it() {
        let sources = ["/m/a", "/m/a", "/m/b"].map(typed);
        let (kept, sizes) = distinct_sources_with(sources.to_vec(), Some(vec![1_u64, 2, 3]));
        assert_eq!(kept, ["/m/a", "/m/b"].map(typed));
        assert_eq!(sizes, Some(vec![1, 3]));
    }
}

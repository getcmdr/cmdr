//! The one guard every mutating start runs its caller's paths through: a trailing
//! `/` (or `/.`) is dropped, so the path names the entry its last name says.
//!
//! POSIX resolves `x/link/` and `x/link/.` THROUGH a symlink, so a delete of either
//! walked and emptied the link's target, and a move or rename took the target
//! along. Rows never carry one (they're built by `join`), but a raw IPC call or a
//! backend caller can, and the engine must be safe whatever it's sent. Lexical
//! only, ❌ never a `..` fold (the OS reads `link/..` as the target's parent, and
//! a lexical fold would retarget the op). The typed app path's `from_wire` takes
//! this over (#1225, `apps/desktop/src-tauri/src/commands/DETAILS.md` § "Sent paths").
//!
//! Also where a start's source list loses its repeats ([`distinct_sources`]), keyed by
//! [`start_key`], the canonical twin a trailing `/` doesn't survive.

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use cmdr_fs::app_path::{AppPath, AppPathBuf};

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
        (Some(parent), Some(name)) => Cow::Owned(parent.join(name)),
        _ => Cow::Borrowed(path),
    }
}

/// [`without_trailing_separators`] for one owned path.
#[must_use]
pub(crate) fn owned_without_trailing_separators(path: PathBuf) -> PathBuf {
    match without_trailing_separators(&path) {
        Cow::Borrowed(_) => path,
        Cow::Owned(trimmed) => trimmed,
    }
}

/// A start's typed path as the engine's `std::path` bodies take it. The public starts take
/// app paths (`AppPathBuf`, read at the caller's edge) and ask their route gates
/// (`OperationVolumes`) with them; this is where each one hands its paths on to the bodies
/// behind it, which still do `std::path` arithmetic.
///
/// A path this host spells (a canonical path on the local disk) crosses at its plain native
/// spelling ([`os_key`]: on Windows `C:\x`, what a walk, a watcher, and the mount table
/// report; on macOS and Linux the same bytes the bridge gave). Anything else (a remote
/// volume's path no drive holds, a relative or non-canonical spelling) goes through the
/// bridge, byte for byte, then trimmed as [`without_trailing_separators`] trims. Its text
/// leaves through [`path_text`], ❌ never `display()`, or Windows would show `\` where the
/// app spells `/`. Goes as those bodies take app paths (#1225).
#[must_use]
pub(crate) fn engine_path(path: &AppPath) -> PathBuf {
    match os_key(path) {
        Some(native) => native,
        None => owned_without_trailing_separators(path.as_std_legacy().into_owned()),
    }
}

/// A `std::path` value the engine holds, as its host's route questions take it
/// (`OperationVolumes::resolve` and friends): a path this host reported reads at
/// `from_native` (on Windows `C:\x` reads as `C:/x`, the listing's spelling), anything else
/// through the bridge, byte for byte. The way back from [`engine_path`] for the values a
/// body made itself (a ledger row, a create's parent, a destination it anchored), so every
/// such crossing is this one call. Goes with [`engine_path`] (#1225).
#[must_use]
pub(crate) fn seam_path(path: &Path) -> Cow<'_, AppPath> {
    #[cfg(not(target_family = "wasm"))]
    if let Ok(native) = AppPathBuf::from_native(path) {
        return Cow::Owned(native);
    }
    AppPath::legacy_unchecked(path)
}

/// A native body's path as the TEXT an error or an event carries: its app path's wire
/// spelling ([`seam_path`], then `wire()`), escapes and all, as every typed carrier spells a
/// path. On Windows the native engines hold `C:\x`, and this reads `C:/x`, the spelling the
/// listing shows; on macOS and Linux it's the `display()` text, but for a name that isn't
/// UTF-8, which keeps its escape (the frontend renders it as U+FFFD, `withoutEscapes`).
/// ❌ Never `display()` for such a text. The ONE wrapper crossing every native text exit
/// takes (a budgeted `wrapperCalls` entry, the lead's OK for David, 2026-12-10); it goes with
/// [`seam_path`] at step 11's close.
#[must_use]
pub(crate) fn path_text(path: &Path) -> String {
    seam_path(path).wire().into_owned()
}

/// A start's path as the typed value the drivers carry and the key a start files
/// per-source data under: its canonical twin, so `x/link/` names the link (`x/link`), and
/// `x/` and `x` are one source. Typed end to end, so a name holding the other alphabet's
/// escape (an SMB source on a POSIX host) keys as itself, where the bridge's round trip
/// re-escaped its code point as literal text. A canonical value is its own twin, and a body
/// that reads its source back through [`seam_path`] finds it.
///
/// A bridge value with no canonical twin (a relative top, a `..`: only a test hands one)
/// keys as [`engine_path`] trims it, through the bridge; that arm goes with `cmdr-local`'s
/// non-canonical branch (`docs/specs/app-path-close.md`, wave 3 (f)).
#[must_use]
pub(crate) fn start_key(path: &AppPath) -> AppPathBuf {
    match path.to_canonical() {
        Ok(canonical) => canonical.into_owned(),
        Err(_) => seam_path(&engine_path(path)).into_owned(),
    }
}

/// The NEW name `name` inside the folder `dir` a body holds as `std::path` (a create's
/// parent, a rename target's folder), joined the app path's way (`ListedFolder`) and handed
/// back as the body holds paths. ❌ Never `dir.join(name)`: on Windows that puts a `\`
/// between a POSIX volume's folder and the name (`/docs\photos`), which the volume reads as
/// ONE name in `/`. On macOS and Linux it names what `dir.join(name)` named, byte for byte
/// for a canonical folder (a pane's path always is). ❗ It canonicalizes the folder, so
/// `/a/./b` gives `/a/b/x` where `Path::join` gave `/a/./b/x`: the same file, the listing's
/// spelling, and on Windows `C:/Users/x/new`, the row a local listing shows.
///
/// # Errors
///
/// The validation reason the name breaks when it's no plain name (empty, `.`, `..`, a `/`
/// or NUL), or holds a `\` under a drive or UNC folder, where Windows would read a subfolder.
pub(crate) fn seam_child(dir: &Path, name: &str) -> Result<PathBuf, cmdr_fs::validation::ValidationError> {
    seam_join(
        dir,
        &cmdr_fs::app_path::AppName::from_listed_text(name).map_err(|_| name_refusal(name))?,
    )
}

/// `name` in the `std::path` folder `dir`, joined typed and handed back as the body holds paths.
fn seam_join(dir: &Path, name: &cmdr_fs::app_path::AppName) -> Result<PathBuf, cmdr_fs::validation::ValidationError> {
    Ok(engine_path(&named_child(&seam_path(dir), name)?))
}

/// [`seam_child`] for a folder the caller holds typed (a create's parent): the NEW name
/// `name` inside `dir`, joined the app path's way, as an app path.
///
/// # Errors
///
/// As [`seam_child`].
pub(crate) fn app_child(dir: &AppPath, name: &str) -> Result<AppPathBuf, cmdr_fs::validation::ValidationError> {
    let app_name = cmdr_fs::app_path::AppName::from_listed_text(name).map_err(|_| name_refusal(name))?;
    named_child(dir, &app_name)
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
    return path.to_native_plain().ok();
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

/// A path the OS reported (a scratch file this engine made), as the app path a local volume
/// addresses: read at the native row door, lossless, at its canonical twin (on Windows `D:\\x`
/// reads as `D:/x`). `None` for one with neither (empty, a `..`).
pub(crate) fn os_reported(path: &Path) -> Option<AppPathBuf> {
    let row = AppPathBuf::from_native_row(path).ok()?;
    Some(row.to_canonical().ok()?.into_owned())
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

/// [`engine_path`] over a start's sources.
#[must_use]
pub(crate) fn engine_paths(paths: &[AppPathBuf]) -> Vec<PathBuf> {
    paths.iter().map(|path| engine_path(path)).collect()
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

    /// A start's typed path reaches the body as the bytes its caller's text held: a trailing
    /// `/` dropped, an NFD name in its form, and a literal escape-range code point read
    /// through `from_literal_store` as its own UTF-8, ❌ never an escape's. The `/x` cases are a POSIX volume's paths (a
    /// share's, the in-memory volume's), so they read POSIX on every host: `from_literal_store`
    /// reads only this host's flavor and refuses them on Windows. `from_external_text` in POSIX
    /// flavor spells them the same way (every escape-range code point literal).
    #[test]
    fn a_typed_start_path_crosses_byte_for_byte() {
        use cmdr_fs::app_path::{Namer, PathFlavor};
        for (text, body) in [
            ("/x/link", "/x/link"),
            ("/x/cafe\u{301}.txt", "/x/cafe\u{301}.txt"),
            ("/x/caf\u{10FEE9}.txt", "/x/caf\u{10FEE9}.txt"),
            ("smb://nas/share/a.txt", "smb://nas/share/a.txt"),
        ] {
            let typed =
                AppPathBuf::from_external_text(text, PathFlavor::Posix, Namer::HOST).expect("literal store text");
            assert_eq!(
                engine_path(&typed).as_os_str().as_encoded_bytes(),
                body.as_bytes(),
                "{text}"
            );
        }
    }

    /// A start keys a source as its canonical twin: a trailing `/` goes, and a canonical
    /// value keys as itself, a name holding the other alphabet's escape too (an SMB name's
    /// lone surrogate on a POSIX host), which the bridge's round trip re-escaped as literal
    /// text. A value with no twin keys as the bridge trims it.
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
        let slashed = AppPath::from_listed_row("/x/link/").expect("a bridge spelling");
        assert_eq!(
            start_key(&slashed),
            AppPathBuf::parse("/x/link", PathFlavor::Posix).unwrap()
        );
        let relative = AppPath::from_listed_row("rel/x/").expect("a bridge spelling");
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

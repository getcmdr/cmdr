//! Unique-name generation: the ` (N)` convention every write path dedups with.
//!
//! Pure naming, no conflict policy. [`numbered_name`] writes one candidate,
//! [`split_sequence`] reads a trailing sequence off a stem, and
//! [`NameCandidates`] walks the sequence. The three claim strategies differ only
//! in how they TEST a candidate: [`find_unique_name`] reserves it with
//! `O_CREAT|O_EXCL`, [`next_available_name`] only probes, and
//! [`create_unique_dir`] claims it with `mkdir(2)`. Whatever the filesystem
//! can't answer on its own — a name one operation has picked but not yet
//! written — is what [`ClaimedNames`] remembers.
//!
//! The volume namer (`transfer/volume/naming.rs::find_unique_volume_name`)
//! and the numbered create behind paste-as-file (`create_numbered.rs`) walk these same
//! candidates, so the numbering can't drift between backends.
//!
//! A native name numbers on its own encoded bytes (`OsStr`), so a Linux
//! `caf\xE9.txt` becomes `caf\xE9 (1).txt`. ❌ Never `to_string_lossy` here: it
//! spells a name the source never had (#1316).

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, ListedFolder, PathArithmetic};
use cmdr_fs::ignore_poison::IgnorePoison;

use super::host::EngineHost;
use super::validation::path_exists_or_is_symlink;

/// The destination names ONE operation has already handed out but whose bytes
/// haven't landed yet.
///
/// [`next_available_name`] and the volume namer only PROBE the destination, and
/// the caller writes later, so the filesystem can't answer "is this name spoken
/// for" on its own. Two sources from one ` (N)` family duplicated together
/// (`photo.jpg` and `photo (1).jpg`) otherwise both arrive at `photo (2).jpg`:
/// `photo.jpg` skips the taken `(1)`, `photo (1).jpg` continues its series into
/// the same `(2)`, and two requested copies become one.
///
/// Interior-mutable and shareable, because the volume engine's concurrent driver
/// resolves several top-level sources at once. Lives on the op state
/// (`state::WriteOperationState::claimed_names`), so the ledger is per operation.
///
/// Two key spaces, one per engine: the local engine claims NATIVE paths
/// ([`Self::claim`]), the volume engine claims APP paths ([`Self::claim_on_volume`]),
/// keyed by their text. ❌ Never a volume pick keyed by its `std::path` spelling:
/// `Path`'s `Hash` and `Eq` read Windows separators, so a POSIX server's
/// `a\b (1).txt` and `a/b (1).txt` were one key there, and one pick's claim (or
/// its placeholder's release) shadowed the other's.
///
// DEFAULT-OK: an empty ledger is the truth about a fresh operation, which has
// handed out no names yet.
#[derive(Debug, Default)]
pub(crate) struct ClaimedNames {
    native: Mutex<HashSet<PathBuf>>,
    on_volume: Mutex<HashSet<AppPathBuf>>,
    /// The volume picks whose claim PUT SOMETHING ON DISK: the volume namer's
    /// zero-byte `O_EXCL` placeholders, held until a write lands on them. What's
    /// still here when the operation ends is a reservation nothing filled, which
    /// the volume engine's post-loop takes back
    /// (`transfer/volume/naming.rs::take_back_unfilled_reservations`). Kept on the
    /// op rather than beside the write that would fill it, because that write can
    /// be ABANDONED at the cancel-drain deadline, or (a solid-archive extract)
    /// not have started yet.
    placeholders: Mutex<HashSet<AppPathBuf>>,
}

impl ClaimedNames {
    /// Records the native `path` as spoken for, answering whether it was still
    /// free. The test and the record are one step, so two tasks racing on one
    /// name can't both be told yes.
    pub(crate) fn claim(&self, path: &Path) -> bool {
        self.native.lock_ignore_poison().insert(path.to_path_buf())
    }

    /// [`Self::claim`] for a name on a volume, keyed by its app path's text.
    pub(crate) fn claim_on_volume(&self, path: &AppPath) -> bool {
        self.on_volume.lock_ignore_poison().insert(path.to_owned())
    }

    /// Records that claiming `path` left a zero-byte placeholder on disk.
    pub(crate) fn hold_placeholder(&self, path: &AppPath) {
        self.placeholders.lock_ignore_poison().insert(path.to_owned());
    }

    /// The placeholder at `path` is no longer ours to take back: a write landed on
    /// it, or it's already been taken back. A no-op for a path that never had one.
    pub(crate) fn release_placeholder(&self, path: &AppPath) {
        self.placeholders.lock_ignore_poison().remove(path);
    }

    /// Every placeholder no write has landed on, handed over for taking back.
    pub(crate) fn take_unfilled_placeholders(&self) -> Vec<AppPathBuf> {
        self.placeholders.lock_ignore_poison().drain().collect()
    }
}

/// Builds the `counter`-th candidate name under the shared ` (N)` dedup
/// convention: `counter == 0` is the bare `stem[.ext]`, `1..` appends ` (N)`
/// before the extension. This is the ONE place the convention is written:
/// `find_unique_name`, `next_available_name`, the volume namer
/// (`transfer/volume/naming.rs::find_unique_volume_name`), and the
/// clipboard-paste writer all go through it, so the numbering paths can't drift.
pub(super) fn numbered_name(stem: &str, ext: Option<&str>, counter: u32) -> String {
    numbered_native_name(stem.as_ref(), ext.map(AsRef::as_ref), counter)
        .into_string()
        .expect("text parts joined with ASCII stay text")
}

/// [`numbered_name`] for a native name, which may not be text (a Linux name that
/// isn't UTF-8): the parts' own bytes, joined.
fn numbered_native_name(stem: &OsStr, ext: Option<&OsStr>, counter: u32) -> OsString {
    let mut name = stem.to_os_string();
    if counter > 0 {
        name.push(format!(" ({counter})"));
    }
    if let Some(ext) = ext {
        name.push(".");
        name.push(ext);
    }
    name
}

/// Reads a trailing ` (N)` off a file stem so a search *continues* the series
/// rather than nesting inside it: duplicating `photo (1).jpg` gives
/// `photo (2).jpg`, never `photo (1) (1).jpg`. Returns the base to number from
/// and the first counter to try.
///
/// Pure, and the only rule for what a sequence IS. Searches reach it through
/// [`NameCandidates`] rather than calling it directly.
///
/// What counts as a sequence is deliberately narrow, because everything else is
/// somebody's filename:
/// - The separating space is required, and the digits must be ASCII, so
///   `Report (final).pdf`, `photo(1).jpg`, and `photo (+1).jpg` are all plain text.
/// - Zero padding isn't a format to preserve: `photo (007)` continues at `(8)`.
/// - A number with no `u32` successor (too large to parse, or `u32::MAX`) is
///   plain text too, which also keeps the returned counter always advanceable.
pub(super) fn split_sequence(stem: &str) -> (&str, u32) {
    let (base_len, next) = split_sequence_bytes(stem.as_bytes());
    // The cut sits just before an ASCII ` (`, always a char boundary.
    (&stem[..base_len], next)
}

/// [`split_sequence`] for a native stem: the base, its own bytes, and the counter.
fn split_native_sequence(stem: &OsStr) -> (&OsStr, u32) {
    let bytes = stem.as_encoded_bytes();
    let (base_len, next) = split_sequence_bytes(bytes);
    // SAFETY: `bytes` came from `as_encoded_bytes` on a valid `OsStr`, and the cut
    // sits immediately before the ASCII ` (` that `split_sequence_bytes` matched (or
    // at the end), which `OsStr::from_encoded_bytes_unchecked` documents as a valid
    // split: just before a non-empty valid UTF-8 substring.
    (unsafe { OsStr::from_encoded_bytes_unchecked(&bytes[..base_len]) }, next)
}

/// The one sequence rule, on bytes: the base's length and the first counter to try.
/// The sequence is ASCII, so this reads a stem's text and a native name's encoded
/// bytes alike.
fn split_sequence_bytes(stem: &[u8]) -> (usize, u32) {
    if let Some(without_close) = stem.strip_suffix(b")")
        && let Some(open) = without_close.windows(2).rposition(|pair| pair == b" (")
        && let digits = &without_close[open + 2..]
        && !digits.is_empty()
        && digits.iter().all(u8::is_ascii_digit)
        && let Ok(current) = std::str::from_utf8(digits).unwrap_or_default().parse::<u32>()
        && let Some(next) = current.checked_add(1)
    {
        return (open, next);
    }
    (stem.len(), 1)
}

/// The ` (N)` candidate sequence for a path: where to put the result, the base
/// to number from (any trailing sequence already split off by
/// [`split_sequence`]), and the counter to try next. Built per item KIND, since
/// a file's extension has to stay at the end and a directory has none.
///
/// This is the whole of what the ` (N)` searches share. Each walks the same
/// candidates and differs only in how it TESTS one: [`find_unique_name`]
/// reserves with `O_CREAT|O_EXCL` and has to keep advancing when it loses that
/// race, [`next_available_name`] only probes, and the volume namer
/// (`transfer/volume/naming.rs::find_unique_volume_name`) does either
/// depending on the backend. A search loop can't be shared across that
/// difference, so this carries the candidates and the searches keep their loops.
pub(super) struct NameCandidates<'a> {
    parent: &'a Path,
    /// The native base and extension, so every byte the source's name holds is in
    /// every candidate.
    base: &'a OsStr,
    extension: Option<&'a OsStr>,
    counter: u32,
    /// Where `counter` started, so a search that bounds its own effort can count
    /// ATTEMPTS. A name that already ends in a high ` (N)` starts the sequence
    /// there, so the counter's absolute value says nothing about effort spent.
    start: u32,
}

impl<'a> NameCandidates<'a> {
    /// Candidates for a FILE: the trailing extension stays put and the ` (N)`
    /// goes in front of it, `photo.jpg` → `photo (1).jpg`.
    pub(super) fn for_file(path: &'a Path) -> Self {
        Self::from_parts(path, path.file_stem().unwrap_or_default(), path.extension())
    }

    /// Candidates for a DIRECTORY, which has no extension: everything after a
    /// dot is part of its name, so the number goes at the END. `my.dir` becomes
    /// `my.dir (1)` rather than `my (1).dir`, and `backup.2024` and `v1.2.3`
    /// likewise.
    pub(super) fn for_directory(path: &'a Path) -> Self {
        Self::from_parts(path, path.file_name().unwrap_or_default(), None)
    }

    fn from_parts(path: &'a Path, stem: &'a OsStr, extension: Option<&'a OsStr>) -> Self {
        let (base, counter) = split_native_sequence(stem);
        Self {
            parent: path.parent().unwrap_or(Path::new("")),
            base,
            extension,
            counter,
            start: counter,
        }
    }

    /// The candidate to try right now.
    pub(super) fn current(&self) -> PathBuf {
        sibling_in_native(
            self.parent,
            &numbered_native_name(self.base, self.extension, self.counter),
        )
    }

    /// Moves past a candidate the caller found taken.
    pub(super) fn advance(&mut self) {
        self.counter = self.counter.saturating_add(1);
    }

    /// How many candidates this search has already rejected.
    pub(super) fn attempts(&self) -> u32 {
        self.counter.saturating_sub(self.start)
    }
}

/// [`NameCandidates`] over an app path (the volume namer's): the same base,
/// extension, and counter, split and joined by the app path's own arithmetic, so a
/// POSIX server's `a\b.txt` numbers as `a\b (1).txt` beside it on every host, where
/// Windows' `Path` split it into `b (1).txt` inside `a` (#1470). The stem and
/// extension are the name's own app spelling, so a Linux name that isn't UTF-8 numbers
/// with its bytes kept (`caf\xE9 (1).txt`), as the native [`NameCandidates`] does: an
/// escape is never a `.`, so the split lands where the native one does.
pub(super) struct AppNameCandidates<'a> {
    parent: &'a AppPath,
    base: String,
    extension: Option<String>,
    counter: u32,
    start: u32,
}

impl<'a> AppNameCandidates<'a> {
    /// Candidates for a FILE, as [`NameCandidates::for_file`].
    pub(super) fn for_file(path: &'a AppPath) -> Self {
        let (stem, extension) = stem_and_extension(path).unwrap_or_default();
        Self::from_parts(path, stem, extension)
    }

    /// Candidates for a DIRECTORY, as [`NameCandidates::for_directory`].
    pub(super) fn for_directory(path: &'a AppPath) -> Self {
        let name = path.file_name().map(spelled).unwrap_or_default();
        Self::from_parts(path, name, None)
    }

    fn from_parts(path: &'a AppPath, stem: String, extension: Option<String>) -> Self {
        let (base, counter) = split_sequence(&stem);
        Self {
            parent: path.parent().unwrap_or(path),
            base: base.to_string(),
            extension,
            counter,
            start: counter,
        }
    }

    /// The candidate to try right now; `None` when the folder can't hold it (a
    /// drive folder and a name holding `\`), which no other candidate fixes.
    pub(super) fn current(&self) -> Option<AppPathBuf> {
        let name = numbered_name(&self.base, self.extension.as_deref(), self.counter);
        let name = AppName::from_listed_text(&name).ok()?;
        ListedFolder::new(self.parent).join(&name).ok()
    }

    /// Moves past a candidate the caller found taken.
    pub(super) fn advance(&mut self) {
        self.counter = self.counter.saturating_add(1);
    }

    /// How many candidates this search has already rejected.
    pub(super) fn attempts(&self) -> u32 {
        self.counter.saturating_sub(self.start)
    }
}

/// `path`'s last name in its own app spelling, split at its extension's dot exactly as
/// `Path::file_stem` and `Path::extension` split it, so a ` (N)` lands where the native
/// [`NameCandidates`] puts it: `a.` keeps its empty extension (`a (1).`) and `..x` its `.` stem
/// (`. (1).x`), two splits [`PathArithmetic`] answers differently, since an `AppName` is
/// never empty or `.`. `None` at a root.
fn stem_and_extension(path: &AppPath) -> Option<(String, Option<String>)> {
    let name = spelled(path.file_name()?);
    let split = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && name != ".." => Some((stem.to_owned(), extension.to_owned())),
        _ => None,
    };
    Some(match split {
        Some((stem, extension)) => (stem, Some(extension)),
        None => (name, None),
    })
}

/// A name part as text the candidates build on: its own app spelling (its `wire()`), so an
/// escaped byte survives the numbering. An escape is never ASCII, so it never moves a split.
fn spelled(part: &AppName) -> String {
    part.wire().into_owned()
}

/// Finds a unique filename by appending " (1)", " (2)", etc., **atomically
/// reserving** the chosen name via `O_CREAT|O_EXCL` so a concurrent process
/// (backup tool, cloud-sync agent, second Cmdr op) can't land a file at the
/// same path between our pick and the caller's write.
///
/// Pre-fix this returned the first non-existing candidate after an
/// `if !new_path.exists()` check; the caller then copied or renamed to that
/// path, leaving a ~ms TOCTOU window during which a concurrent write could
/// land an unrelated file at the same name — silently clobbered the next time
/// our copy / rename hit the path. By creating an empty placeholder under the
/// reserved name and letting downstream operations (`fs::copy` truncates;
/// `fs::rename` atomically replaces; `copyfile(3)` / `copy_file_range(2)` open
/// the dest with create+truncate) overwrite it, the race window collapses to
/// microseconds. Callers never observe the placeholder.
///
/// On the rare loss-of-the-placeholder edge case (a third party deletes our
/// empty file before the caller writes), the caller's write still succeeds
/// (creating fresh).
///
/// The placeholder is an own write like any other, so each candidate is
/// announced through `host` before the create that may claim it.
pub(super) fn find_unique_name(path: &Path, host: &EngineHost) -> PathBuf {
    let mut candidates = NameCandidates::for_file(path);

    loop {
        let new_path = candidates.current();

        host.announce(&new_path);
        match fs::OpenOptions::new().write(true).create_new(true).open(&new_path) {
            Ok(_) => return new_path,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                candidates.advance();
            }
            Err(_) => {
                // Anything else (parent unwritable, ENOSPC, …) leaks back to
                // the caller's write attempt, which has its own error path.
                // Mirror the pre-fix behaviour of returning the path so the
                // caller surfaces the real error against the right operation.
                return new_path;
            }
        }
    }
}

/// Picks the next free ` (N)` name for a FILE **without reserving it** — same
/// convention and same sequence rule as [`find_unique_name`], but a probe and no
/// create. A directory goes through [`create_unique_dir`], which numbers its
/// name whole.
///
/// For callers that reserve the name themselves in a way an `O_CREAT|O_EXCL`
/// *file* placeholder would get in the way of: a directory claims its name with
/// `create_dir`, and a copy that lands through the ordinary non-overwrite write
/// path would otherwise find `find_unique_name`'s placeholder sitting at the
/// destination and raise a conflict against it.
///
/// Occupancy uses `path_exists_or_is_symlink`, so a dangling symlink counts as
/// taken; handing that name back would let the caller's write follow the
/// symlink to wherever it points. A name the operation already handed out counts
/// as taken too, and the pick is recorded in `claimed` before it's returned:
/// nothing else stands between two sources of one ` (N)` family and one shared
/// destination. See [`ClaimedNames`].
pub(super) fn next_available_name(path: &Path, claimed: &ClaimedNames) -> PathBuf {
    let mut candidates = NameCandidates::for_file(path);

    loop {
        let new_path = candidates.current();
        if !path_exists_or_is_symlink(&new_path) && claimed.claim(&new_path) {
            return new_path;
        }
        candidates.advance();
    }
}

/// The suffix a rescued file wears, so a person meeting it in their pane can
/// tell what it is. Draft copy: filenames carry no locale here, the same way the
/// ` (N)` duplicate convention doesn't.
const RECOVERED_SUFFIX: &str = " (recovered)";

/// Whether `leaf` is a name a rescue chose (` (recovered)`, with or without
/// the ` (N)` series after it), so the safety oracle can tell an engine-chosen
/// name from the user's without restating the suffix.
#[cfg(any(test, feature = "fuzzing"))]
pub(crate) fn is_recovered_name(leaf: &str) -> bool {
    leaf.contains(RECOVERED_SUFFIX)
}

/// How many ` (N)` variants a rescue tries before giving up on a real filename.
/// Deliberately small: a destination holding eight `notes (recovered) (N)` files
/// is one where something else is very wrong.
pub(super) const RESCUE_NAME_ATTEMPTS: u32 = 8;

/// `/dir/notes.txt` → `/dir/notes (recovered).txt`, extension kept where it
/// belongs.
///
/// The name a rescue reaches for when data has to survive under a name that
/// isn't its own: the volume engine's finalize rescue
/// (`transfer/recovered_name.rs::rescue_out_of_temp_space`) and the local copy's
/// displaced-original rescue (`overwrite::DisplacedEntry::keep_as_recovered_sibling`)
/// both start here, so a person meets one convention rather than two. When it's
/// taken, both continue the house ` (N)` series off it through
/// [`NameCandidates`]. The volume rescue takes [`recovered_sibling_app`].
pub(super) fn recovered_sibling(orig: &Path) -> PathBuf {
    let parent = orig.parent().unwrap_or(Path::new(""));
    // A path with no filename at all can't be helped; the caller's rename will
    // fail and report where the data actually is.
    let mut name = orig.file_stem().unwrap_or("cmdr".as_ref()).to_os_string();
    name.push(RECOVERED_SUFFIX);
    if let Some(ext) = orig.extension() {
        name.push(".");
        name.push(ext);
    }
    sibling_in_native(parent, &name)
}

/// [`recovered_sibling`] for a path on a volume, split and joined by the app path's own
/// arithmetic, so a POSIX server's `/dir/a\b.txt` rescues as `/dir/a\b (recovered).txt`
/// on every host, where Windows' `Path` split it into `/dir/a/b (recovered).txt`, another
/// folder. The stem and extension are the name's own app spelling, so a name that isn't
/// UTF-8 rescues with its bytes kept, and every other name byte for byte as before. `None` when the folder can't hold the name (a
/// drive folder and a name holding `\`), which no ` (N)` fixes.
pub(super) fn recovered_sibling_app(orig: &AppPath) -> Option<AppPathBuf> {
    let parent = orig.parent().unwrap_or(orig);
    let name = match stem_and_extension(orig) {
        Some((stem, Some(ext))) => format!("{stem}{RECOVERED_SUFFIX}.{ext}"),
        Some((stem, None)) => format!("{stem}{RECOVERED_SUFFIX}"),
        None => format!("cmdr{RECOVERED_SUFFIX}"),
    };
    ListedFolder::new(parent)
        .join(&AppName::from_listed_text(&name).ok()?)
        .ok()
}

/// `name` in `parent`, joined with the separator `parent` is spelled with. A
/// remote or in-memory volume's `/dest` is `/`-separated on every host, and on
/// Windows `Path::join` put a `\` into it (`/dest\notes (recovered).txt`, one name
/// no such volume holds, so the rescue landed beside the folder's view of it); a
/// native `C:\x` keeps its `\`. On macOS and Linux this is `Path::join` exactly,
/// for the one plain name every caller passes (a `/`-led name would replace the
/// folder under `Path::join`).
///
/// The infallible join for a name the engine already holds as plain (a listed
/// look-alike, a compress landing, a bulk rename's hop temp); a NEW name the user
/// typed joins through `wire_paths::seam_child`, which refuses what isn't one name.
/// ❌ Never `Path::join` for either.
pub(crate) fn sibling_in(parent: &Path, name: &str) -> PathBuf {
    sibling_in_native(parent, name.as_ref())
}

/// [`sibling_in`] for a native name, which may not be text (a Linux name that isn't UTF-8).
fn sibling_in_native(parent: &Path, name: &OsStr) -> PathBuf {
    match parent.to_str() {
        Some(text) if !text.is_empty() && !text.contains('\\') => {
            let mut joined = OsString::with_capacity(text.len() + 1 + name.len());
            joined.push(text);
            if !text.ends_with('/') {
                joined.push("/");
            }
            joined.push(name);
            PathBuf::from(joined)
        }
        // allowed-std-join: a native parent the text join can't spell (a `\` in it, or not UTF-8)
        _ => parent.join(name),
    }
}

/// Claims the next free ` (N)` name as a DIRECTORY, creating it. The `create_dir`
/// loop IS the reservation: `mkdir(2)` fails `AlreadyExists` on a taken name, so
/// advancing on that error is the directory analogue of [`find_unique_name`]'s
/// `O_CREAT|O_EXCL` file placeholder.
///
/// Separate from [`find_unique_name`] because a placeholder FILE is precisely
/// what a directory destination can't have sitting at its name. The caller
/// records the returned path so rollback can remove it.
///
/// `mkdir(2)` can't see a name an earlier [`next_available_name`] pick has only
/// spoken for, so this walks past those too and records its own claim
/// ([`ClaimedNames`]).
pub(super) fn create_unique_dir(path: &Path, claimed: &ClaimedNames) -> std::io::Result<PathBuf> {
    let mut candidates = NameCandidates::for_directory(path);

    loop {
        let new_path = candidates.current();
        if !claimed.claim(&new_path) {
            candidates.advance();
            continue;
        }
        match fs::create_dir(&new_path) {
            Ok(()) => return Ok(new_path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => candidates.advance(),
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
#[path = "unique_name_tests.rs"]
mod tests;

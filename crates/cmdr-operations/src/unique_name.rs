//! Unique-name generation: the ` (N)` convention every write path dedups with.
//!
//! No conflict policy. `cmdr_fs::numbered_names` writes one candidate and reads a trailing
//! sequence off a stem, and [`NameCandidates`] walks the sequence. The three claim strategies differ only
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

use cmdr_fs::disk as fs;
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, ListedFolder, PathArithmetic};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::name_fold::{differ_only_in_form, fold_name};
use cmdr_fs::numbered_names::{
    numbered_name, numbered_native_name, split_extension, split_native_sequence, split_sequence,
};

use tokio::sync::Notify;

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
/// The volume engine lists a destination folder ONCE, before anything lands, so the
/// numbered names its incoming items bring along are on this ledger too
/// ([`Self::expect_on_volume`], `transfer/volume/DETAILS.md`).
///
/// Two key spaces, one per engine: the local engine claims NATIVE paths
/// ([`Self::claim`]), the volume engine claims APP paths ([`Self::claim_on_volume`]),
/// keyed by their folded text ([`volume_key`]). ❌ Never a volume pick keyed by its
/// `std::path` spelling: `Path`'s `Hash` and `Eq` read Windows separators, so a POSIX server's
/// `a\b (1).txt` and `a/b (1).txt` were one key there, and one pick's claim (or
/// its placeholder's release) shadowed the other's.
///
// DEFAULT-OK: an empty ledger is the truth about a fresh operation, which has
// handed out no names yet.
#[derive(Debug, Default)]
pub(crate) struct ClaimedNames {
    native: Mutex<HashSet<PathBuf>>,
    on_volume: Mutex<VolumeNames>,
    /// Woken whenever a [`Reserving`] settles.
    reserving_ended: Notify,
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

/// The volume engine's names, under ONE lock: a pick and a folder's incoming names
/// can arrive at once, and whichever comes second has to see the other.
// DEFAULT-OK: a fresh operation has handed out no name and listed no source folder.
#[derive(Debug, Default)]
struct VolumeNames {
    picked: HashMap<String, VolumePick>,
    incoming: HashSet<String>,
    /// Being created on disk right now ([`Reserving`]).
    reserving: HashSet<String>,
    /// Found at the destination, so no later pick asks about them again. Somebody else's:
    /// ❌ never read as handed out.
    taken: HashSet<String>,
}

impl VolumeNames {
    /// Whether no pick may have the name any more.
    fn is_spoken_for(&self, key: &str) -> bool {
        self.incoming.contains(key)
            || self.picked.contains_key(key)
            || self.reserving.contains(key)
            || self.taken.contains(key)
    }
}

/// A name on a volume while its placeholder is being created, which a slow disk can draw out:
/// no other pick takes it, and whoever would meet it waits for the answer
/// ([`ClaimedNames::picked_on_volume`]). ❗ No lock is held meanwhile, so every other name goes on.
/// Dropped with no answer (the pick was abandoned), the name is free again.
#[derive(Debug)]
pub(crate) struct Reserving<'a> {
    names: &'a ClaimedNames,
    key: String,
}

impl Reserving<'_> {
    /// The name is this operation's, handed out as `path`.
    pub(crate) fn hand_out(self, path: &AppPath, is_directory: bool) {
        let path = path.to_owned();
        let mut names = self.names.on_volume.lock_ignore_poison();
        names.picked.insert(self.key.clone(), VolumePick { path, is_directory });
    }

    /// Somebody else has the name.
    pub(crate) fn found_taken(self) {
        self.names.on_volume.lock_ignore_poison().taken.insert(self.key.clone());
    }
}

impl Drop for Reserving<'_> {
    fn drop(&mut self) {
        self.names.on_volume.lock_ignore_poison().reserving.remove(&self.key);
        self.names.reserving_ended.notify_waiters();
    }
}

/// A name on a volume this operation handed out.
#[derive(Debug, Clone)]
pub(crate) struct VolumePick {
    pub(crate) path: AppPathBuf,
    /// Whether it went to a folder.
    pub(crate) is_directory: bool,
}

/// The key for `path` on a volume: NFC and lowercase, as `DestNameIndex` compares names. Coarse on
/// purpose, because all a match costs a pick is a higher number. ❌ Never enough to call two paths
/// one entry, which on a case-sensitive destination they may not be ([`ClaimedNames::picked_on_volume`]).
pub(crate) fn volume_key(path: &AppPath) -> String {
    fold_name(&path.wire()).into_owned()
}

impl ClaimedNames {
    /// Records the native `path` as spoken for, answering whether it was still
    /// free. The test and the record are one step, so two tasks racing on one
    /// name can't both be told yes.
    pub(crate) fn claim(&self, path: &Path) -> bool {
        self.native.lock_ignore_poison().insert(path.to_path_buf())
    }

    /// [`Self::claim`] for a name on a volume the caller just found free, refusing an incoming
    /// item's own name too.
    pub(crate) fn claim_on_volume(&self, path: &AppPath, is_directory: bool) -> bool {
        self.start_reserving(path)
            .map(|name| name.hand_out(path, is_directory))
            .is_some()
    }

    /// Keeps `path` for a pick that still has to create something there to hold it; `None` when
    /// it's spoken for.
    pub(crate) fn start_reserving(&self, path: &AppPath) -> Option<Reserving<'_>> {
        let key = volume_key(path);
        let mut names = self.on_volume.lock_ignore_poison();
        if names.is_spoken_for(&key) {
            return None;
        }
        names.reserving.insert(key.clone());
        Some(Reserving { names: self, key })
    }

    /// Whether no pick may have `path`, for asking before the destination is.
    pub(crate) fn is_spoken_for_on_volume(&self, path: &AppPath) -> bool {
        self.on_volume.lock_ignore_poison().is_spoken_for(&volume_key(path))
    }

    /// Records that the destination holds `path`, so no later pick asks about it again.
    pub(crate) fn note_taken_on_volume(&self, path: &AppPath) {
        self.on_volume.lock_ignore_poison().taken.insert(volume_key(path));
    }

    /// The item that was handed `path` didn't land and the operation goes on, so nothing
    /// of ours comes to that name. A no-op for a path nobody was handed.
    pub(crate) fn give_back_on_volume(&self, path: &AppPath) {
        let mut names = self.on_volume.lock_ignore_poison();
        let key = volume_key(path);
        if names.picked.get(&key).is_some_and(|pick| *pick.path == *path) {
            names.picked.remove(&key);
        }
    }

    /// Records names on a volume that this operation's own items land under, so no
    /// pick takes one. A name already handed out stays with its pick: the item finds
    /// it through [`Self::picked_on_volume`].
    pub(crate) fn expect_on_volume(&self, paths: impl Iterator<Item = AppPathBuf>) {
        let mut names = self.on_volume.lock_ignore_poison();
        names.incoming.extend(paths.map(|path| volume_key(&path)));
    }

    /// The pick an item landing at `path` would meet: the same name in the same folder, or
    /// that name in another Unicode form. ❌ Not one that differs in capitals, there or in a
    /// folder above: whether those are one entry is the destination's call, and its answer
    /// is the landing's. Waits for a placeholder being created at the name.
    pub(crate) async fn picked_on_volume(&self, path: &AppPath) -> Option<VolumePick> {
        let pick = self.pick_folding_onto(path).await?;
        let (asked, picked) = (path.file_name()?.wire(), pick.path.file_name()?.wire());
        let one_name = asked == picked || differ_only_in_form(&asked, &picked);
        (one_name && pick.path.parent() == path.parent()).then_some(pick)
    }

    /// The pick whose name and `path` are one on a destination that ignores capitals and Unicode
    /// form. ❗ On any other they may be two entries, so a caller proves it there. Waits as
    /// [`Self::picked_on_volume`] does.
    pub(crate) async fn pick_folding_onto(&self, path: &AppPath) -> Option<VolumePick> {
        loop {
            let mut ended = std::pin::pin!(self.reserving_ended.notified());
            // Listening before the look, so an end in between isn't missed.
            ended.as_mut().enable();
            {
                let names = self.on_volume.lock_ignore_poison();
                // Most operations never pick a name, so most names cost no key.
                if names.picked.is_empty() && names.reserving.is_empty() {
                    return None;
                }
                let key = volume_key(path);
                if !names.reserving.contains(&key) {
                    return names.picked.get(&key).cloned();
                }
            }
            ended.await;
        }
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

    /// Whether [`Self::current`] is the last there is: past it, [`Self::advance`] stays put.
    pub(super) fn is_at_the_last(&self) -> bool {
        self.counter == u32::MAX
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
    let (stem, extension) = split_extension(&name);
    Some((stem.to_owned(), extension.map(str::to_owned)))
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
        match fs::open_with(fs::OpenOptions::new().write(true).create_new(true), &new_path) {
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

/// The suffix a folder that landed only in part wears once the entry it was replacing took its
/// name back. English in every locale, as [`RECOVERED_SUFFIX`] is.
const UNFINISHED_SUFFIX: &str = " (unfinished)";

/// Whether `leaf` is a name a rescue chose (` (recovered)`, with or without
/// the ` (N)` series after it), so the safety oracle can tell an engine-chosen
/// name from the user's without restating the suffix.
#[cfg(any(test, feature = "fuzzing"))]
pub(crate) fn is_recovered_name(leaf: &str) -> bool {
    leaf.contains(RECOVERED_SUFFIX)
}

/// How many ` (recovered)` marks `leaf` wears. Each rescue adds one, and a
/// conflict's ` (N)` adds none, so a rescue-named file carried under its own
/// name (or a ` (N)` of it) keeps its count, while a fresh rescue of it doesn't.
#[cfg(any(test, feature = "fuzzing"))]
pub(crate) fn recovered_marks(leaf: &str) -> usize {
    leaf.matches(RECOVERED_SUFFIX).count()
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

/// The name beside `orig` for the folder that landed there only in part. A folder has no
/// extension, so the suffix goes at the end: `/dir/v1.2` keeps its part as
/// `/dir/v1.2 (unfinished)`. `None` as [`recovered_sibling_app`].
pub(super) fn unfinished_sibling_app(orig: &AppPath) -> Option<AppPathBuf> {
    let name = format!("{}{UNFINISHED_SUFFIX}", spelled(orig.file_name()?));
    ListedFolder::new(orig.parent().unwrap_or(orig))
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
/// typed joins through `wire_paths::app_child`, which refuses what isn't one name.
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

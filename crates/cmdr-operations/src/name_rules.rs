//! Which names a folder's filesystem takes: the ONE answer every new-name check
//! asks (the rename editor's validity check, the rename itself, New folder and
//! New file, Multi-Rename, Ask Cmdr's bulk renames, and the frontend's keystroke
//! mirror through the host's command), keyed on the destination's
//! `FilesystemKind`, ❌ never on the host OS alone.
//!
//! A path the host's `std::fs` reaches is probed (`statfs` on macOS,
//! `/proc/mounts` on Linux), so an exFAT stick or a Finder-mounted share
//! answers for its own format, and its paths are held to the host's path API
//! limit. A volume serving its own I/O answers by its backend: an SMB share is
//! a share whatever the server's disk (paths to SMB2's 32,767 units), an MTP
//! phone and every other backend refuse only what no filesystem takes, and
//! leave the rest, path length included, to the device or server.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::filesystem_kind::FilesystemKind;
use cmdr_fs::validation::{
    HOST_PATH_LIMIT, LengthLimit, NameRules, NameTier, PortabilityWarning, ValidationError, validate_filename,
};
use cmdr_fs::volume::{BackendKind, Volume, VolumeId};

use super::host::EngineHost;
use super::mutation_error::MutationError;
use super::types::TransferLeaves;

/// Where the answer for a folder comes from.
enum Probe {
    /// The format is the backend's, whatever the path.
    Known(FilesystemKind),
    /// The host's mount table names the format at this path.
    LocalPath(PathBuf),
    /// A local disk's folder with no native spelling: the floor a probe that can't answer gets.
    Unanswerable,
}

/// Which question answers for `dir` on `volume_id`. No I/O.
fn probe_for(host: &EngineHost, volume_id: &VolumeId, dir: &Path) -> Probe {
    if host.volumes().local_disk(volume_id).is_some() {
        return Probe::LocalPath(dir.to_path_buf());
    }
    // Plain `get`, not `resolve`: a new name lands in the folder's own volume,
    // and an archive's rules would be the zip's, not the disk's.
    match host.volumes().get(volume_id) {
        None => Probe::Known(FilesystemKind::Other),
        Some(volume) => match volume.backend_kind() {
            BackendKind::Smb => Probe::Known(FilesystemKind::Smb),
            BackendKind::Mtp => Probe::Known(FilesystemKind::Mtp),
            // `local_path`, ❌ never `supports_local_fs_access`, which defaults to
            // `true` and so says nothing about an in-memory or demo volume.
            BackendKind::Local if volume.local_path().is_some() => Probe::LocalPath(dir.to_path_buf()),
            _ => Probe::Known(FilesystemKind::Other),
        },
    }
}

/// Which question answers for `dir` on `volume`, for a caller holding the volume
/// itself (a transfer's destination) rather than its id. No I/O. A local disk's folder is
/// probed at its native spelling (`AppPath::native_if_any`); one with none (the browser
/// build) answers as a probe that can't.
fn probe_for_volume(volume: &dyn Volume, dir: &AppPath) -> Probe {
    match volume.backend_kind() {
        BackendKind::Smb => Probe::Known(FilesystemKind::Smb),
        BackendKind::Mtp => Probe::Known(FilesystemKind::Mtp),
        BackendKind::Local if volume.local_path().is_some() => match dir.native_if_any() {
            Some(native) => Probe::LocalPath(native),
            None => Probe::Unanswerable,
        },
        _ => Probe::Known(FilesystemKind::Other),
    }
}

/// The rules a backend's own kind gives: an SMB2 path's ceiling for a share,
/// none for a backend that answers for itself.
fn backend_rules(kind: FilesystemKind) -> NameRules {
    let path_limit = (kind == FilesystemKind::Smb).then_some(LengthLimit::SMB_PATH);
    kind.name_rules().with_path_limit(path_limit)
}

/// The rules a local probe finds at `path`: `Other`'s when it can't tell, and
/// the host's path API limit and its own refusals either way, since the host's
/// path API reaches it (`NameRules::for_host_local_disk`: on Windows, never
/// weaker than Win32's refusals, whatever the kind lookup says).
/// A folder that doesn't exist yet (a transfer's "will be created") answers for
/// its nearest existing ancestor, the disk it'll be created on.
/// ❗ One `statfs` (a `/proc/mounts` read on Linux) plus a `stat` per missing
/// level, which a hung network mount can hold.
fn probe_local(path: &Path) -> (FilesystemKind, NameRules) {
    let kind = kind_holding(path);
    let rules = kind
        .name_rules()
        .for_host_local_disk()
        .with_path_limit(Some(HOST_PATH_LIMIT));
    (kind, rules)
}

/// The kind of the filesystem a local `path` is on, or would be made on.
fn kind_holding(path: &Path) -> FilesystemKind {
    let existing = path
        .ancestors()
        .find(|ancestor| cmdr_fs::disk::symlink_metadata(ancestor).is_ok())
        .unwrap_or(path);
    crate::local_disk::filesystem_at(existing).map_or(FilesystemKind::Other, |filesystem| filesystem.kind)
}

/// Whether the disk a local `path` is on answers for itself about a FOLDER name its rules refuse
/// ([`answers_for_a_refused_name`]). ❗ Blocks as [`local_rules_at`] does.
pub(crate) fn disk_answers_for_a_refused_name(path: &Path) -> bool {
    answers_for_a_refused_name(kind_holding(path))
}

/// Whether Linux's driver for `kind` makes a folder under the very name it was asked for, or
/// refuses it out loud, and never lands it under another name. ntfs3 does (`EINVAL` with
/// `windows_names`), vfat and exfat drop a trailing period and say nothing (measured:
/// `docs/notes/fat-folder-names-on-linux-2026-12-23.md`).
fn answers_for_a_refused_name(kind: FilesystemKind) -> bool {
    kind == FilesystemKind::Ntfs
}

/// The name rules of the filesystem holding `dir` on `volume_id`, for the
/// engine's own async callers ([`Operations::name_rules_in_folder`](crate::Operations::name_rules_in_folder)
/// is the host's door).
///
/// A local probe runs on the blocking pool, never on an async worker. An
/// unregistered volume, or a probe that can't answer, gets
/// [`NameRules::POSIX`]'s characters (a local one raised to the host's own
/// refusals): the write itself still answers for what the destination refuses.
pub(crate) async fn name_rules_at(host: &EngineHost, volume_id: &VolumeId, dir: &Path) -> NameRules {
    match probe_for(host, volume_id, dir) {
        Probe::Known(kind) => backend_rules(kind),
        Probe::LocalPath(path) => host
            .runtime()
            .spawn_blocking(move || probe_local(&path).1)
            .await
            .unwrap_or_else(|_| unprobed_local_rules()),
        Probe::Unanswerable => unprobed_local_rules(),
    }
}

/// What a local folder no probe answers for gets: [`NameRules::POSIX`]'s characters raised
/// to the host's own refusals, and the host's path limit.
fn unprobed_local_rules() -> NameRules {
    NameRules::POSIX
        .for_host_local_disk()
        .with_path_limit(Some(HOST_PATH_LIMIT))
}

/// [`name_rules_at`] for a folder the caller holds as an app path. A local disk's folder
/// is probed at its native spelling (`AppPath::native_if_any`, the one way down to the
/// OS); a volume serving its own I/O answers by its backend, so its folder needs none. A
/// local folder with no native spelling (a row-spelled value, the browser build) gets the
/// rules a probe that can't answer gets.
pub(crate) async fn name_rules_in(host: &EngineHost, volume_id: &VolumeId, dir: &AppPath) -> NameRules {
    if let Some(native) = dir.native_if_any() {
        return name_rules_at(host, volume_id, &native).await;
    }
    rules_with_no_native_folder(host, volume_id)
}

/// The rules for a folder with no native spelling on `volume_id`: its backend's, and for a
/// local disk the rules a probe that can't answer gets. No I/O.
fn rules_with_no_native_folder(host: &EngineHost, volume_id: &VolumeId) -> NameRules {
    match probe_for(host, volume_id, Path::new("")) {
        Probe::Known(kind) => backend_rules(kind),
        Probe::LocalPath(_) | Probe::Unanswerable => unprobed_local_rules(),
    }
}

/// The name rules of a local `dir`, as a local probe finds them: the door for the folder a
/// local transfer makes. ❗ Blocks for one mount probe.
pub(crate) fn local_rules_at(dir: &Path) -> NameRules {
    probe_local(dir).1
}

/// The name rules of `dir` on `volume`, [`name_rules_at`] for a caller holding
/// the volume. ❗ Blocks for one local mount probe: an async caller runs it on
/// the blocking pool.
pub(crate) fn name_rules_on(volume: &dyn Volume, dir: &AppPath) -> NameRules {
    #[cfg(test)]
    if let Some(stick) = volume
        .as_any()
        .downcast_ref::<crate::fat_on_linux_test_support::FatOnLinux>()
    {
        return stick.rules_at(dir);
    }
    match probe_for_volume(volume, dir) {
        Probe::Known(kind) => backend_rules(kind),
        Probe::LocalPath(path) => probe_local(&path).1,
        Probe::Unanswerable => unprobed_local_rules(),
    }
}

/// The names a transfer's destination REFUSES, resolved once per operation
/// (the destination folder and everything under it sit on one filesystem).
///
/// A transfer keeps its sources' names, so only a Windows class the
/// destination's tier refuses is held against them here: a character, a device
/// name, a trailing space or period. Those are the names a driver strips or
/// rewrites without an error (Linux's vfat turns `dup.` into `dup`, onto a
/// sibling, `docs/notes/windows-port/name-rules-on-a-mac-2026-11-18.md`), so the
/// engine must refuse them before any write, ❌ never leave them to the landing.
/// Length and the rest stay the destination's to answer, as before.
/// Unresolved (a test, an operation that never set it) refuses nothing.
///
/// A remote name holding `\` or `:` (`12:00 notes`) is no refusal of its own: the engines
/// join names typed (`AppPath::join`), so it lands whole on a remote destination, and a
/// local NTFS one refuses it by its rules (`NameRules::for_host_local_disk`).
// DEFAULT-OK: the zero value is an unresolved cell, which claims no rules about the disk; it
// refuses nothing more than before this check existed, and the landing still answers for itself.
#[derive(Default)]
pub(crate) struct DestinationNames {
    rules: OnceLock<HeldNames>,
}

/// What a transfer's destination takes.
struct HeldNames {
    rules: NameRules,
    /// The rules refuse a trailing space or period and a device name to a NEW name, but the disk
    /// keeps a copied item's as it is ([`DestinationNames::resolve_local`]).
    keeps_names_win32_rewrites: bool,
    /// The names somebody chose for this transfer's own items, each with how many folders below the
    /// destination it is: new ones, so held to the rules in full.
    new_names: Vec<(usize, OsString)>,
}

impl DestinationNames {
    /// Resolves the rules once; a second call (or a test's preset) keeps the first.
    pub(crate) fn resolve(&self, rules: impl FnOnce() -> NameRules) {
        let _ = self.rules.get_or_init(|| HeldNames {
            rules: rules(),
            keeps_names_win32_rewrites: false,
            new_names: Vec::new(),
        });
    }

    /// [`Self::resolve`] for the local engines, whose sources are this computer's files too.
    /// ❗ Blocks for one mount probe.
    ///
    /// On Windows, NTFS holds the names Win32 rewrites (`notes.`, `aux.txt`), and the local
    /// engines write them exactly (`cmdr_fs::disk`), so a copy or move that finds one on NTFS
    /// lands it as it is instead of asking about it (#1842). ❌ Not FAT or exFAT, nor a disk whose
    /// format the probe can't name (a mapped share): the rules' refusal stands there.
    ///
    /// ❗ That's for the name a source HAS. One `leaves` gives it (typed in the copy dialog's box, an
    /// agent's) is a new name, asked about like anywhere else: nobody should make a `report.` by a
    /// slip that Explorer then can't open. The dialog sends a single source's own name as its leaf
    /// too, which is no new one.
    pub(crate) fn resolve_local(&self, dir: &Path, sources: &[PathBuf], leaves: &TransferLeaves) {
        let _ = self.rules.get_or_init(|| {
            let (kind, rules) = probe_local(dir);
            HeldNames {
                rules,
                keeps_names_win32_rewrites: kind == FilesystemKind::Ntfs
                    && crate::local_disk::NTFS_KEEPS_NAMES_WIN32_REWRITES,
                new_names: sources
                    .iter()
                    .filter_map(|source| {
                        // The folders of a Retry's place are ones the first run was held to.
                        let place = Path::new(leaves.chosen_for(source)?);
                        let name = place.file_name().filter(|name| source.file_name() != Some(name))?;
                        Some((place.iter().count() - 1, name.to_os_string()))
                    })
                    .collect(),
            }
        });
    }

    /// [`Self::resolve`] for a destination volume, its local probe on the
    /// blocking pool. A probe that can't finish refuses nothing more than POSIX
    /// (the floor a local disk gets on its host still applies).
    pub(crate) async fn resolve_on(&self, host: &EngineHost, volume: &std::sync::Arc<dyn Volume>, dir: &AppPath) {
        if self.rules.get().is_some() {
            return;
        }
        let volume = std::sync::Arc::clone(volume);
        let dir = dir.to_owned();
        let rules = host
            .runtime()
            .spawn_blocking(move || name_rules_on(volume.as_ref(), &dir))
            .await
            .unwrap_or_else(|_| NameRules::POSIX.for_host_local_disk());
        self.resolve(|| rules);
    }

    /// Whether the destination refuses `name` (one path segment a source holds) by its rules.
    pub(crate) fn refuses(&self, name: &OsStr) -> bool {
        self.rules.get().is_some_and(|held| held.refuses(name, false))
    }

    /// The first segment of `relative` (below the folder the transfer writes under) the
    /// destination refuses, if any.
    pub(crate) fn first_refused<'p>(&self, relative: &'p Path) -> Option<&'p OsStr> {
        let held = self.rules.get()?;
        relative.iter().enumerate().find_map(|(depth, segment)| {
            // Only a top-level item takes a chosen name; what's inside it keeps its own.
            let is_new = held.new_names.iter().any(|(at, name)| *at == depth && name == segment);
            held.refuses(segment, is_new).then_some(segment)
        })
    }
}

impl HeldNames {
    fn refuses(&self, name: &OsStr, is_new: bool) -> bool {
        // A name that isn't UTF-8 has no Windows class to check.
        let Some(name) = name.to_str() else {
            return false;
        };
        refuses_the_class_of(name, self.rules, !is_new && self.keeps_names_win32_rewrites)
    }
}

/// Whether `rules` refuse `name` for its Windows class: a character, a device name, or a trailing
/// space or period. The last two pass on a disk that `keeps` the names Win32 rewrites.
fn refuses_the_class_of(name: &str, rules: NameRules, keeps: bool) -> bool {
    match validate_filename(name, rules) {
        Err(ValidationError::DisallowedCharacter { .. }) => true,
        Err(ValidationError::ReservedName { .. } | ValidationError::EndsWithSpaceOrPeriod) => !keeps,
        _ => false,
    }
}

/// Whether SOME destination refuses `name` for its Windows class: a check with no I/O, before
/// asking which rules this one has.
pub(crate) fn in_a_windows_class(name: &str) -> bool {
    let strictest = NameRules {
        windows_characters: NameTier::Refuse,
        reserved_names: NameTier::Refuse,
        ..NameRules::windows_format()
    };
    refuses_the_class_of(name, strictest, false)
}

/// Refuses a new name the folder's filesystem doesn't take: a `/` or a null
/// byte anywhere, `.` or `..`, a name past its length limit, a `:` on a stick
/// the host's driver refuses it on. Create and rename ask it before any I/O, so
/// the refusal names the rule rather than leaving the volume to answer with
/// whatever its backend makes of the name. A name the folder TAKES but won't
/// keep portable (a `:` on a Mac's exFAT stick, `CON` on a share) passes, with
/// its warning: the editors showed it before the person committed.
pub(crate) async fn check_new_name(
    host: &EngineHost,
    volume_id: &VolumeId,
    dir: &AppPath,
    name: &str,
) -> Result<Option<PortabilityWarning>, MutationError> {
    match validate_filename(name, name_rules_in(host, volume_id, dir).await) {
        Ok(warning) => Ok(warning),
        Err(ValidationError::Empty) => Err(MutationError::NameEmpty),
        Err(reason) => Err(MutationError::NameNotAllowed { reason }),
    }
}

/// Whether `path`'s last segment, as spelled, is `.` or `..`. A last-name read
/// can't say: `Path` reads `/docs/..` as no name and `/docs/.` as `docs`, so a
/// rename to `dir/..` would otherwise check the PARENT's name.
///
/// A `\` separates only in a Windows drive or UNC spelling (a row-spelled value such as
/// `C:\docs\..`), where no name can hold one: a POSIX volume's or a scheme path's
/// `foo\..` is the ONE name `foo\..`, which Windows' separator rule read as `..` and
/// refused.
pub(crate) fn ends_in_dot_name(path: &AppPath) -> bool {
    let text = path.wire();
    let bytes = text.as_bytes();
    let posix_or_scheme = (bytes.first() == Some(&b'/') && !matches!(bytes.get(1), Some(b'/' | b'\\')))
        || bytes.windows(3).any(|w| w == b"://");
    let backslash_separates = std::path::MAIN_SEPARATOR == '\\' && !posix_or_scheme;
    let last = bytes
        .rsplit(|&byte| byte == b'/' || (backslash_separates && byte == b'\\'))
        .next()
        .unwrap_or(bytes);
    last == b"." || last == b".."
}

impl crate::Operations {
    /// How the folder `dir` on `volume_id` names things: the names its filesystem takes and
    /// warns about ([`Self::name_rules_in_folder`]), and the alphabet its volume spells names
    /// in (`Volume::namer`), which a piece of text a person typed into a new name is read
    /// literally through (`app_path::typed_spelling`). One question, so a host building new
    /// names from typed text (Multi-Rename's sheet) asks once; a pair, so the crate's root
    /// promises no new type for it. ❗ Blocks as [`Self::name_rules_in_folder`] does.
    pub fn naming_in_folder(
        &self,
        volume_id: &VolumeId,
        dir: Option<&AppPath>,
    ) -> (NameRules, cmdr_fs::app_path::Namer) {
        (
            self.name_rules_in_folder(volume_id, dir),
            self.namer_of_volume(volume_id),
        )
    }

    /// The name rules of the filesystem holding `dir` on `volume_id`, a folder the host
    /// holds as an app path (a pane's, a proposal row's parent, a destination box's anchored
    /// text): what the engine's own create and rename checks apply (`name_rules_in`), for a
    /// host's keystroke hint (asked once per editor), Multi-Rename's preview, and a transfer
    /// dialog's warning about the names its scan found. A local disk's folder is probed at its
    /// native spelling (`AppPath::native_if_any`); `None` (text that names no folder) and a
    /// folder with no native spelling get the volume's backend rules, and on a local disk the
    /// rules a probe that can't answer gets.
    /// ❗ Blocks for one local mount probe, so ❌ never call it on an async worker:
    /// Multi-Rename's open already runs on the blocking pool, and the IPC command
    /// hands it one.
    pub(crate) fn name_rules_in_folder(&self, volume_id: &VolumeId, dir: Option<&AppPath>) -> NameRules {
        let Some(native) = dir.and_then(AppPath::native_if_any) else {
            return rules_with_no_native_folder(self.host(), volume_id);
        };
        match probe_for(self.host(), volume_id, &native) {
            Probe::Known(kind) => backend_rules(kind),
            Probe::LocalPath(path) => probe_local(&path).1,
            Probe::Unanswerable => unprobed_local_rules(),
        }
    }
}

#[cfg(test)]
#[path = "name_rules_test.rs"]
mod tests;

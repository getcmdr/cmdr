//! The rename editor's checks on a name before anything is renamed: is it a
//! valid name, does a sibling hold it (by inode on the local disk, through the
//! volume elsewhere), and, where the rename copies (`Volume::rename_work`), what
//! the move it runs as would carry (`RenameByMove`). Read-only and unmanaged:
//! it runs on commit, never through the operation manager.
//!
//! What that move costs is the host's to say: the check hands back what it
//! counted ([`RenameValidityCheck`]), and the host prices it before the editor
//! hears the answer.

use cmdr_fs::app_path::{AppName, AppPath, AppPathBuf, PathArithmetic};
use std::path::Path;

use super::super::ScanCostFacts;
use super::super::host::EngineHost;
use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::name_fold::fold_name;

use super::super::look_alike::{ListedFolders, NewEntry, place_new_entry};
use super::super::name_rules::name_rules_in;
use cmdr_fs::volume::{RenameWork, SubtreeTally, Volume, VolumeId};

/// Result of a rename validity check.
#[derive(Debug, Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RenameValidityResult {
    /// Whether the new name is valid (passes filename validation).
    pub valid: bool,
    /// Validation error message, if any.
    pub error: Option<cmdr_fs::validation::ValidationError>,
    /// Whether a conflict exists (a sibling with the same name).
    pub has_conflict: bool,
    /// If there's a conflict, whether it's a case-only rename of the same file (same inode).
    pub is_case_only_rename: bool,
    /// Conflicting file info, if any.
    pub conflict: Option<ConflictFileInfo>,
    /// Set when renaming this entry isn't one call on its volume
    /// (`Volume::rename_work`), so it runs as a move: what that move carries,
    /// and whether to confirm it first.
    pub by_move: Option<RenameByMove>,
}

/// The most files a rename that runs as a move carries without asking first:
/// past it, F2 opens the Move dialog instead of starting in the background.
pub(crate) const SMALL_RENAME_FILES: u64 = 100;

/// What a rename that runs as a move would carry, counted with a bounded
/// listing (`Volume::tally_subtree`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RenameByMove {
    /// Files the move copies, counted up to one past [`SMALL_RENAME_FILES`].
    pub files: u64,
    /// Their bytes.
    pub bytes: u64,
    /// `false` when the count stopped at its cap, so there are more.
    pub counted_all: bool,
    /// Big enough, uncounted, or costing money to confirm in the Move dialog
    /// first (which shows the cost); else it starts as a background move with
    /// the progress chip.
    pub confirm_first: bool,
}

/// The editor's answer before the host has priced the move a copying rename
/// runs as. Only [`priced`](Self::priced) turns it into the
/// [`RenameValidityResult`] the editor hears, so no answer skips the cost.
#[derive(Debug)]
pub struct RenameValidityCheck {
    result: RenameValidityResult,
    /// What a fully counted copying rename carries, in the shape a cost
    /// estimate prices. `None` when there's no move, or its count didn't finish
    /// (which asks first anyway).
    move_to_price: Option<ScanCostFacts>,
}

impl RenameValidityCheck {
    fn unpriced(result: RenameValidityResult) -> Self {
        Self {
            result,
            move_to_price: None,
        }
    }

    /// The editor's answer, with `costs_something` saying whether moving what
    /// the rename carries costs money that doesn't round to zero. A move that
    /// does asks first. Called only when there's a counted move to price.
    pub fn priced(self, costs_something: impl FnOnce(&ScanCostFacts) -> bool) -> RenameValidityResult {
        let Self {
            mut result,
            move_to_price,
        } = self;
        if let (Some(by_move), Some(facts)) = (result.by_move.as_mut(), move_to_price.as_ref())
            && costs_something(facts)
        {
            by_move.confirm_first = true;
        }
        result
    }
}

impl RenameByMove {
    /// The verdict for what a bounded count found: anything past
    /// [`SMALL_RENAME_FILES`], or a count that couldn't finish, asks first. A cost
    /// that doesn't round to zero does too, once the host has priced it
    /// ([`RenameValidityCheck::priced`]).
    fn from_tally(tally: Option<SubtreeTally>) -> Self {
        match tally {
            Some(tally) => Self {
                files: tally.files,
                bytes: tally.bytes,
                counted_all: tally.complete,
                confirm_first: !tally.complete || tally.files > SMALL_RENAME_FILES,
            },
            None => Self {
                files: 0,
                bytes: 0,
                counted_all: false,
                confirm_first: true,
            },
        }
    }
}

/// Metadata about a conflicting sibling file.
#[derive(Debug, Clone, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ConflictFileInfo {
    pub name: String,
    /// In bytes.
    pub size: u64,
    /// Unix timestamp in seconds.
    pub modified: Option<i64>,
    pub is_directory: bool,
}

impl crate::Operations {
    /// Validates a new filename against the rules of the folder's filesystem
    /// (`name_rules::name_rules_at`) and checks for conflicts in the same directory.
    /// Uses inode comparison to detect case-only renames (valid on case-insensitive
    /// APFS). When `volume_id` is not `"root"`, uses the Volume trait for conflict
    /// detection, and the folder's listing for a case-only rename on a volume that
    /// folds case ([`found_the_source_itself`]). A rename that runs as a move comes
    /// back with what it carries, for the caller to price
    /// ([`RenameValidityCheck::priced`]).
    pub async fn check_rename_validity_impl(
        &self,
        dir: AppPathBuf,
        old_name: String,
        new_name: String,
        volume_id: VolumeId,
    ) -> RenameValidityCheck {
        use cmdr_fs::validation::{validate_filename, validate_path_length, validate_path_length_text};

        let trimmed = new_name.trim();
        let dir = self.serving_root(&volume_id).await.place(dir);

        // Validate the name against the folder's filesystem, ❌ never the host OS's.
        // A name it takes but won't keep portable is valid: the editor's
        // keystroke mirror shows that warning, and the rename goes ahead.
        let rules = name_rules_in(self.host(), &volume_id, &dir).await;
        if let Err(error) = validate_filename(trimmed, rules) {
            return RenameValidityCheck::unpriced(RenameValidityResult {
                valid: false,
                error: Some(error),
                has_conflict: false,
                is_case_only_rename: false,
                conflict: None,
                by_move: None,
            });
        }

        // Both ends joined typed: on Windows `Path::join` would ask a POSIX volume about
        // `/docs\new`, one name in `/`. The old name is the row's own (`app_child`); the new
        // one is what the person made of its shown form (`RenameTarget::edited`), so an
        // untouched escape keeps its byte. A name the join refuses is no valid name.
        let namer = self.namer_of_volume(&volume_id);
        let joined = crate::wire_paths::app_child(&dir, &old_name).and_then(|old| {
            let new = crate::RenameTarget::edited_path(&old, trimmed, namer).map_err(|refusal| match refusal {
                crate::MutationError::NameNotAllowed { reason } => reason,
                _ => crate::wire_paths::name_refusal(trimmed),
            })?;
            Ok((new, old))
        });
        let (new_app, old_app) = match joined {
            Ok(ends) => ends,
            Err(error) => {
                return RenameValidityCheck::unpriced(RenameValidityResult {
                    valid: false,
                    error: Some(error),
                    has_conflict: false,
                    is_case_only_rename: false,
                    conflict: None,
                    by_move: None,
                });
            }
        };

        // The local disk's stats and the length rule take the native paths the rename's start
        // crosses to (`wire_paths::start_native`); a path with none (a remote volume's) measures
        // its wire text.
        let natives = crate::wire_paths::start_native(&old_app)
            .ok()
            .zip(crate::wire_paths::start_native(&new_app).ok());
        let too_long = match &natives {
            Some((_, new_path)) => validate_path_length(new_path, rules),
            None => validate_path_length_text(&new_app.wire(), rules),
        };
        if let Err(error) = too_long {
            return RenameValidityCheck::unpriced(RenameValidityResult {
                valid: false,
                error: Some(error),
                has_conflict: false,
                is_case_only_rename: false,
                conflict: None,
                by_move: None,
            });
        }

        // Check for conflict: does a sibling with this name already exist?
        if self.host().volumes().local_disk(&volume_id).is_none() {
            // Not the local disk: use Volume trait for conflict detection
            let ends = RenameEnds {
                old: &old_app,
                new: &new_app,
                dir: &dir,
            };
            let conflict_info = check_sibling_conflict_via_volume(self.host(), &volume_id, &ends).await;
            let (by_move, move_to_price) = match rename_by_move(self.host(), &volume_id, &old_app).await {
                Some((by_move, facts)) => (Some(by_move), facts),
                None => (None, None),
            };
            RenameValidityCheck {
                result: RenameValidityResult {
                    valid: true,
                    error: None,
                    has_conflict: conflict_info.0,
                    is_case_only_rename: conflict_info.1,
                    conflict: conflict_info.2,
                    by_move,
                },
                move_to_price,
            }
        } else {
            // Local filesystem: use symlink_metadata with inode comparison. A path with no native
            // spelling finds no sibling here; the rename's start refuses it typed.
            let conflict_info = natives.as_ref().map_or((false, false, None), |(old_path, new_path)| {
                check_sibling_conflict(old_path, new_path)
            });
            RenameValidityCheck::unpriced(RenameValidityResult {
                valid: true,
                error: None,
                has_conflict: conflict_info.0,
                is_case_only_rename: conflict_info.1,
                conflict: conflict_info.2,
                // The local disk renames everything in one call.
                by_move: None,
            })
        }
    }
}

/// What renaming `old_path` would carry when it runs as a move, `None` when
/// it's one call (or the volume is gone, which the rename itself reports).
/// The count is bounded ([`SMALL_RENAME_FILES`] plus one), so F2 on a huge
/// folder answers without listing all of it. A complete count also comes back
/// as the facts a cost estimate prices (no request is sent for the estimate
/// itself); until the caller prices them ([`RenameValidityCheck::priced`]), the
/// verdict asks first only for size or an unfinished count.
async fn rename_by_move(
    host: &EngineHost,
    volume_id: &VolumeId,
    old_path: &AppPath,
) -> Option<(RenameByMove, Option<ScanCostFacts>)> {
    // Plain `get`: the drive's own rename cost (an in-zip rename is an archive edit).
    let volume = host.volumes().get(volume_id)?;
    match volume.rename_work(old_path).await {
        Ok(RenameWork::CopyThenDelete) => {}
        Ok(RenameWork::OneCall) | Err(_) => return None,
    }
    let tally = match volume.tally_subtree(old_path, SMALL_RENAME_FILES).await {
        Ok(tally) => Some(tally),
        Err(e) => {
            log::debug!(target: "volume", "couldn't count what renaming {} carries: {e}", LogPrivate::path(old_path), e = LogError(&e));
            None
        }
    };
    // An unfinished count asks first anyway, so only a complete one is priced.
    let move_to_price = tally
        .as_ref()
        .filter(|tally| tally.complete)
        .map(|tally| ScanCostFacts {
            files: usize::try_from(tally.files).unwrap_or(usize::MAX),
            dirs: usize::try_from(tally.folders).unwrap_or(usize::MAX),
            bytes: tally.bytes,
            per_file: Some(tally.per_file.clone()),
            // The renamed entry is the one selected item: a folder, or a
            // file past the part floor.
            selected_folders: usize::from(tally.folders > 0),
            selected_file_sizes: if tally.folders > 0 {
                Vec::new()
            } else {
                vec![tally.bytes]
            },
        });
    Some((RenameByMove::from_tally(tally), move_to_price))
}

/// Checks if a file with `new_path` exists and whether it's the same inode as `old_path`
/// (case-only rename on case-insensitive FS).
fn check_sibling_conflict(old_path: &Path, new_path: &Path) -> (bool, bool, Option<ConflictFileInfo>) {
    let new_meta = match cmdr_fs::disk::symlink_metadata(new_path) {
        Ok(m) => m,
        Err(_) => return (false, false, None), // No conflict
    };

    // Check if it's the same inode (case-only rename)
    let is_same_inode = cmdr_fs::disk::symlink_metadata(old_path)
        .is_ok_and(|old_meta| same_local_file((old_path, &old_meta), (new_path, &new_meta)));

    let modified = new_meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);

    let conflict = ConflictFileInfo {
        name: new_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default(),
        size: new_meta.len(),
        modified,
        is_directory: new_meta.is_dir(),
    };

    (true, is_same_inode, Some(conflict))
}

/// The two ends a volume rename's validity check asks about, and the folder holding both.
struct RenameEnds<'a> {
    old: &'a AppPath,
    new: &'a AppPath,
    dir: &'a AppPath,
}

/// Whether two paths, each with the `symlink_metadata` already read for it, name one
/// local file (same device and node), which is how a case-only rename on a
/// case-insensitive volume shows up.
///
/// Read through `FileId::of_lstat`: off the metadata on Unix (no further syscall), through
/// a handle on the path on Windows, whose `std::fs::Metadata` carries no file id (#1445).
/// Reading the metadata alone answered "different" for every pair there, so a forced
/// case-only rename ran as a move onto itself and never settled.
///
/// Without file ids to compare, two paths never count as one file, so a case-only
/// rename reads as a conflict: the cautious answer, which asks before it overwrites.
pub fn same_local_file(left: (&Path, &std::fs::Metadata), right: (&Path, &std::fs::Metadata)) -> bool {
    use cmdr_fs::file_identity::FileId;
    let id = |(path, metadata): (&Path, &std::fs::Metadata)| FileId::of_lstat(metadata, path);
    matches!((id(left), id(right)), (Some(left), Some(right)) if left == right)
}

/// Checks if a file with `new_path` exists on a non-local volume using the Volume trait's
/// `get_metadata`, or under another Unicode spelling of its name (`look_alike.rs`), which
/// the rename itself would refuse too. `old_path` as that look-alike is a respell, not a clash.
///
/// Answers `(has_conflict, is_case_only_rename, conflict)`, like [`check_sibling_conflict`].
async fn check_sibling_conflict_via_volume(
    host: &EngineHost,
    volume_id: &VolumeId,
    ends: &RenameEnds<'_>,
) -> (bool, bool, Option<ConflictFileInfo>) {
    let (new_app, old_app) = (ends.new, ends.old);
    // Plain `get`, not `resolve`: renaming INTO an archive is rejected upstream, so
    // the target is always a normal sibling (incl. a `.zip` file), checked on its
    // own volume — routing to the ArchiveVolume would mis-consult the zip's index.
    let volume = match host.volumes().get(volume_id) {
        Some(v) => v,
        None => return (false, false, None),
    };

    let entry = match volume.get_metadata(new_app).await {
        Ok(e) => e,
        Err(cmdr_fs::volume::VolumeError::NotFound(_)) => {
            match place_new_entry(host.listings(), volume.as_ref(), volume_id, new_app, Some(old_app)).await {
                Ok(NewEntry::Taken(look_alike)) => *look_alike,
                // Respelled onto a name the folder holds exactly, which the rename
                // itself refuses (or, confirmed, replaces).
                Ok(NewEntry::Free(spelled)) if *spelled != *new_app && *spelled != *old_app => {
                    match volume.get_metadata(&spelled).await {
                        Ok(entry) => entry,
                        Err(_) => return (false, false, None),
                    }
                }
                // No conflict: nothing holds the name in any spelling. Several
                // look-alikes leave the rename itself to refuse, by name.
                _ => return (false, false, None),
            }
        }
        Err(_) => return (false, false, None), // Couldn't tell; the rename answers for itself
    };

    let is_case_only_rename = found_the_source_itself(host, volume.as_ref(), volume_id, ends).await;

    let conflict = ConflictFileInfo {
        name: entry.name.wire().into_owned(),
        size: entry.size.unwrap_or(0),
        modified: entry.modified_at.map(|t| t as i64),
        is_directory: entry.is_directory,
    };

    (true, is_case_only_rename, Some(conflict))
}

/// Whether renaming `from` to `to` in one folder lands on `from`'s own entry, a
/// case-only respell the volume folds onto one entry ([`found_the_source_itself`]):
/// what a confirmed replace asks before it treats the target as another entry.
pub(super) async fn lands_on_itself(
    host: &EngineHost,
    volume: &dyn Volume,
    volume_id: &VolumeId,
    from: &AppPath,
    to: &AppPath,
) -> bool {
    let Some(dir) = to.parent() else { return false };
    if from.parent() != Some(dir) {
        return false;
    }
    found_the_source_itself(
        host,
        volume,
        volume_id,
        &RenameEnds {
            old: from,
            new: to,
            dir,
        },
    )
    .await
}

/// Whether a lookup of `new_path` that just answered found the entry being
/// renamed, `old_path`, under its other spelling: a case-only rename on a
/// case-insensitive volume (an SMB share, an exFAT stick). No inode to compare
/// off the local disk, and the volume names the entry the way it was asked
/// (`SmbVolume::get_metadata` does), so the folder's listing decides: it holds
/// `old_path`'s name and not `new_path`'s, so the only entry the lookup could
/// have found is the source. A case-sensitive volume holding both names lists
/// both, and that's a real conflict.
///
/// Only for names that fold to one key (`fold_name`), so a plain conflict costs
/// no listing. One that can't be read answers "a conflict", which the dialog
/// shows rather than renaming over a file nobody looked at.
async fn found_the_source_itself(
    host: &EngineHost,
    volume: &dyn Volume,
    volume_id: &VolumeId,
    ends: &RenameEnds<'_>,
) -> bool {
    // Split by the app path: a POSIX server's `a\b.txt` is one name on every host.
    let (old_app, new_app, dir) = (ends.old, ends.new, ends.dir);
    let (Some(old_name), Some(new_name)) = (
        old_app.file_name().and_then(AppName::native_text),
        new_app.file_name().and_then(AppName::native_text),
    ) else {
        return false;
    };
    let (old_name, new_name) = (old_name.as_ref(), new_name.as_ref());
    if old_name == new_name || fold_name(old_name) != fold_name(new_name) {
        return false;
    }
    match ListedFolders::with_pane_listings(host.listings(), volume, volume_id)
        .entries_in(dir)
        .await
    {
        Ok(entries) => {
            entries.iter().any(|entry| entry.name == old_name) && !entries.iter().any(|entry| entry.name == new_name)
        }
        Err(e) => {
            log::debug!(target: "volume", "couldn't list {} to tell a case-only rename: {e}", LogPrivate::dir_path(dir), e = LogError(&e));
            false
        }
    }
}

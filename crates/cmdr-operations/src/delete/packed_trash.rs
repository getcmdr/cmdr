//! What a trash of a compress's originals ("Move into the archive") may take.
//!
//! The trash moves an item whole, so a folder in which nothing changed since the compress read it
//! goes in one piece. One holding a file that did change stays with that file, and what else the
//! compress packed in it goes piece by piece.
//!
//! It keeps less than the permanent delete does (`packed_sweep.rs`), since Undo brings an item
//! back: a file nothing can vouch for, tags the archive doesn't hold, and a newcomer in a folder that
//! goes whole all go along. `DETAILS.md` § "Originals a compress packed".

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use cmdr_fs::app_path::AppPathBuf;
use cmdr_operation_log::types::SkipReason;

use super::super::event_sinks::{OperationEventSink, SinkDecorator};
use super::super::packed_originals::PackedOriginals;
use super::super::state::WriteOperationState;
use super::super::transfer::left_in_source::LeftInSource;
use super::super::types::{SourceItemOutcome, TopLevelSkipped, WriteCompleteEvent, WriteSourceItemDoneEvent};
use super::super::wire_paths::{engine_text, start_native_io};

/// A picked source that stays, all of it or in part.
struct Staying {
    source: PathBuf,
    is_folder: bool,
}

/// How a trash of one compress's originals splits up.
pub(crate) struct PackedTrash {
    /// What goes, in the order it goes.
    pub(crate) going: Vec<PathBuf>,
    staying: Vec<Staying>,
    /// Nothing remembers what that compress packed, so everything stays.
    unproven: bool,
}

/// Splits `sources`, the originals of compress `packed_by`, into what goes and what stays.
///
/// Blocking: an `lstat` or two for everything the compress packed. A stop on the way hands back
/// `sources` as they are, for the trash to meet it before it takes the first one.
pub(crate) fn split(state: &WriteOperationState, packed_by: &str, sources: Vec<PathBuf>) -> PackedTrash {
    let Some(packed) = state.scope().stores().packed_originals().of(packed_by) else {
        log::warn!(
            target: "delete",
            "all {} originals of compress {packed_by} stay: no record of what it packed",
            sources.len()
        );
        return PackedTrash {
            going: Vec::new(),
            staying: sources.into_iter().map(Staying::of).collect(),
            unproven: true,
        };
    };
    let packed_at: Vec<(&AppPathBuf, PathBuf)> = packed
        .everything()
        .filter_map(|path| Some((path, start_native_io(path).ok()?)))
        .collect();
    let picked: HashSet<&Path> = sources.iter().map(PathBuf::as_path).collect();
    // Everything that changed, and every folder on the way up to the picked source it's in.
    let mut stays: HashSet<&Path> = HashSet::new();
    for (path, native) in &packed_at {
        if state.stop_or_park_sync() {
            return PackedTrash {
                going: sources,
                staying: Vec::new(),
                unproven: false,
            };
        }
        if changed(&packed, path, native) {
            for above in native.ancestors() {
                stays.insert(above);
                if picked.contains(above) {
                    break;
                }
            }
        }
    }
    let known: HashSet<&Path> = packed_at.iter().map(|(_, native)| native.as_path()).collect();
    let mut going: Vec<PathBuf> = Vec::new();
    let mut staying = Vec::new();
    for source in &sources {
        // One the compress never packed is in no archive.
        if stays.contains(source.as_path()) || !known.contains(source.as_path()) {
            staying.push(Staying::of(source.clone()));
        } else {
            going.push(source.clone());
        }
    }
    let whole = going.len();
    for (_, native) in &packed_at {
        let in_a_folder_that_stays = !picked.contains(native.as_path())
            && !stays.contains(native.as_path())
            && native.parent().is_some_and(|folder| stays.contains(folder));
        if in_a_folder_that_stays
            && !holds_tags_of_another(native, &known)
            && cmdr_fs::disk::symlink_metadata(native).is_ok()
        {
            going.push(native.clone());
        }
    }
    // The record keeps no order; the picked ones keep theirs.
    going[whole..].sort();
    if !staying.is_empty() {
        log::info!(
            target: "delete",
            "compress {packed_by}: {} of {} picked originals stay in place, whole or in part",
            staying.len(),
            sources.len()
        );
    }
    PackedTrash {
        going,
        staying,
        unproven: false,
    }
}

/// Whether what's at `native` isn't what the compress packed as `path` any more.
fn changed(packed: &PackedOriginals, path: &AppPathBuf, native: &Path) -> bool {
    if packed.walked(path) {
        // Its files say what changed inside. Something else under its name is a change of its own.
        return cmdr_fs::disk::symlink_metadata(native).is_ok_and(|now| !now.is_dir());
    }
    packed.changed_on_disk(path, native)
}

/// Whether `native` is the `._name` of another packed item, which is that one's tags: it stays
/// with one that stays, and on the disks that need it, it goes along with one that goes.
fn holds_tags_of_another(native: &Path, known: &HashSet<&Path>) -> bool {
    native
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("._"))
        // allowed-std-join: the local disk's own path, beside a file the record names
        .is_some_and(|item| known.contains(native.with_file_name(item).as_path()))
}

impl Staying {
    fn of(source: PathBuf) -> Self {
        let is_folder = cmdr_fs::disk::symlink_metadata(&source).is_ok_and(|now| now.is_dir());
        Self { source, is_folder }
    }
}

impl PackedTrash {
    /// A sink that has the trash's completion speak for what stayed too.
    pub(crate) fn sink<'a>(&'a self, inner: &'a dyn OperationEventSink, operation_id: &'a str) -> PackedTrashSink<'a> {
        PackedTrashSink {
            inner,
            operation_id,
            split: self,
        }
    }
}

/// Reports each source that stayed, then completes the trash.
///
/// ❗ A file that changed is no news to a person (#2330): only the counts of the completion know.
/// Originals nothing could vouch for are.
pub(crate) struct PackedTrashSink<'a> {
    inner: &'a dyn OperationEventSink,
    operation_id: &'a str,
    split: &'a PackedTrash,
}

impl SinkDecorator for PackedTrashSink<'_> {
    fn inner(&self) -> &dyn OperationEventSink {
        self.inner
    }

    fn emit_complete(&self, mut event: WriteCompleteEvent) {
        let mut left = LeftInSource::default();
        let mut skipped = TopLevelSkipped::default();
        for Staying { source, is_folder } in &self.split.staying {
            // A folder that stays may have lost everything else.
            let left_alone = !is_folder || self.split.unproven;
            self.inner.emit_source_item_done(WriteSourceItemDoneEvent {
                operation_id: self.operation_id.to_string(),
                source_path: engine_text(source),
                source_removed: false,
                outcome: if left_alone {
                    SourceItemOutcome::Skipped
                } else {
                    SourceItemOutcome::Done
                },
                skip_reason: left_alone.then_some(if self.split.unproven {
                    SkipReason::UnverifiablePrecondition
                } else {
                    SkipReason::Drift
                }),
            });
            if *is_folder {
                skipped.folders += 1;
            } else {
                skipped.files += 1;
            }
            if self.split.unproven {
                left.note_unproven(source, *is_folder);
            }
        }
        if !self.split.staying.is_empty() {
            event.top_level_skipped = Some(skipped);
            event.appeared_during_move = left.appeared_during_move();
        }
        self.inner.emit_complete(event);
    }
}

//! Comparing a clash's two files while its question is on screen: what the prompt
//! offers ([`compare_offer`]), and the comparison the engine runs by itself.
//!
//! - **When it compares by itself is [`compare_offer`]'s call alone**, a pure
//!   function over both sides' [`SideFacts`]; the resolvers of both engines gather
//!   the facts here and ask it.
//! - **It starts after `write-conflict` went out** ([`start`], which each resolver
//!   calls right after its emit), so a verdict can't overtake its question, and it
//!   runs on the host's runtime, ❌ never in the resolver's future.
//! - **It belongs to its clash**: the slot holds its stop handle
//!   (`ConflictSlot::begin_compare`), so an answer, a cancel, a rollback, or the
//!   next clash stops it, and a stopped one says nothing.
//!
//! Reading the bytes is `cmdr_fs::volume::content_compare`'s; when they match, what else the
//! files wear is `cmdr_fs`'s `metadata::compare_local_metadata`. Decisions:
//! `DETAILS.md` § "Comparing a clash's files".

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::metadata::MetadataComparison;
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::content_compare::{CompareSide, ContentVerdict, compare_files};
use cmdr_fs::volume::{EntryKind, Volume};
use tokio_util::sync::CancellationToken;

use super::conflict_slot::{ClashFile, ClashFiles};
use super::host::EngineEvents;
use super::state::WriteOperationState;
use super::types::{
    CompareVolumes, ConflictCompareVerdict, ConflictId, TransferRole, WriteConflictCompareProgressEvent,
    WriteConflictComparedEvent,
};

/// How often a comparison may report its progress.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);

// ============================================================================
// What a prompt offers
// ============================================================================

/// What decides whether one side of a clash can be compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SideFacts {
    /// An ordinary file, asked of the ENTRY: a folder isn't, nor is a link
    /// (whatever it points at), a pipe, or a device.
    plain_file: bool,
    /// Its exact size, when known.
    size: Option<u64>,
    /// Whether the filesystem holding it is one of this machine's own disks
    /// (`local_disk::is_on_own_disk`); `false` unasked when the sizes already rule
    /// comparing out. ❌ Never "it goes through the local engine":
    /// a mounted share does too.
    on_own_disk: bool,
    /// Whether its bytes live only in the cloud, so reading it downloads it.
    online_only: bool,
}

/// What a clash's prompt offers for its two files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompareOffer {
    /// Nothing: at least one side isn't a plain file.
    Nothing,
    /// The compare window, which the person opens if they want it.
    Window,
    /// The compare window, and the engine compares the files by itself.
    ByItself {
        /// The size both files share.
        size: u64,
    },
}

/// THE rule for when the engine compares a clash's files by itself: both plain
/// files, exactly the same size (0 bytes included), both on this machine's own
/// disks, and neither a cloud stub. Anything unknown means no: the comparison
/// nobody asked for may cost local disk reads, ❌ never network traffic.
fn compare_offer(source: SideFacts, destination: SideFacts) -> CompareOffer {
    if !(source.plain_file && destination.plain_file) {
        return CompareOffer::Nothing;
    }
    let cheap_to_read = |side: SideFacts| side.on_own_disk && !side.online_only;
    match (source.size, destination.size) {
        (Some(size), Some(other)) if size == other && cheap_to_read(source) && cheap_to_read(destination) => {
            CompareOffer::ByItself { size }
        }
        _ => CompareOffer::Window,
    }
}

/// One side of a clash, read for [`ClashCompare`].
struct Side<'a> {
    volume_id: &'a str,
    file: ClashFile,
    facts: SideFacts,
}

/// What a resolver puts on its prompt about comparing the two files.
// DEFAULT-OK: a clash with nothing to compare (a folder, a link, no volume by that id) offers nothing.
#[derive(Default)]
pub(crate) struct ClashCompare {
    /// The event's `compare_volumes`.
    pub(crate) volumes: Option<CompareVolumes>,
    /// What the slot is armed with: `Some` when the engine compares by itself.
    pub(crate) files: Option<ClashFiles>,
}

impl ClashCompare {
    fn of(source: Side<'_>, destination: Side<'_>) -> Self {
        let size = match compare_offer(source.facts, destination.facts) {
            CompareOffer::Nothing => return Self::default(),
            CompareOffer::Window => None,
            CompareOffer::ByItself { size } => Some(size),
        };
        Self {
            volumes: Some(CompareVolumes {
                source: source.volume_id.to_owned(),
                destination: destination.volume_id.to_owned(),
            }),
            files: size.map(|size| ClashFiles {
                source: source.file,
                destination: destination.file,
                size,
            }),
        }
    }

    /// A local-engine clash's, over the paths the resolver holds. A few `stat`s of
    /// two files it just stat'd.
    pub(crate) fn of_local(state: &WriteOperationState, source: &Path, destination: &Path) -> Self {
        let scope = state.scope();
        let (source_id, destination_id) = scope.local_ids_for(source, Some(destination));
        let Some((source_facts, destination_facts)) = native_facts(source, destination) else {
            return Self::default();
        };
        let side = |volume_id, path, facts| {
            Some(Side {
                volume_id,
                file: ClashFile {
                    volume: scope.host().volumes().get(volume_id)?,
                    path: crate::wire_paths::engine_app(path).ok()?,
                },
                facts,
            })
        };
        match (
            side(source_id, source, source_facts),
            side(destination_id, destination, destination_facts),
        ) {
            (Some(source), Some(destination)) => Self::of(source, destination),
            _ => Self::default(),
        }
    }

    /// A volume-engine clash's, over the volumes and paths the resolver holds.
    /// Neither side is a folder; whether one is a link is asked here.
    pub(crate) async fn of_volumes(
        state: &WriteOperationState,
        source: (&Arc<dyn Volume>, &AppPath),
        destination: (&Arc<dyn Volume>, &AppPath),
    ) -> Self {
        let volumes = state.scope().host().volumes();
        // A host with no local disk is the browser demo, which has no compare window.
        if volumes.local_disk_id().is_none() {
            return Self::default();
        }
        let Some((source_id, destination_id)) = volume_ids(state) else {
            return Self::default();
        };
        if volumes.get(source_id).is_none() || volumes.get(destination_id).is_none() {
            return Self::default();
        }
        let Some((source_facts, destination_facts)) = volume_facts(state, source, destination).await else {
            return Self::default();
        };
        let side = |volume_id, (volume, path): (&Arc<dyn Volume>, &AppPath), facts| Side {
            volume_id,
            file: ClashFile {
                volume: Arc::clone(volume),
                path: path.to_owned(),
            },
            facts,
        };
        Self::of(
            side(source_id, source, source_facts),
            side(destination_id, destination, destination_facts),
        )
    }
}

/// The ids of the two volumes a volume-engine transfer runs between.
fn volume_ids(state: &WriteOperationState) -> Option<(&str, &str)> {
    if let Some(sides) = &state.sides {
        return Some((&sides.source.volume_id, &sides.destination.volume_id));
    }
    let (source, destination) = state.journal_volumes.as_ref()?;
    Some((source, destination))
}

/// The facts of two files at native paths, or `None` when either won't stat.
/// Metadata only: asking downloads nothing. The disk and cloud questions cost more
/// (a mount lookup), so only two plain files of one size are asked them.
fn native_facts(source: &Path, destination: &Path) -> Option<(SideFacts, SideFacts)> {
    let entry = |path| cmdr_fs::disk::symlink_metadata(path).ok();
    let (ours, theirs) = (entry(source)?, entry(destination)?);
    let ask = ours.is_file() && theirs.is_file() && ours.len() == theirs.len();
    let facts = |entry: std::fs::Metadata, path| SideFacts {
        plain_file: entry.is_file(),
        size: Some(entry.len()),
        on_own_disk: ask && crate::local_disk::is_on_own_disk(path),
        online_only: ask && cmdr_fs::cloud_files::is_online_only_at(path),
    };
    Some((facts(ours, source), facts(theirs, destination)))
}

/// The facts of two files on volumes: the OS's when both volumes are mounted folders
/// (which may still be shares), else only what kind each is, which is all a pair the
/// engine never reads by itself needs.
async fn volume_facts(
    state: &WriteOperationState,
    source: (&Arc<dyn Volume>, &AppPath),
    destination: (&Arc<dyn Volume>, &AppPath),
) -> Option<(SideFacts, SideFacts)> {
    if let (Some(source), Some(destination)) = (
        native_path(source.0, source.1),
        native_path(destination.0, destination.1),
    ) {
        let runtime = state.scope().host().runtime();
        return runtime
            .spawn_blocking(move || native_facts(&source, &destination))
            .await
            .ok()?;
    }
    // `entry_kind`, ❌ not `get_metadata`, which follows a link on SFTP and NFS.
    let kind_only = async |(volume, path): (&Arc<dyn Volume>, &AppPath)| {
        let kind = volume.entry_kind(path).await.ok()?;
        Some(SideFacts {
            plain_file: kind == EntryKind::File,
            size: None,
            on_own_disk: false,
            online_only: false,
        })
    };
    let (source, destination) = tokio::join!(kind_only(source), kind_only(destination));
    Some((source?, destination?))
}

// ============================================================================
// The comparison
// ============================================================================

/// Starts comparing the files of the clash `conflict_id`, which `state` is parked
/// on, and returns at once: progress and the verdict go out through `EngineEvents`.
/// `false` when there's nothing to compare: the clash is over, was never the
/// engine's to compare, is being compared already, or has its verdict.
///
/// ❗ A resolver calls it AFTER `emit_conflict`.
pub(crate) fn start(state: &Arc<WriteOperationState>, operation_id: &str, conflict_id: ConflictId) -> bool {
    let Some((files, stop)) = state.conflict_slot.begin_compare(conflict_id, &state.stop_work) else {
        return false;
    };
    let host = state.scope().host();
    let runtime = host.runtime();
    let comparison = Comparison {
        // Weak: a state that's gone took the clash with it.
        state: Arc::downgrade(state),
        events: Arc::clone(host.events_arc()),
        operation_id: operation_id.to_owned(),
        conflict_id,
        files,
        stop,
    };
    let task = comparison.run(runtime.clone());
    drop(runtime.spawn(task));
    true
}

/// How long the metadata of two files of equal bytes may take to read. It's a few small reads,
/// so only a huge resource fork or a disk gone silent gets here, and the prompt then hears the
/// plain "same" rather than waiting on it.
const METADATA_PATIENCE: Duration = Duration::from_secs(2);

/// The verdict for two files of equal bytes whose metadata compared as `metadata`.
fn same_bytes_verdict(metadata: MetadataComparison) -> ConflictCompareVerdict {
    match metadata {
        // Unknown claims nothing: the bytes are all that was compared.
        MetadataComparison::Same | MetadataComparison::Unknown => ConflictCompareVerdict::Same,
        MetadataComparison::TagsDiffer => ConflictCompareVerdict::SameExceptTags,
        MetadataComparison::OthersDiffer => ConflictCompareVerdict::SameExceptMetadata,
    }
}

/// `path` as the OS spells it, when `volume` is a folder on this machine.
pub(crate) fn native_path(volume: &Arc<dyn Volume>, path: &AppPath) -> Option<PathBuf> {
    volume
        .local_path()
        .and_then(|root| crate::wire_paths::os_key_under(&root, path))
}

/// What a metadata comparison answered, waited for no longer than [`METADATA_PATIENCE`]:
/// `Unknown` past it. `None` when `stop` fired first.
async fn metadata_within_patience(
    reading: impl Future<Output = MetadataComparison>,
    stop: &CancellationToken,
) -> Option<MetadataComparison> {
    tokio::select! {
        biased;
        () = stop.cancelled() => None,
        found = crate::rt::time::timeout(METADATA_PATIENCE, reading) => Some(found.unwrap_or(MetadataComparison::Unknown)),
    }
}

/// One comparison, from its start to its verdict or its stop.
struct Comparison {
    state: Weak<WriteOperationState>,
    events: Arc<dyn EngineEvents>,
    operation_id: String,
    conflict_id: ConflictId,
    files: Arc<ClashFiles>,
    stop: CancellationToken,
}

impl Comparison {
    async fn run(self, runtime: Runtime) {
        let ClashFiles {
            source,
            destination,
            size,
        } = &*self.files;
        // The bytes compared so far, and when that was last reported.
        let progress = Mutex::new((0u64, crate::rt::now()));
        let on_bytes = |bytes: u64| {
            let mut so_far = progress.lock_ignore_poison();
            so_far.0 += bytes;
            if crate::rt::since(so_far.1) < PROGRESS_INTERVAL || self.stop.is_cancelled() {
                return;
            }
            so_far.1 = crate::rt::now();
            let bytes_compared = so_far.0;
            drop(so_far);
            self.events
                .conflict_compare_progress(WriteConflictCompareProgressEvent {
                    operation_id: self.operation_id.clone(),
                    conflict_id: self.conflict_id,
                    bytes_compared,
                    total_bytes: *size,
                });
        };
        let found = compare_files(
            (&source.volume, &source.path),
            (&destination.volume, &destination.path),
            *size,
            &runtime,
            &self.stop,
            &on_bytes,
        )
        .await;
        // Stopped: the clash is over, and nobody is left to tell.
        let Some(found) = found else { return };
        let verdict = match found {
            ContentVerdict::Same => match self.compare_metadata(&runtime).await {
                Some(metadata) => same_bytes_verdict(metadata),
                None => return,
            },
            ContentVerdict::Differs => ConflictCompareVerdict::Differs,
            ContentVerdict::Unreadable(CompareSide::Left) => ConflictCompareVerdict::Unreadable {
                side: TransferRole::Source,
            },
            ContentVerdict::Unreadable(CompareSide::Right) => ConflictCompareVerdict::Unreadable {
                side: TransferRole::Destination,
            },
        };
        // The slot says whether the clash is still open, under the lock an answer
        // takes. The event goes out after it (no engine lock across a seam call), so
        // one settled just before an answer can still follow it, naming its clash.
        let settled = self
            .state
            .upgrade()
            .is_some_and(|state| state.conflict_slot.settle_compare(self.conflict_id, verdict));
        if !settled {
            return;
        }
        log::info!(
            "conflict compare: op={} clash={:?}: {verdict:?}",
            self.operation_id,
            self.conflict_id
        );
        self.events.conflict_compared(WriteConflictComparedEvent {
            operation_id: self.operation_id,
            conflict_id: self.conflict_id,
            verdict,
        });
    }

    /// What the two files wear beyond their bytes, `Unknown` when a side isn't a file on this
    /// machine. `None` when the clash ended first. Read on a blocking thread that stops at its
    /// next read once nobody waits for it.
    async fn compare_metadata(&self, runtime: &Runtime) -> Option<MetadataComparison> {
        let ClashFiles {
            source, destination, ..
        } = &*self.files;
        let (Some(source), Some(destination)) = (
            native_path(&source.volume, &source.path),
            native_path(&destination.volume, &destination.path),
        ) else {
            return Some(MetadataComparison::Unknown);
        };
        let stop = self.stop.child_token();
        let _stops_the_read = stop.clone().drop_guard();
        let reading = runtime.spawn_blocking(move || {
            crate::local_disk::compare_metadata(&source, &destination, &|| stop.is_cancelled())
        });
        // A panicked read answers nothing, like one that couldn't be made.
        let found = async { reading.await.unwrap_or(MetadataComparison::Unknown) };
        metadata_within_patience(found, &self.stop).await
    }
}

#[cfg(test)]
#[path = "conflict_compare_tests.rs"]
mod tests;

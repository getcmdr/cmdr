//! The items one batch rename, or its undo, parks under a name of Cmdr's own for a moment
//! (`.cmdr-bulk-rename-…`), so two names can swap or change only their case.
//!
//! ❗ A parked item is a whole file or folder of the person's, hidden. When Cmdr dies or the drive
//! goes in that moment, nothing else knows where it is: the history keeps its rows in memory until
//! the operation ends. So [`ParkedItems::park_local`] and [`ParkedItems::park_on`] write down both
//! its names BEFORE it moves, or refuse, and then it must ❌ not move. The leftover sweep gives it
//! a name back (`in_flight_sweep_parked.rs`): at the next launch, when its drive comes back, or,
//! for one an operation couldn't put back itself, right after that operation.

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::Volume;

use super::super::hidden_links::may_be_a_hidden_link;
use super::super::host::EngineHost;
use super::super::scope::OpScope;
use super::super::sync_primitives::mpsc;
use super::super::transfer_sides::root_is_listed;
use super::super::wire_paths::{os_key_under, os_root_key};
use super::{
    ItemKind, Ledger, NotOnDisk, OnDisk, Record, RecordHome, VolumeHome, sweep, tracked_record, volume_record,
};

/// One operation's parked items, and the ones it had to leave.
pub(crate) struct ParkedItems {
    ledger: Ledger,
    host: Arc<EngineHost>,
    /// How this operation's volume states its paths, worked out once: a rename, and its undo,
    /// stay on one volume.
    space: OnceLock<Space>,
    /// Still parked when the operation gave up on them ([`Self::leave`]).
    left: Mutex<Vec<Record>>,
}

/// Where a volume's records live.
enum Space {
    /// On this machine's filesystem, as `home` states paths; `root` anchors the volume's.
    Native { root: AppPathBuf, home: RecordHome },
    /// In the volume's own namespace.
    OfVolume(VolumeHome),
}

/// The record of one parked item. ❗ Whoever parked it says how that ended: [`ParkedItems::landed`]
/// or [`ParkedItems::leave`]. Dropped, it stays on disk for the next launch, which is right for an
/// operation that died.
#[must_use = "say how it ended: `landed` or `leave`"]
pub(crate) struct Parked(Record);

impl ParkedItems {
    /// The parked items of the operation that runs in `scope`.
    pub(crate) fn of(scope: &OpScope) -> Self {
        Self {
            ledger: scope.stores().ledger().clone(),
            host: Arc::clone(scope.host_arc()),
            space: OnceLock::new(),
            left: Mutex::default(),
        }
    }

    /// Writes down that the local disk's item at `from`, on its way to `onward`, is about to move
    /// to `parked`. Blocks until the line is written, so ❌ never on an async worker.
    pub(crate) fn park_local(&self, parked: &Path, from: &Path, onward: &Path) -> Result<Parked, NotOnDisk> {
        let kind = ItemKind::Parked {
            destination: from.to_path_buf(),
            onward: onward.to_path_buf(),
        };
        let record = tracked_record(&RecordHome::local(), kind, parked);
        let (done, reached) = mpsc::sync_channel(1);
        let on_disk = self
            .ledger
            .record_confirmed(&record, move |written| {
                let _ = done.send(written);
            })
            .unwrap_or_else(|| match reached.recv() {
                Ok(true) => OnDisk::Written,
                // An Err means the writer is gone with the line still queued.
                Ok(false) | Err(_) => OnDisk::Missing,
            });
        self.unless_missing(record, on_disk)
    }

    /// [`Self::park_local`] for an item on `volume`, registered as `volume_id`.
    pub(crate) async fn park_on(
        &self,
        volume_id: &str,
        volume: &dyn Volume,
        parked: &AppPath,
        from: &AppPath,
        onward: &AppPath,
    ) -> Result<Parked, NotOnDisk> {
        let hidden_link = may_be_a_hidden_link(volume, from).await;
        let record = self
            .space
            .get_or_init(|| self.space_of(volume_id, volume))
            .record(parked, (from, onward), hidden_link)
            .ok_or(NotOnDisk)?;
        let (done, reached) = tokio::sync::oneshot::channel();
        let answered = self.ledger.record_confirmed(&record, move |written| {
            let _ = done.send(written);
        });
        let on_disk = match answered {
            Some(on_disk) => on_disk,
            None => match reached.await {
                Ok(true) => OnDisk::Written,
                Ok(false) | Err(_) => OnDisk::Missing,
            },
        };
        self.unless_missing(record, on_disk)
    }

    fn unless_missing(&self, record: Record, on_disk: OnDisk) -> Result<Parked, NotOnDisk> {
        if on_disk == OnDisk::Missing {
            self.ledger.retire_record(&record);
            return Err(NotOnDisk);
        }
        Ok(Parked(record))
    }

    fn space_of(&self, volume_id: &str, volume: &dyn Volume) -> Space {
        let Some(root) = volume.local_path() else {
            return Space::OfVolume(VolumeHome::new(volume_id));
        };
        let own_disk = self.host.volumes().local_disk(volume_id).is_some();
        // A drive that can leave states its paths under its root, wherever that is next time. A
        // plain folder shown as a volume (`~/Dropbox`) never arrives, so it's the disk's.
        let home = match os_root_key(&root) {
            Some(native) if !own_disk && root_is_listed(&native) != Some(false) => {
                RecordHome::mount(volume_id, &native)
            }
            _ => RecordHome::local(),
        };
        Space::Native { root, home }
    }

    /// The item is off its private name, or never went there.
    pub(crate) fn landed(&self, Parked(record): Parked) {
        self.ledger.retire_record(&record);
    }

    /// The item may still be on its private name, and this operation can't do more about it.
    pub(crate) fn leave(&self, Parked(record): Parked) {
        self.left.lock_ignore_poison().push(record);
    }

    /// Leaves what [`Self::leave`] took to the sweep, which tries at once where the drive is
    /// there: whatever refused the put-back may be over. ❗ Only once the operation's journal is
    /// finalized, since the sweep then writes the rows of the finished operation.
    pub(crate) fn release(&self) {
        for record in std::mem::take(&mut *self.left.lock_ignore_poison()) {
            let Some(volume_id) = record.volume_id().map(str::to_string) else {
                sweep::settle_in_background(&self.ledger, &self.host, "root", vec![record]);
                continue;
            };
            self.ledger.store().pending.insert(record);
            self.ledger.ensure_arrival_listener(&self.host);
            // One that isn't serving right now announces itself when it is, ❌ and a try into a
            // dead connection could outlast that.
            let serves = self
                .host
                .volumes()
                .get(&volume_id)
                .is_some_and(|volume| volume.connection_state().is_none_or(|connection| connection.is_live()));
            if serves {
                sweep::on_volume_arrival(&self.ledger, &self.host, &volume_id);
            }
        }
    }
}

impl Space {
    /// `None` for a path this machine can't spell.
    fn record(&self, parked: &AppPath, (from, onward): (&AppPath, &AppPath), hidden_link: bool) -> Option<Record> {
        Some(match self {
            Self::Native { root, home } => {
                let kind = ItemKind::Parked {
                    destination: os_key_under(root, from)?,
                    onward: os_key_under(root, onward)?,
                };
                tracked_record(home, kind, &os_key_under(root, parked)?)
            }
            Self::OfVolume(home) => {
                let kind = ItemKind::Parked {
                    destination: from.to_owned(),
                    onward: onward.to_owned(),
                };
                volume_record(&home.clone().of_a_hidden_link(hidden_link), kind, parked)
            }
        })
    }
}

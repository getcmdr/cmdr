//! Where a transfer between two volumes puts its files: the volume, and the folder the person
//! picked. A leaf the operation state owns, noted by the transfer as it starts to run, so a wait
//! deep inside one item can ask about the destination without every step handing it down.

use std::sync::{Arc, OnceLock, Weak};

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::volume::Volume;

/// See the module docs. Empty until the transfer runs, and for an operation that isn't one.
// DEFAULT-OK: nothing noted is "no transfer's destination", which every read takes as such.
#[derive(Default)]
pub(crate) struct TransferDestination(OnceLock<Noted>);

struct Noted {
    /// Held weakly: the transfer holds its volumes itself, for as long as it runs.
    volume: Weak<dyn Volume>,
    folder: AppPathBuf,
}

impl TransferDestination {
    /// The transfer puts its files into `folder` on `volume`.
    pub(crate) fn note(&self, volume: &Arc<dyn Volume>, folder: &AppPath) {
        // allowed-discarded-outcome: one state runs one transfer, so a second note says the same.
        let _ = self.0.set(Noted {
            volume: Arc::downgrade(volume),
            folder: folder.to_owned(),
        });
    }

    /// The folder on `volume` the files go into, when `volume` is the destination.
    pub(crate) fn folder_on(&self, volume: &Arc<dyn Volume>) -> Option<&AppPath> {
        let noted = self.0.get()?;
        std::ptr::addr_eq(noted.volume.as_ptr(), Arc::as_ptr(volume)).then_some(&*noted.folder)
    }
}

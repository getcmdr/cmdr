//! Has a mounted share show a file's real date before the operation looks at it
//! (`../mounted_dates.rs`), off the async runtime.

use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::Volume;

use super::super::mounted_dates::Settled;
use super::super::wire_paths::local_file;
use super::WriteOperationState;

impl WriteOperationState {
    /// [`MountedDates::settle`](super::super::mounted_dates::MountedDates::settle) for the file at
    /// `path` on `volume`. A server Cmdr talks to itself always says its own dates.
    pub(crate) async fn settle_date(&self, volume: &dyn Volume, path: &AppPath) -> Settled {
        let Some(file) = local_file(volume, path) else {
            return Settled::AsShown;
        };
        let dates = Arc::clone(&self.mounted_dates);
        self.scope()
            .host()
            .runtime()
            .spawn_blocking(move || dates.settle(&file))
            .await
            .unwrap_or(Settled::Refused)
    }
}

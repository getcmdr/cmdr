//! The volumes a reversal acts on, as its own operation sees them (`../held_volumes.rs`).

use std::pin::Pin;
use std::sync::Arc;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::Volume;
use cmdr_fs::volume::app_paths::RootMove;
use cmdr_operation_log::rollback::VolumeLookup;

use super::super::state::WriteOperationState;

/// The registry as one operation sees it, for the undo planner, which looks every item's
/// volume up as it goes.
pub(super) struct OperationLookup<'a>(pub(super) &'a WriteOperationState);

impl VolumeLookup for OperationLookup<'_> {
    fn get(&self, volume_id: &str) -> Option<Arc<dyn Volume>> {
        self.0.volume(volume_id)
    }

    fn serving<'a>(
        &'a self,
        volume_id: &'a str,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Option<Arc<dyn Volume>>> + Send + 'a>> {
        match self.0.held_volumes.switched_off(volume_id) {
            Some(volume) => Box::pin(async move { Some(volume) }),
            None => self.0.scope().host().volumes().serving(volume_id, path),
        }
    }

    fn root_move(&self, volume_id: &str) -> Option<RootMove> {
        self.0.scope().host().volumes().root_move(volume_id)
    }
}

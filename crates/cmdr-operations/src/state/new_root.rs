//! Whether a copy's one folder has to be a new one: an extract's (`../extract/plan.rs`),
//! which never merges into what's there. `../transfer/volume/free_folder_name.rs` keeps it so.

use std::sync::atomic::Ordering;

use super::WriteOperationState;

impl WriteOperationState {
    /// Before the copy starts, once its turn settled what it copies.
    pub(crate) fn make_its_root_new(&self) {
        self.root_must_be_new.store(true, Ordering::Relaxed);
    }

    pub(crate) fn root_must_be_new(&self) -> bool {
        self.root_must_be_new.load(Ordering::Relaxed)
    }
}

//! The one folder whose own links a copy leaves where they are: a whole archive's root,
//! which an extract lands under a new name (`../extract/plan.rs`).

use cmdr_fs::app_path::{AppPath, AppPathBuf};

use super::WriteOperationState;

impl WriteOperationState {
    /// The links directly in `folder` stay where they are, each a counted skip. The ones
    /// deeper down land as every archive's do (`transfer/volume/links_last.rs`).
    ///
    /// ❗ Before the copy starts, and once: a walk reads it at every link.
    pub(crate) fn leave_links_right_in(&self, folder: &AppPath) {
        let set = self.links_stay_in.set(folder.to_owned());
        debug_assert!(set.is_ok(), "one operation extracts one archive");
    }

    /// Whether a link listed in `folder` stays there.
    pub(crate) fn links_stay_right_in(&self, folder: &AppPath) -> bool {
        self.links_stay_in
            .get()
            .is_some_and(|kept: &AppPathBuf| **kept == *folder)
    }
}

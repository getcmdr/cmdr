//! This app's visit store, built at launch, and the one thing the index gets of it.

use std::collections::HashMap;
use std::sync::Arc;

use cmdr_fs::volume::VolumeId;
use cmdr_index::importance::VisitCounts;
use cmdr_visits::VisitStore;
use tauri::AppHandle;

/// Build the visit store over the app data dir and start moving in what older builds kept
/// inside their importance store.
///
/// Call once, right after the instance lock and before the index is built: the move
/// deletes files, which is only safe while no other process can have them open.
pub(crate) fn install(app: &AppHandle) {
    match crate::config::resolved_app_data_dir(app) {
        Ok(data_dir) => {
            let store = Arc::new(VisitStore::new(&data_dir));
            store.move_older_builds_visits_in(&crate::config::drive_index_dir(&data_dir));
            crate::visits_host::install(store);
        }
        Err(e) => log::warn!(target: "visits", "no visits are kept this run (no data dir): {e}"),
    }
}

/// What the folder scorer reads visits through: counts, and nothing that writes or deletes.
pub(crate) fn for_scoring() -> Arc<dyn VisitCounts> {
    Arc::new(CountsOnly(crate::visits_host::visits().cloned()))
}

struct CountsOnly(Option<Arc<VisitStore>>);

impl VisitCounts for CountsOnly {
    fn counts(&self, volume_id: &VolumeId) -> HashMap<String, u32> {
        let Some(store) = &self.0 else { return HashMap::new() };
        let visits = store.visits(volume_id).into_iter();
        visits.map(|(path, (count, _))| (path, count)).collect()
    }

    fn wait_until_settled(&self) {
        if let Some(store) = &self.0 {
            store.wait_until_settled();
        }
    }
}

#[cfg(test)]
mod tests {
    use cmdr_fs::testing::test_volume_id;

    use super::*;

    /// The scorer gets each drive's own counts, as the store keeps them.
    #[test]
    fn the_scorer_reads_the_stores_counts() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = Arc::new(VisitStore::new(dir.path()));
        let (root, share) = (test_volume_id("root"), test_volume_id("smb-testnas"));
        for at in [1, 2] {
            let _asked = store.note(&root, "/Users/test_user_1/projects", at);
        }
        store.save().expect("visits");

        let counts = CountsOnly(Some(store));

        assert_eq!(
            counts.counts(&root),
            HashMap::from([("/Users/test_user_1/projects".to_string(), 2)])
        );
        assert!(counts.counts(&share).is_empty());
        assert!(CountsOnly(None).counts(&root).is_empty());
    }
}

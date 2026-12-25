//! ❗ A change of case alone, in the two steps macOS and Windows take, cut off at each: the item is
//! never lost under the private name between them. Called directly, since a batch on Linux makes
//! the change in one step.

use std::path::Path;
use std::sync::Arc;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::TestDir;

use super::*;
use crate::testing::TestOperations;

const LEDGER: &str = "in-flight-temps.log";

/// Kills the app (by a panic on its thread) at the `left`th announcement, two per step.
struct DyingWrites {
    left: std::sync::atomic::AtomicUsize,
    ledger: PathBuf,
    kept: PathBuf,
}

struct Death;

impl crate::host::OwnWrites for DyingWrites {
    fn announce(&self, _path: &Path) {
        if self.left.fetch_sub(1, std::sync::atomic::Ordering::SeqCst) == 1 {
            std::fs::copy(&self.ledger, &self.kept).expect("the ledger is there");
            std::panic::resume_unwind(Box::new(Death));
        }
    }
}

fn names_in(dir: &Path) -> Vec<String> {
    cmdr_fs::dir_read::read_dir(dir)
        .expect("it lists")
        .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn a_change_of_case_that_dies_between_its_two_steps_gets_its_old_name_back() {
    // At step 2 the item is on the private name; at "3", past the end, the rename is done.
    for (at_step, is_hidden, after) in [(1, false, "IMG_1.JPG"), (2, true, "IMG_1.JPG"), (3, false, "img_1.jpg")] {
        let dir = TestDir::new("case_only");
        let (data, left) = (TestDir::new("case_only_data"), TestDir::new("case_only_left"));
        std::fs::write(dir.join("IMG_1.JPG"), "a photo").expect("seed");
        let writes = Arc::new(DyingWrites {
            left: (2 * at_step - 1).into(),
            ledger: data.join(LEDGER),
            kept: left.join(LEDGER),
        });
        let engine = TestOperations::with(|builder| builder.own_writes(writes));
        engine.claim_ledger(Some(&data)).expect("the first claim").wait();
        let recorder = BulkRenameRecorder::new(Arc::new(engine.op_scope()), "root".to_string());
        let row = BulkRenameRow {
            row_id: "1".to_string(),
            expected_fingerprint: SourceFingerprint::capture_local(&dir.join("IMG_1.JPG")).expect("a fingerprint"),
            source: crate::testing::app_path_of(&dir.join("IMG_1.JPG")),
            destination: crate::testing::app_path_of(&dir.join("img_1.jpg")),
        };
        let ends = StdEnds::of(&row).expect("native");
        let mut outcome = BulkRenameOutcome::Skipped;

        let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            rename_local_case_only(&row, &ends, &mut outcome, &recorder);
        }));

        assert_eq!(run.is_err(), at_step < 3, "step {at_step}");
        let hidden = names_in(&dir)
            .iter()
            .any(|name| name.starts_with(BULK_RENAME_TEMP_PREFIX));
        assert_eq!(hidden, is_hidden, "step {at_step}");
        let next = TestOperations::new();
        if at_step < 3 {
            next.claim_ledger(Some(&left)).expect("the claim").wait();
        }

        assert_eq!(names_in(&dir), [after], "step {at_step}");
        assert_eq!(std::fs::read(dir.join(after)).expect("it reads"), b"a photo");
        let told = next.events().renamed_items_back.lock_ignore_poison();
        let expected = is_hidden.then(|| crate::RenamedItemBack {
            name_before: "IMG_1.JPG".to_string(),
            name_now: "IMG_1.JPG".to_string(),
        });
        assert_eq!(*told, Vec::from_iter(expected), "step {at_step}");
    }
}

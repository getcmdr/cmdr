//! Two folders on one drive, links between them (#2338): the first run lands each link as the
//! link, and the second comparison has nothing left to do, whatever the copied links' dates say.

use std::path::Path;
use std::sync::Arc;

use cmdr_fs::testing::{symlink, test_volume_id};
use cmdr_sync::model::{CompareBy, CompareOptions, SyncMode, Verdict};
use cmdr_sync::presets::SyncLocation;

use super::error::SyncError;
use super::run_test::{roomy, run};
use super::test_support::{opened, options, store};
use crate::ignore_poison::IgnorePoison;

const LINKS: [(&str, &str); 4] = [
    ("to-file", "real.txt"),
    ("to-folder", "folder"),
    ("to-nowhere", "gone"),
    ("folder/to-file", "in.txt"),
];

/// Dates the link itself years back, so its copy, made now, is newer by any tolerance.
fn date_back(link: &Path) {
    let touched = std::process::Command::new("touch")
        .args(["-h", "-t", "202001010000"])
        .arg(link)
        .status()
        .expect("touch runs");
    assert!(touched.success(), "the link itself is dated");
}

#[tokio::test]
async fn a_second_comparison_finds_no_difference_between_copied_links() {
    for by in [CompareBy::DateAndSize, CompareBy::SizeOnly, CompareBy::Content] {
        for mode in [SyncMode::MirrorRight, SyncMode::UpdateRight, SyncMode::BothWays] {
            let what = format!("{by:?}, {mode:?}");
            let dir = crate::test_support::TestDir::new("sync-one-drive-links");
            std::fs::create_dir_all(dir.join("L/folder")).expect("a folder");
            std::fs::create_dir_all(dir.join("R")).expect("a folder");
            std::fs::write(dir.join("L/real.txt"), b"real").expect("a file");
            std::fs::write(dir.join("L/folder/in.txt"), b"in").expect("a file");
            for (link, target) in LINKS {
                let link = dir.join("L").join(link);
                symlink(target, &link).expect("a link");
                date_back(&link);
            }
            let id = format!("sync-test-one-drive-{}", uuid::Uuid::new_v4());
            let disk =
                cmdr_local::LocalVolume::local_folder("Disk", "/", cmdr_fs::volume::host::VolumeHost::detached());
            crate::volume_registry::get_volume_manager().register(&test_volume_id(&id), Arc::new(disk));
            let at = |side: &str| SyncLocation {
                volume_id: test_volume_id(&id),
                path: crate::test_support::native_app_path(dir.join(side)).wire().into_owned(),
            };
            let compare = CompareOptions { by, ..options() };
            let sessions = store();

            let (first, ready) = opened(&sessions, at("L"), at("R"), mode, compare.clone()).await;
            ready.expect("ready");
            let (started, events) = run(&sessions, &first, roomy()).await;
            started.expect("the run starts");
            let errors = events.errors.lock_ignore_poison().clone();
            assert!(errors.is_empty(), "{what}: {errors:?}");
            for (link, target) in LINKS {
                let stored = std::fs::read_link(dir.join("R").join(link)).ok();
                assert_eq!(stored.as_deref(), Some(Path::new(target)), "{what}: {link}");
            }

            let (second, ready) = opened(&sessions, at("L"), at("R"), mode, compare).await;
            ready.expect("ready");
            let rows = sessions.rows(&second, 0, 100).expect("rows").rows;
            let verdicts: Vec<_> = rows.iter().map(|row| (row.name.clone(), row.verdict)).collect();
            assert!(
                verdicts
                    .iter()
                    .filter(|(name, _)| name.starts_with("to-"))
                    .all(|(_, verdict)| *verdict == Verdict::Equal),
                "{what}: {verdicts:?}"
            );
            let (again, _) = run(&sessions, &second, roomy()).await;
            assert!(matches!(again, Err(SyncError::NothingToDo)), "{what}: {verdicts:?}");

            crate::volume_registry::get_volume_manager().unregister(&id);
        }
    }
}

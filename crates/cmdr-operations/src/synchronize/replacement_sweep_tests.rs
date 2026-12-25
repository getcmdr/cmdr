//! What the next launch, and a drive that comes back, do with a type replacement that was cut off
//! (#2350) when the world moved on meanwhile: somebody finished the folder, the drive isn't there
//! yet, or another one is in its place. ❗ The sweep may only take apart a folder that isn't
//! complete, and says where everything is.

use std::sync::Arc;

use cmdr_fs::app_path::PathArithmetic;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, wait_until_async};
use cmdr_fs::volume::Volume;

use super::replacement_test_support::{PLACE, Shape, Swap, WORLDS, World};
use super::test_support::{WAIT, in_memory};
use crate::in_flight_temps::{ItemKind, Ledger};
use crate::testing::TestOperations;
use crate::transfer::volume::displace_destination_as;
use crate::types::KeptLeftover;

/// The run dies while the replacement's last file is on its way, its records on the disk in `data_dir`.
async fn cut_off(swap: &mut Swap, data_dir: &TestDir) {
    let ledger = swap.rig.engine.stores().ledger().clone();
    let _ = ledger.launch_in(data_dir, &swap.rig.engine).wait();
    let held = swap.hold_the_last_file();
    let _ = swap.rig.start(swap.steps.clone()).await;
    held.reached().await;
    ledger.die();
}

/// The next launch, with `volumes` there, and its ledger, once the launch sweep is done.
fn launch(volumes: &[(&str, &Arc<dyn Volume>)], data_dir: &TestDir) -> (TestOperations, Ledger) {
    let next = TestOperations::new();
    for (id, volume) in volumes {
        next.volumes().register(id, Arc::clone(volume));
    }
    let ledger = Ledger::for_test();
    let _ = ledger.launch_in(data_dir, &next).wait();
    (next, ledger)
}

fn notices(engine: &TestOperations) -> Vec<KeptLeftover> {
    let notices = engine.events().leftovers_kept.lock_ignore_poison().clone();
    notices.into_iter().map(|notice| notice.kept).collect()
}

fn original_kept() -> KeptLeftover {
    KeptLeftover::OriginalKept {
        name: PLACE.into(),
        kept_name: "photos (recovered)".into(),
    }
}

/// Before the next launch somebody copied the rest into the folder: the person by hand, another
/// computer, or a later run. It's complete, so it keeps its name, and the file it replaced is kept
/// beside it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_finished_since_the_quit_stays() {
    for world in WORLDS {
        let what = format!("{world:?}");
        let mut swap = Swap::new(world, Shape::FolderForAFile).await;
        let data_dir = TestDir::new("synchronize_sweep_finished_since");
        cut_off(&mut swap, &data_dir).await;
        swap.rig.file(swap.to, "photos/deep/b.jpg", b"new b").await;
        // The Finder leaves its own file wherever somebody looks.
        swap.rig.file(swap.to, "photos/.DS_Store", b"0123456789").await;

        let (next, _) = launch(
            &[(swap.rig.left_id, &swap.rig.left), (swap.rig.right_id, &swap.rig.right)],
            &data_dir,
        );

        swap.assert_new_is_there(&what).await;
        assert_eq!(swap.names().await, [PLACE, "photos (recovered)"], "{what}");
        swap.assert_reads("photos (recovered)", b"the old file", &what).await;
        assert_eq!(notices(&next), [original_kept()], "{what}");
    }
}

/// A folder that only looks bigger, by what the Finder leaves in it, is still the unfinished one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_the_finder_leaves_in_an_unfinished_folder_never_completes_it() {
    let mut swap = Swap::new(World::Server, Shape::FolderForAFile).await;
    let data_dir = TestDir::new("synchronize_sweep_finder_file");
    cut_off(&mut swap, &data_dir).await;
    swap.rig.file(swap.to, "photos/.DS_Store", b"0123456789").await;

    launch(
        &[(swap.rig.left_id, &swap.rig.left), (swap.rig.right_id, &swap.rig.right)],
        &data_dir,
    );

    swap.assert_put_back("the Finder's file").await;
}

/// A quit while the old folder is on its way out leaves some of it: the launch says where.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_quit_left_of_an_old_folder_is_named() {
    let mut swap = Swap::new(World::Server, Shape::FileForAFolder).await;
    let data_dir = TestDir::new("synchronize_sweep_named");
    let ledger = swap.rig.engine.stores().ledger().clone();
    let _ = ledger.launch_in(&data_dir, &swap.rig.engine).wait();
    let held = swap.stage(swap.to, |staged, _| staged.holding_delete_of("two.jpg"));
    let _ = swap.rig.start(swap.steps.clone()).await;
    held.reached().await;
    ledger.die();

    let (next, _) = launch(
        &[(swap.rig.left_id, &swap.rig.left), (swap.rig.right_id, &swap.rig.right)],
        &data_dir,
    );

    swap.assert_new_is_there("the clean-up").await;
    assert_eq!(notices(&next), [original_kept()]);
}

/// The drive isn't there at launch, or another one answers to its ID (a drive with no ID of its own
/// goes by where it's mounted). Nothing is settled, and nothing forgotten, until it's back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_drive_that_is_not_there_yet_keeps_its_records() {
    for shape in [Shape::FolderForAFile, Shape::FileForAFolder] {
        for another_drive in [false, true] {
            let what = format!("{shape:?}, another drive: {another_drive}");
            let mut swap = Swap::new(World::Server, shape).await;
            let data_dir = TestDir::new("synchronize_sweep_away");
            cut_off(&mut swap, &data_dir).await;
            let before = swap.names().await;

            let other: Arc<dyn Volume> = Arc::new(in_memory("Another"));
            let there: &[(&str, &Arc<dyn Volume>)] = if another_drive {
                &[(swap.rig.right_id, &other)]
            } else {
                &[]
            };
            let (next, ledger) = launch(there, &data_dir);
            assert_eq!(swap.names().await, before, "{what}");
            next.volumes().register(swap.rig.right_id, Arc::clone(&swap.rig.right));
            next.volumes().reconnected(swap.rig.right_id);
            wait_until_async(WAIT, "the drive's records to settle", || ledger.live_paths().is_empty()).await;

            swap.assert_put_back(&what).await;
        }
    }
}

/// An external drive comes back at another place (`/Volumes/Backup 1`), where the record's paths
/// lead nowhere. The records wait for it to be back at its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_drive_that_comes_back_elsewhere_keeps_its_records() {
    let mount = TestDir::new("synchronize_sweep_elsewhere");
    let (backup, elsewhere) = (mount.join("Backup"), mount.join("Backup 1"));
    std::fs::create_dir(&backup).expect("a mount");
    std::fs::write(backup.join(PLACE), b"the old file").expect("the old file");
    let drive = |at: &std::path::Path| -> Arc<dyn Volume> {
        Arc::new(cmdr_local::LocalVolume::local_folder(
            "Backup",
            at.to_str().expect("utf-8"),
            cmdr_fs::volume::host::VolumeHost::detached(),
        ))
    };
    let data_dir = TestDir::new("synchronize_sweep_elsewhere_data");
    let ledger = Ledger::recording_in(&data_dir);
    let engine = TestOperations::new();
    let state = engine
        .new_operation_state(std::time::Duration::ZERO)
        .with_journal_volumes("backup".into(), "backup".into())
        .with_in_flight_ledger(ledger.clone());
    let place = crate::testing::app_path_of(&backup.join(PLACE));
    let kind = |destination| ItemKind::HeldForFolder {
        destination,
        expected_size: 10,
    };
    let aside = displace_destination_as(&Arc::new(state), &drive(&backup), &place, false, kind).await;
    let aside = aside.expect("set aside").expect("it was there").aside_app().to_owned();
    std::fs::create_dir(backup.join(PLACE)).expect("the folder on its way");
    ledger.die();
    std::fs::rename(&backup, &elsewhere).expect("mounted elsewhere");

    let (_, ledger) = launch(&[("backup", &drive(&elsewhere))], &data_dir);
    assert_eq!(ledger.live_paths().len(), 1, "the record waits");
    ledger.die();
    std::fs::rename(&elsewhere, &backup).expect("back at its own place");
    launch(&[("backup", &drive(&backup))], &data_dir);

    let name = aside.file_name().expect("a name").shown().into_owned();
    assert!(!backup.join(name).exists(), "nothing keeps its scratch name");
    assert_eq!(
        std::fs::read(backup.join(PLACE)).expect("the old file"),
        b"the old file"
    );
}

/// Two runs left a record for one place: a file set aside for a folder, and that folder's part set
/// aside for a file later. Both come out under names a person can read, whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_records_for_one_place_lose_nothing() {
    for world in WORLDS {
        let what = format!("{world:?}");
        let swap = Swap::new(world, Shape::FolderForAFile).await;
        let data_dir = TestDir::new("synchronize_sweep_two");
        let ledger = Ledger::recording_in(&data_dir);
        let engine = TestOperations::new();
        let volume = swap.rig.volume(swap.to);
        let place = swap.rig.path(swap.to, PLACE);
        let id = match world {
            World::Local => swap.rig.left_id,
            _ => swap.rig.right_id,
        };
        let state = engine
            .new_operation_state(std::time::Duration::ZERO)
            .with_journal_volumes(id.into(), id.into())
            .with_in_flight_ledger(ledger.clone());
        let state = Arc::new(state);
        let held = |destination| ItemKind::HeldForFolder {
            destination,
            expected_size: 10,
        };
        let first = displace_destination_as(&state, volume, &place, false, held).await;
        let _first = first.expect("set aside").expect("it was there");
        swap.rig.file(swap.to, PLACE, b"a later file").await;
        let aside = |destination| ItemKind::VolumeAside { destination };
        let second = displace_destination_as(&state, volume, &place, false, aside).await;
        let _second = second.expect("set aside").expect("it was there");
        ledger.die();

        launch(
            &[(swap.rig.left_id, &swap.rig.left), (swap.rig.right_id, &swap.rig.right)],
            &data_dir,
        );

        assert_eq!(swap.names().await, [PLACE, "photos (recovered)"], "{what}");
        let mut both = Vec::new();
        for name in [PLACE, "photos (recovered)"] {
            both.push(swap.rig.read(swap.to, name).await.expect("a file"));
        }
        both.sort();
        assert_eq!(both, [&b"a later file"[..], b"the old file"], "{what}");
    }
}

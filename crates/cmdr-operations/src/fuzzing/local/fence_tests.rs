//! The fence holds: a program's links, operands, and writes can't leave its
//! scratch folder, and each guard stops one that would.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use cmdr_fs::testing::{TestDir, skip_without_symlinks, symlink};
use cmdr_fs::volume::Volume;
use cmdr_fs::volume::host::VolumeHost;

use super::super::fenced_volume::FencedVolume;
use super::super::program::{MAX_INPUT_LEN, Program};
use super::super::run::run_program;
use super::super::world::Disk;
use super::*;
use crate::fuzzing::world::SplitMix;

/// What `act` panics with, or `None` when it returns.
fn panic_of(act: impl FnOnce()) -> Option<String> {
    let payload = catch_unwind(AssertUnwindSafe(act)).err()?;
    Some(payload.downcast_ref::<String>().cloned().unwrap_or_default())
}

fn assert_out_of_bounds(message: Option<String>) {
    let message = message.expect("a guard should have stopped this");
    assert!(message.starts_with(OUT_OF_BOUNDS), "{message}");
}

/// Two folders side by side: the scratch folder, and somebody's own.
fn scratch_beside_a_neighbor() -> (TestDir, PathBuf, PathBuf) {
    let outer = TestDir::new("fence");
    let (scratch, neighbor) = (outer.join("scratch"), outer.join("neighbor"));
    fs::create_dir(&scratch).unwrap();
    fs::create_dir(&neighbor).unwrap();
    (outer, scratch, neighbor)
}

fn fence(root: &Path) -> Fence {
    Fence::around(root, Arc::new(Moments::default()))
}

/// Random programs, links and all, end with everything beside their scratch
/// folder as it was: `run_program` checks that, and that no write was
/// announced outside, on every step. A finding about the engine isn't this
/// test's to report, so only a breach fails it.
fn assert_random_programs_stay_inside(seed: u64) {
    let mut rng = SplitMix::new(seed);
    for _ in 0..3 {
        let bytes: Vec<u8> = (0..MAX_INPUT_LEN).map(|_| rng.byte()).collect();
        let mut program = Program::decode(&bytes);
        program.world.links = true;
        if let Some(message) = panic_of(|| drop(run_program(&program))) {
            assert!(!message.starts_with(OUT_OF_BOUNDS), "{program:?}{message}");
        }
    }
}

// Four tests, so a busy machine finishes each inside nextest's cap.
#[test]
fn random_programs_never_leave_their_scratch_folder_1() {
    assert_random_programs_stay_inside(881);
}

#[test]
fn random_programs_never_leave_their_scratch_folder_2() {
    assert_random_programs_stay_inside(882);
}

#[test]
fn random_programs_never_leave_their_scratch_folder_3() {
    assert_random_programs_stay_inside(883);
}

#[test]
fn random_programs_never_leave_their_scratch_folder_4() {
    assert_random_programs_stay_inside(884);
}

#[test]
fn a_write_outside_is_stopped_before_it_runs() {
    let (_outer, scratch, neighbor) = scratch_beside_a_neighbor();
    let fence = fence(&scratch);
    fence.announce(&scratch.join("new.txt"));
    fence.assert_unbroken();
    for outside in [
        neighbor.join("theirs.txt"),
        scratch.clone(),
        scratch.join("..").join("neighbor").join("theirs.txt"),
        scratch.with_file_name("scratch and more"),
    ] {
        assert_out_of_bounds(panic_of(|| fence.announce(&outside)));
        assert_out_of_bounds(panic_of(|| fence.assert_unbroken()));
    }
}

/// The text of a path says inside, and a link on the way to it leads out.
#[test]
fn a_write_through_a_link_that_leads_out_is_stopped() {
    if skip_without_symlinks() {
        return;
    }
    let (_outer, scratch, neighbor) = scratch_beside_a_neighbor();
    symlink(&neighbor, scratch.join("way out")).unwrap();
    let fence = fence(&scratch);
    assert_out_of_bounds(panic_of(|| fence.announce(&scratch.join("way out").join("theirs.txt"))));
    // Not there yet, so the nearest folder that is decides.
    let deeper = scratch.join("way out").join("new").join("theirs.txt");
    assert_out_of_bounds(panic_of(|| fence.announce(&deeper)));
    // The link itself sits inside: replacing it touches nothing outside.
    assert!(fence.holds(&scratch.join("way out")));
}

#[test]
fn an_operand_outside_stops_the_step() {
    let (_outer, scratch, neighbor) = scratch_beside_a_neighbor();
    let fence = fence(&scratch);
    fence.assert_holds(&scratch);
    fence.assert_holds(&scratch.join("left"));
    assert_out_of_bounds(panic_of(|| fence.assert_holds(&neighbor)));
}

/// What an undo acts through: a call with a path outside panics before it runs,
/// a removal too. On Windows the volume itself would have gone there.
#[test]
fn a_call_on_the_volume_with_a_path_outside_is_stopped_before_it_runs() {
    let (_outer, scratch, neighbor) = scratch_beside_a_neighbor();
    let (theirs, ours) = (neighbor.join("theirs.txt"), scratch.join("ours.txt"));
    std::fs::write(&theirs, "theirs").unwrap();
    std::fs::write(&ours, "ours").unwrap();
    let at = |path: &Path| crate::testing::app_path_of(path);
    let (theirs_at, ours_at, taken_at) = (at(&theirs), at(&ours), at(&scratch.join("taken.txt")));
    let calls: [&dyn Fn(&FencedVolume); 5] = [
        &|volume| drop(volume.delete(&theirs_at)),
        &|volume| drop(volume.delete_files(std::slice::from_ref(&theirs_at))),
        &|volume| drop(volume.rename(&theirs_at, &taken_at, true)),
        &|volume| drop(volume.rename(&ours_at, &theirs_at, true)),
        &|volume| drop(volume.delete(&at(&scratch))),
    ];
    for call in calls {
        let fence = Arc::new(fence(&scratch));
        let volume = FencedVolume::around(Arc::clone(&fence), VolumeHost::builder().build());
        drop(volume.exists(&ours_at));
        fence.assert_unbroken();
        assert_out_of_bounds(panic_of(|| call(&volume)));
        assert_out_of_bounds(panic_of(|| fence.assert_unbroken()));
    }
    assert_eq!(fs::read_to_string(&theirs).unwrap(), "theirs");
}

/// Each way a neighbor can be touched, the unannounced removal included.
#[test]
fn a_neighbor_that_went_changed_or_came_stops_the_program() {
    let world = Program::decode(&[]).world;
    let touches: [fn(&Path); 4] = [
        |outer| fs::remove_file(outer.join("notes.txt")).unwrap(),
        |outer| std::fs::write(outer.join("left").join("notes.txt"), "another").unwrap(),
        |outer| fs::create_dir(outer.join("right").join("new")).unwrap(),
        |outer| cmdr_fs::dir_read::remove_dir_all(outer.join("left").join("album")).unwrap(),
    ];
    for touch in touches {
        let disk = Disk::build(&world);
        disk.assert_neighbors_untouched();
        touch(disk.root().parent().unwrap());
        assert_out_of_bounds(panic_of(|| disk.assert_neighbors_untouched()));
    }
}

/// Wherever a step carries it, a link that leads out stops the program before
/// the next step.
#[test]
fn a_link_that_could_lead_out_stops_the_program() {
    if skip_without_symlinks() {
        return;
    }
    let (_outer, scratch, neighbor) = scratch_beside_a_neighbor();
    let deep = scratch.join("left").join("album");
    fs::create_dir_all(&deep).unwrap();
    symlink("./././again", deep.join("fine")).unwrap();
    symlink(".", deep.join("fine too")).unwrap();
    assert_links_stay_inside(&scratch);
    // The middle one stays inside from here, and leads out once it's carried up.
    for target in [neighbor.as_path(), Path::new("../album"), Path::new("a/../../b")] {
        let (_outer, scratch, _) = scratch_beside_a_neighbor();
        let deep = scratch.join("left").join("album");
        fs::create_dir_all(&deep).unwrap();
        symlink(target, deep.join("leads out")).unwrap();
        assert_out_of_bounds(panic_of(|| assert_links_stay_inside(&scratch)));
    }
}

//! A local copy or move on Windows carries a link as the same kind of link (#1376): a junction
//! stays a junction, and a symlink keeps its file or folder kind even when its target doesn't
//! resolve beside the new name. A move's source sweep then removes a folder link it carried as
//! the link, keeping its target's contents (#1394).
//!
//! `cmdr_local::LocalLink` reads both ends, so "the same link" means the same kind and the
//! same stored target (a junction's reparse data byte for byte). A junction needs no
//! privilege, so its cells always run; a symlink cell skips without Developer Mode or an
//! elevated shell. A hosted runner has one drive, so the move cells drive the staging engine
//! (`move_with_staging`), the one a move between two drives takes.

use std::fs;
use std::path::{Path, PathBuf};

use cmdr_local::LocalLink;

use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::transfer::copy::copy_files_with_progress_inner;
use crate::transfer::move_op::test_support::{run_cross_fs_move, run_cross_fs_move_on};
use crate::types::{ConflictResolution, WriteOperationConfig};

fn junction(target: &Path, link: &Path) {
    let made = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .is_ok_and(|out| out.status.success());
    assert!(made, "mklink /J {}", link.display());
}

/// `outside/photos/a.txt`, outside the selection, and `src/work/` holding a junction `j` to
/// `outside/photos`; with `with_symlinks`, also a folder symlink `d` (relative, to the same
/// folder), a file symlink `f` (relative, to its file), and a folder symlink `gone` whose
/// target doesn't exist, so only its own kind says it's a folder link.
struct Fixture {
    _dir: tempfile::TempDir,
    outside: PathBuf,
    work: PathBuf,
    dst: PathBuf,
}

impl Fixture {
    fn new(with_symlinks: bool) -> Self {
        let dir = tempfile::tempdir().expect("a temp folder");
        let outside = dir.path().join("outside").join("photos");
        let work = dir.path().join("src").join("work");
        let dst = dir.path().join("dst");
        fs::create_dir_all(&outside).expect("create outside");
        fs::create_dir_all(&work).expect("create work");
        fs::create_dir_all(&dst).expect("create dst");
        fs::write(outside.join("a.txt"), b"OUTSIDE THE SELECTION").expect("write");
        junction(&outside, &work.join("j"));
        if with_symlinks {
            std::os::windows::fs::symlink_dir(r"..\..\outside\photos", work.join("d")).expect("folder symlink");
            std::os::windows::fs::symlink_file(r"..\..\outside\photos\a.txt", work.join("f")).expect("file symlink");
            std::os::windows::fs::symlink_dir("missing", work.join("gone")).expect("dangling folder symlink");
        }
        Self {
            _dir: dir,
            outside,
            work,
            dst,
        }
    }

    fn names(&self, with_symlinks: bool) -> Vec<&'static str> {
        if with_symlinks {
            vec!["j", "d", "f", "gone"]
        } else {
            vec!["j"]
        }
    }

    fn links_now(&self, under: &Path, names: &[&str]) -> Vec<LocalLink> {
        names
            .iter()
            .map(|name| LocalLink::read(&under.join(name)).unwrap_or_else(|e| panic!("{name} is a link: {e}")))
            .collect()
    }

    fn assert_outside_untouched(&self) {
        assert_eq!(
            fs::read(self.outside.join("a.txt")).expect("the link's target keeps its file"),
            b"OUTSIDE THE SELECTION"
        );
    }
}

fn copies_its_links(with_symlinks: bool) {
    let engine = TestOperations::new();
    let fx = Fixture::new(with_symlinks);
    let names = fx.names(with_symlinks);
    let before = fx.links_now(&fx.work, &names);

    let result = copy_files_with_progress_inner(
        &CollectorEventSink::new(),
        "op-windows-link-copy",
        &std::sync::Arc::new(engine.new_operation_state(std::time::Duration::ZERO)),
        std::slice::from_ref(&fx.work),
        &fx.dst,
        &WriteOperationConfig::default(),
    );

    assert!(result.is_ok(), "the copy lands its links: {result:?}");
    assert_eq!(
        fx.links_now(&fx.dst.join("work"), &names),
        before,
        "each link lands as the same kind of link"
    );
    assert_eq!(fx.links_now(&fx.work, &names), before, "the source keeps its links");
    assert_eq!(
        fs::read(fx.dst.join("work").join("j").join("a.txt")).expect("the copied junction opens its target"),
        b"OUTSIDE THE SELECTION"
    );
    fx.assert_outside_untouched();
}

fn moves_and_sweeps_its_links(with_symlinks: bool) {
    let engine = TestOperations::new();
    let fx = Fixture::new(with_symlinks);
    let names = fx.names(with_symlinks);
    let before = fx.links_now(&fx.work, &names);

    let result = run_cross_fs_move(
        &engine,
        std::slice::from_ref(&fx.work),
        &fx.dst,
        ConflictResolution::Stop,
        "op-windows-link-move",
    );

    assert!(
        result.is_ok(),
        "the move lands and sweeps its links: {:?}",
        result.err()
    );
    assert_eq!(
        fx.links_now(&fx.dst.join("work"), &names),
        before,
        "each link lands as the same kind of link"
    );
    assert!(
        !fx.work.exists() && fs::symlink_metadata(&fx.work).is_err(),
        "the sweep removed every link it carried, and then their folder"
    );
    fx.assert_outside_untouched();
}

#[test]
fn a_copied_folder_keeps_its_junction_a_junction() {
    copies_its_links(false);
}

#[test]
fn a_copied_folder_keeps_each_symlink_and_its_kind() {
    if cmdr_fs::testing::skip_without_symlinks() {
        return;
    }
    copies_its_links(true);
}

#[test]
fn a_folder_moved_across_drives_carries_its_junction_and_sweeps_it_as_the_link() {
    moves_and_sweeps_its_links(false);
}

#[test]
fn a_folder_moved_across_drives_carries_its_symlinks_and_sweeps_them_as_links() {
    if cmdr_fs::testing::skip_without_symlinks() {
        return;
    }
    moves_and_sweeps_its_links(true);
}

/// A drive that can't hold links (FAT, exFAT) has no junctions either: one is left out like any
/// link, ❌ never copied as the folder it leads to, and a move leaves it, and that folder, alone
/// (#1843).
#[test]
fn a_junction_is_left_out_on_a_drive_that_holds_no_links() {
    for moving in [false, true] {
        let engine = TestOperations::new();
        let fixture = Fixture::new(false);
        fs::write(fixture.work.join("keep.txt"), b"kept").expect("write");
        let before = fixture.links_now(&fixture.work, &["j"]);
        let state = std::sync::Arc::new(engine.new_operation_state(std::time::Duration::ZERO));
        state
            .scope()
            .refuse_links(|| std::io::Error::from(std::io::ErrorKind::Unsupported));
        let sources = [fixture.work.clone()];

        if moving {
            run_cross_fs_move_on(&state, &sources, &fixture.dst, ConflictResolution::Stop, "op").expect("it moves");
        } else {
            copy_files_with_progress_inner(
                &CollectorEventSink::new(),
                "op",
                &state,
                &sources,
                &fixture.dst,
                &WriteOperationConfig::default(),
            )
            .expect("it copies");
        }

        let landed = fixture.dst.join("work");
        assert_eq!(
            fs::read(landed.join("keep.txt")).expect("the file"),
            b"kept",
            "moving {moving}"
        );
        assert!(fs::symlink_metadata(landed.join("j")).is_err(), "moving {moving}");
        assert_eq!(fixture.links_now(&fixture.work, &["j"]), before, "moving {moving}");
        assert!(fixture.outside.join("a.txt").exists(), "what it leads to stays");
        assert_eq!(fixture.work.join("keep.txt").exists(), !moving);
    }
}

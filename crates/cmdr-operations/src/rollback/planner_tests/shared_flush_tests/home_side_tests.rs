//! ❗ What may happen to the files at home while their moved copies wait. A flush speaks for what
//! landed, so a moved copy stays when something else is at home by then, and when the drive refused
//! that file's bytes, whoever heard of it.

use super::*;

/// Somebody saves over one file at home, puts another link in the link's place, and a folder where
/// a third file was. A pause inside the next file's bytes can hold the group for days, so there's
/// time for that.
fn meddle_at_home(home: &InMemoryVolume) {
    home.replace_file_from_outside(&at("/home/f0001.jpg"), b"photo f0001.jpG".to_vec(), MT + 60);
    remove_from(home, "/home/link");
    home.plant_symlink(Path::new("/home/link"), Path::new("/mine"));
    remove_from(home, "/home/f0003.jpg");
    let folder = at("/home/f0003.jpg");
    let made = home.create_directory(&folder).now_or_never().expect("no wait");
    made.expect("a folder");
}

fn met_by_the_meddler() -> BTreeSet<String> {
    BTreeSet::from([name(1), name(3), LINK.to_owned()])
}

/// ❗ What's at home when the flush comes isn't what came home: the moved copy is the only place the
/// person's file still is, so it stays, for later undos too. The others go.
#[tokio::test(start_paused = true)]
async fn a_file_at_home_that_changed_while_its_copy_waited_keeps_both() {
    let moved = Moved::files_and_a_link(5).await;
    let disk = Arc::clone(&moved.home.disk);
    moved.home.hook("flush", move |_, nth| {
        if nth == 1 {
            meddle_at_home(&disk);
        }
        Then::Runs
    });
    let report = moved.rig.rollback("op").await;
    assert_eq!(reasons(&report), [(SkipReason::BothKept, 3)], "{report:?}");
    assert_eq!(moved.moved(), met_by_the_meddler());
    moved.assert_whole(&moved.there, "/moved").await;

    // Not even once the two hold the same bytes: nothing says those are on the drive.
    let same = text_of(&name(1));
    let home = &moved.home.disk;
    home.replace_file_from_outside(&at("/home/f0001.jpg"), same, MT + 60);
    let moved = moved.relaunched();
    let report = moved.rig.rollback_as("op", "inv-2").await;
    assert_eq!(report.skipped, 3, "{report:?}");
    assert_eq!(moved.moved(), met_by_the_meddler());
}

/// ❗ The same after the flush, while the moved copies go one by one.
#[tokio::test(start_paused = true)]
async fn a_file_at_home_that_changed_between_two_removals_keeps_both() {
    let moved = Moved::files_and_a_link(5).await;
    let disk = Arc::clone(&moved.home.disk);
    // The link goes first, then the last file.
    moved.there.hook("delete", move |_, nth| {
        if nth == 2 {
            meddle_at_home(&disk);
        }
        Then::Runs
    });
    let report = moved.rig.rollback("op").await;
    assert_eq!(reasons(&report), [(SkipReason::BothKept, 2)], "{report:?}");
    assert_eq!(moved.moved(), BTreeSet::from([name(1), name(3)]));
    moved.assert_whole(&moved.there, "/moved").await;
}

/// ❗ The drive refused the bytes of one file, and another operation on that drive flushed before the
/// group did, so it heard of it and the group's own flush says that all is well. That file's moved
/// copy stays all the same, for later undos too.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_write_another_operation_heard_of_keeps_both() {
    let moved = Moved::files(5).await;
    let dir = cmdr_fs::testing::TestDir::new("a_lost_write_somebody_else_heard_of");
    let host = crate::host::testing::pane_order_host();
    let home = cmdr_local::LocalPosixVolume::local_folder("Home", dir.to_path_buf(), host);
    let home = Arc::new(home.with_barrier_interval(Duration::MAX));
    home.barriers().script_syncs(|path| {
        // Its name on the way starts with the one it gets.
        let name_there = path.file_name().expect("a name").to_string_lossy();
        (name_there.starts_with("f0003.jpg")).then(|| std::io::Error::from_raw_os_error(libc::EIO))
    });
    moved.rig.vm.register("home", Arc::clone(&home) as Arc<dyn Volume>);
    let heard = Arc::new(Mutex::new(Vec::new()));
    let (other, heard_by_other) = (Arc::clone(&home), Arc::clone(&heard));
    moved.there.hook("read", move |_, nth| {
        // The undo goes from the last file to the first, so the lost one is home by the third.
        if nth == 3 {
            heard_by_other
                .lock_ignore_poison()
                .push(other.barriers().flush().is_err());
        }
        Then::Runs
    });
    let report = moved.rig.rollback("op").await;
    assert_eq!(*heard.lock_ignore_poison(), [true], "the other one took the answer");
    assert_eq!(reasons(&report), [(SkipReason::BothKept, 1)], "{report:?}");
    assert_eq!(moved.moved(), BTreeSet::from([name(3)]));

    let moved = moved.relaunched();
    let report = moved.rig.rollback_as("op", "inv-2").await;
    assert_eq!(reasons(&report), [(SkipReason::BothKept, 1)], "{report:?}");
    assert_eq!(moved.moved(), BTreeSet::from([name(3)]));
}

/// A disk at home whose flushes say that all is well, whatever it lost.
#[cfg(unix)]
struct SaysAllIsWell {
    inner: Arc<cmdr_local::LocalPosixVolume>,
}

#[cfg(unix)]
crate::forward_volume_methods!(impl Volume for SaysAllIsWell, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn flush_writes(&self) -> Reply<'_, ()> {
        Box::pin(async { Ok(()) })
    }
});

/// ❗ The same for a file that was in use until the last tries, which have flushes of their own.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_write_in_the_last_try_keeps_both() {
    let moved = Moved::files(2).await;
    let dir = cmdr_fs::testing::TestDir::new("a_lost_write_in_the_last_try");
    let host = crate::host::testing::pane_order_host();
    let disk = cmdr_local::LocalPosixVolume::local_folder("Home", dir.to_path_buf(), host);
    disk.barriers()
        .script_syncs(|_| Some(std::io::Error::from_raw_os_error(libc::EIO)));
    let home = SaysAllIsWell { inner: Arc::new(disk) };
    moved.rig.vm.register("home", Arc::new(home) as Arc<dyn Volume>);
    let held = std::sync::atomic::AtomicUsize::new(0);
    moved.there.hook("read", move |path, _| {
        // Four tries on the spot, then the last one.
        let tries = || held.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if path == "/moved/f0001.jpg" && tries() < 4 {
            return Then::Refuses(busy_error());
        }
        Then::Runs
    });
    let report = moved.rig.rollback("op").await;
    assert_eq!(moved.there.count("read"), 6, "the last try read it: {report:?}");
    assert_eq!(reasons(&report), [(SkipReason::BothKept, 2)], "{report:?}");
    assert_eq!(moved.moved(), moved.names);
}

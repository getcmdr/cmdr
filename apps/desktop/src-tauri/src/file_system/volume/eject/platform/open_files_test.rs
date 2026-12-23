use super::*;
use crate::test_support::TestDir;
use std::process::{Child, Command, Stdio};

/// A `sleep` set up by `prepare`, killed when dropped.
struct Sleeper(Child);

impl Sleeper {
    fn start(prepare: impl FnOnce(&mut Command)) -> Self {
        let mut command = Command::new("sleep");
        command.arg("60");
        prepare(&mut command);
        Self(command.spawn().expect("`sleep` runs everywhere"))
    }
}

impl Drop for Sleeper {
    fn drop(&mut self) {
        // One that already exited has nothing left to stop.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn share(label: &str) -> (TestDir, PathBuf) {
    let dir = TestDir::new(label);
    // As the kernel spells it, which is what the links say.
    let root = fs::canonicalize(&*dir).unwrap().join("share");
    fs::create_dir(&root).unwrap();
    (dir, root)
}

#[test]
fn a_process_with_a_file_open_there_is_found_and_named() {
    let (_dir, root) = share("open-files-fd");
    let file = fs::File::create(root.join("held.txt")).unwrap();
    // The test's own handle goes with the closure's.
    let holding = Sleeper::start(|command| {
        command.stdin(Stdio::from(file));
    });

    assert_eq!(pids_under(&root), Some(vec![holding.0.id()]));
    let named = holder(holding.0.id()).expect("it's running");
    assert_eq!(named.kind, HolderKind::Unclassified);
    assert!(!named.name.is_empty());
}

/// The walk reaches a refusal's words only through the holder scan's own seam
/// (`holders/platform/linux.rs`), which answered "couldn't tell" for every drive before.
#[tokio::test]
async fn a_refused_unmount_names_who_holds_the_mount() {
    use super::super::super::super::holders::{HolderScan, scan};

    let (_dir, root) = share("open-files-scan");
    let working = Sleeper::start(|command| {
        command.current_dir(&root);
    });
    let HolderScan::Complete { named } = scan(vec![root], std::time::Duration::from_secs(5)).await else {
        panic!("the walk found somebody, so it knows");
    };
    let pids: Vec<u32> = named.iter().map(|holder| holder.pid).collect();
    assert_eq!(pids, [working.0.id()]);
}

#[test]
fn a_process_working_there_is_found() {
    let (_dir, root) = share("open-files-cwd");
    fs::create_dir(root.join("inside")).unwrap();
    let working = Sleeper::start(|command| {
        command.current_dir(root.join("inside"));
    });
    assert_eq!(pids_under(&root), Some(vec![working.0.id()]));
}

/// `public` and `public,user=…` are two mounts of one share, one path the start of the other.
#[test]
fn a_sibling_whose_name_starts_the_same_is_not_there() {
    let (_dir, root) = share("open-files-sibling");
    let sibling = root.with_file_name("share,user=test_user_1");
    fs::create_dir(&sibling).unwrap();
    let _working = Sleeper::start(|command| {
        command.current_dir(&sibling);
    });
    assert_eq!(pids_under(&root), Some(Vec::new()));
}

/// Our own copy half-written there has to stop the unmount. A viewer window on a file, or our own
/// folder listing, doesn't: the one lasts as long as its window, the other forever on a dead share,
/// and either would keep the share mounted.
#[test]
fn we_count_for_a_file_we_write_and_not_for_one_we_read() {
    let (_dir, root) = share("open-files-ours");
    fs::write(root.join("viewed.txt"), "text").unwrap();
    let _listing = cmdr_fs::dir_read::read_dir(&root).unwrap();
    let _viewer = fs::File::open(root.join("viewed.txt")).unwrap();
    assert_eq!(pids_using_share(&root), Some(Vec::new()));

    let _writing = fs::File::create(root.join("copy.part")).unwrap();
    assert_eq!(pids_using_share(&root), Some(vec![std::process::id()]));
    assert_eq!(holder(std::process::id()).map(|us| us.kind), Some(HolderKind::Cmdr));
}

/// `umount` refuses a drive for a file we only read, so there the answer has to name us.
#[test]
fn a_drive_is_held_by_a_file_we_read() {
    let (_dir, root) = share("open-files-ours-drive");
    fs::write(root.join("viewed.txt"), "text").unwrap();
    let _viewer = fs::File::open(root.join("viewed.txt")).unwrap();
    assert_eq!(pids_under(&root), Some(vec![std::process::id()]));
}

/// Someone else's file counts whichever way it's open: an unmount cuts a reader off too.
#[test]
fn another_process_reading_there_uses_the_share() {
    let (_dir, root) = share("open-files-reader");
    fs::write(root.join("read.txt"), "text").unwrap();
    let file = fs::File::open(root.join("read.txt")).unwrap();
    let reading = Sleeper::start(|command| {
        command.stdin(Stdio::from(file));
    });
    assert_eq!(pids_using_share(&root), Some(vec![reading.0.id()]));
}

/// A sandbox or a container sees the share under a path of its own, and the kernel spells its open
/// files that way. As `/proc/<pid>/mountinfo` reads for bubblewrap over gvfs 1.54.4 (2026-12-23).
#[test]
fn a_share_is_known_by_the_paths_a_sandbox_gave_it() {
    let share = Path::new("/run/user/1000/gvfs/smb-share:server=testnas.local,share=büro%202024");
    let gvfs = libc::makedev(0, 55);
    let places = |rows: &str| places_of(share, gvfs, &linux_mounts::parse_mountinfo_from_content(rows));

    let all_of_gvfs = "70 60 0:55 / /run/host/gvfs rw,nosuid,nodev - fuse.gvfsd-fuse gvfsd-fuse rw,user_id=1000\n";
    assert_eq!(
        places(all_of_gvfs),
        [Path::new(
            "/run/host/gvfs/smb-share:server=testnas.local,share=büro%202024"
        )]
    );
    let the_share = "70 60 0:55 /smb-share:server=testnas.local,share=büro%202024 /srv/my\\040data rw - fuse.gvfsd-fuse gvfsd-fuse rw\n";
    assert_eq!(places(the_share), [Path::new("/srv/my data")]);
    let a_folder_of_it =
        "70 60 0:55 /smb-share:server=testnas.local,share=büro%202024/docs /docs rw - fuse.gvfsd-fuse gvfsd-fuse rw\n";
    assert_eq!(places(a_folder_of_it), [Path::new("/docs")]);

    let the_same_share_with_an_account = "70 60 0:55 /smb-share:server=testnas.local,share=büro%202024,user=test_user_1 /data rw - fuse.gvfsd-fuse gvfsd-fuse rw\n";
    assert!(places(the_same_share_with_an_account).is_empty());
    let another_filesystem = "70 60 0:56 / /run/host/gvfs rw - tmpfs tmpfs rw\n";
    assert!(places(another_filesystem).is_empty());
}

/// An app that opens an `smb://` address has no file under the FUSE mount, only the socket GVFS
/// handed it.
#[test]
fn a_process_with_a_file_open_through_gvfs_itself_uses_the_share() {
    use std::os::unix::net::UnixStream;

    let (_dir, root) = share("open-files-gvfs-itself");
    let (_daemons, apps) = UnixStream::pair().unwrap();
    let link = fs::read_link(format!("/proc/self/fd/{}", std::os::fd::AsRawFd::as_raw_fd(&apps))).unwrap();
    let inode = gvfs_clients::socket_inode(&link).unwrap();
    let saving = Sleeper::start(|command| {
        command.stdin(Stdio::from(std::os::fd::OwnedFd::from(apps)));
    });

    assert_eq!(pids_using(&root, &HashSet::from([inode])), Some(vec![saving.0.id()]));
    assert_eq!(pids_using(&root, &HashSet::new()), Some(Vec::new()));
}

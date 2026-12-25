use super::*;
use crate::test_support::TestDir;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

/// A process that waits, killed when dropped.
struct Sleeper(Child);

impl Sleeper {
    /// A `sleep` set up by `prepare`.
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
    let HolderScan::Complete { named } = scan(vec![root], Duration::from_secs(5)).await else {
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

/// What GVFS has for one open file: its own end of a socket pair, the end it hands out, and that
/// one's inode.
fn gvfs_file() -> (UnixStream, UnixStream, u32) {
    let (gvfs_end, handed_out) = UnixStream::pair().unwrap();
    let link = fs::read_link(format!("/proc/self/fd/{}", handed_out.as_raw_fd())).unwrap();
    let inode = gvfs_clients::socket_inode(&link).expect("it's a socket");
    (gvfs_end, handed_out, inode)
}

/// A process whose program is called `name`, holding `socket` until it's dropped: a shell that
/// waits to read from it. ❌ Not a renamed `sleep`: where that's one program with many names, as in
/// Ubuntu's Rust coreutils, it refuses to run under a name it doesn't know, whatever `argv[0]` says.
fn running_as(name: &str, dir: &Path, socket: UnixStream) -> Sleeper {
    let program = dir.join(name);
    fs::copy("/bin/sh", &program).unwrap();
    let mut command = Command::new(program);
    command
        .arg0("sh")
        .args(["-c", "read -r _"])
        .stdin(Stdio::from(OwnedFd::from(socket)));
    Sleeper(command.spawn().expect("a copy of the shell runs"))
}

/// Leaves `socket` in a message nobody has read yet, and so in no process's descriptors. The
/// message lasts as long as what this returns.
fn send_away(socket: UnixStream) -> (UnixStream, UnixStream) {
    let (from, to) = UnixStream::pair().unwrap();
    let byte = [0_u8];
    let mut text = libc::iovec {
        iov_base: byte.as_ptr().cast_mut().cast(),
        iov_len: byte.len(),
    };
    let mut control = [0_u64; 8];
    // SAFETY: `msghdr` is plain data, for which all zeroes is a valid value.
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &raw mut text;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    // SAFETY: `control` is aligned for a `cmsghdr` and has room for one with a descriptor in it,
    // and everything `message` points at outlives the call.
    let sent = unsafe {
        let descriptor_len = size_of::<libc::c_int>() as u32;
        message.msg_controllen = libc::CMSG_SPACE(descriptor_len) as _;
        let header = libc::CMSG_FIRSTHDR(&raw const message);
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(descriptor_len) as _;
        libc::CMSG_DATA(header)
            .cast::<libc::c_int>()
            .write_unaligned(socket.as_raw_fd());
        libc::sendmsg(from.as_raw_fd(), &raw const message, 0)
    };
    assert_eq!(sent, 1, "{}", std::io::Error::last_os_error());
    (from, to)
}

/// [`use_through`] a share whose server answers.
fn used_through(root: &Path, sockets: Option<HashSet<u32>>) -> Option<ShareUse> {
    use_through(root, sockets, |_| false)
}

fn nobody() -> Option<ShareUse> {
    Some(ShareUse {
        pids: Vec::new(),
        unseen: Unseen::Nobody,
    })
}

fn somebody_unseen() -> Option<ShareUse> {
    Some(ShareUse {
        pids: Vec::new(),
        unseen: Unseen::Somebody,
    })
}

/// An app that opens an `smb://` address has no file under the FUSE mount, only the socket GVFS
/// handed it.
#[test]
fn a_process_with_a_file_open_through_gvfs_itself_uses_the_share() {
    let (_dir, root) = share("open-files-gvfs-itself");
    let (_gvfs_end, handed_out, inode) = gvfs_file();
    let saving = Sleeper::start(|command| {
        command.stdin(Stdio::from(OwnedFd::from(handed_out)));
    });

    let used = used_through(&root, Some(HashSet::from([inode]))).unwrap();
    assert_eq!(used.pids, [saving.0.id()]);
    assert_eq!(used.unseen, Unseen::Nobody);
    assert_eq!(used_through(&root, Some(HashSet::new())), nobody());
}

/// ❗ An app that hides from `/proc`, or that hasn't picked its socket up yet: the kernel still says
/// the file is open, so somebody is about to lose what they save.
#[test]
fn a_file_gvfs_has_open_for_nobody_in_sight_is_in_use() {
    let (_dir, root) = share("open-files-unseen");
    let (gvfs_end, handed_out, inode) = gvfs_file();
    let _unread = send_away(handed_out);
    assert_eq!(used_through(&root, Some(HashSet::from([inode]))), somebody_unseen());

    drop(gvfs_end);
    assert_eq!(
        used_through(&root, Some(HashSet::from([inode]))),
        nobody(),
        "it's closed"
    );
}

/// ❗ `gvfsd-fuse` opens a file here for each one that's open under the FUSE mount. With nobody seen
/// there, whoever has it open hides, or only has it memory-mapped.
#[test]
fn a_file_the_fuse_mount_has_open_for_nobody_in_sight_is_in_use() {
    let (dir, root) = share("open-files-fuse-unseen");
    let (_gvfs_end, handed_out, inode) = gvfs_file();
    let _fuse_mount = running_as("gvfsd-fuse", &dir, handed_out);
    assert_eq!(used_through(&root, Some(HashSet::from([inode]))), somebody_unseen());
}

/// A server that stopped answering: the app closed its file, and GVFS holds on to it until it gives
/// up. Closing an app helps nobody there, so the refusal has to say to wait. A file open through GVFS
/// itself still has an app behind it, whatever the FUSE mount waits for.
#[test]
fn a_closed_file_the_fuse_mount_cant_let_go_of_is_waited_for() {
    let (dir, root) = share("open-files-letting-go");
    let (_gvfs_end, handed_out, closed) = gvfs_file();
    let _fuse_mount = running_as("gvfsd-fuse", &dir, handed_out);
    let used = use_through(&root, Some(HashSet::from([closed])), |_| true).unwrap();
    assert_eq!(used.unseen, Unseen::LettingGo);
    assert!(used.is_in_use(), "`gio` would refuse too");

    let (_gvfs_end, handed_out, unread) = gvfs_file();
    let _unread = send_away(handed_out);
    let both = HashSet::from([closed, unread]);
    assert_eq!(use_through(&root, Some(both), |_| true), somebody_unseen());
}

/// ❗ A viewer window of ours has the FUSE mount open a file too, for as long as it's up.
#[test]
fn a_file_we_read_explains_one_the_fuse_mount_has_open() {
    let (dir, root) = share("open-files-fuse-ours");
    fs::write(root.join("viewed.txt"), "text").unwrap();
    let _viewer = fs::File::open(root.join("viewed.txt")).unwrap();
    // A folder's listing is no file there.
    let _listing = cmdr_fs::dir_read::read_dir(&root).unwrap();
    let (_gvfs_end, handed_out, for_us) = gvfs_file();
    let _fuse_mount = running_as("gvfsd-fuse", &dir, handed_out);
    assert_eq!(used_through(&root, Some(HashSet::from([for_us]))), nobody());

    let (_gvfs_end, handed_out, for_another) = gvfs_file();
    let _more_of_it = running_as("gvfsd-fuse-2", &dir, handed_out);
    let both = HashSet::from([for_us, for_another]);
    assert_eq!(used_through(&root, Some(both)), somebody_unseen());
}

/// A mounted archive (`gvfsd-archive`) reads its file for as long as it's mounted, and our own GTK
/// may open an address: neither is saving.
#[test]
fn a_file_gvfs_or_we_have_open_through_gvfs_itself_doesnt_count() {
    let (dir, root) = share("open-files-gvfs-parts");
    let (_gvfs_end, handed_out, inode) = gvfs_file();
    let _archive = running_as("gvfsd-archive", &dir, handed_out);
    assert_eq!(used_through(&root, Some(HashSet::from([inode]))), nobody());

    let (_gvfs_end, _ours, inode) = gvfs_file();
    assert_eq!(used_through(&root, Some(HashSet::from([inode]))), nobody());
}

/// ❗ "Nobody" is said to a person as "this computer is using it, wait a minute", so a look that
/// missed somebody, or couldn't tell, mustn't say it.
#[test]
fn nobody_is_only_named_when_nobody_is_there() {
    let nameable = |pids: &[u32], unseen| {
        let pids = pids.to_vec();
        ShareUse { pids, unseen }.nameable()
    };
    assert_eq!(nameable(&[], Unseen::Nobody), Some(Vec::new()));
    assert_eq!(nameable(&[], Unseen::LettingGo), Some(Vec::new()));
    assert_eq!(nameable(&[], Unseen::Somebody), None);
    assert_eq!(nameable(&[], Unseen::CouldntTell), None);
    assert_eq!(nameable(&[4242], Unseen::CouldntTell), Some(vec![4242]));

    let (_dir, root) = share("open-files-not-asked");
    assert_eq!(
        used_through(&root, None).map(|used| used.unseen),
        Some(Unseen::CouldntTell)
    );
}

use super::*;
use crate::test_support::{TestDir, wait_until};
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Child, Command, Stdio};

fn inode_of(socket: &impl AsRawFd) -> u32 {
    let link = fs::read_link(format!("/proc/self/fd/{}", socket.as_raw_fd())).unwrap();
    socket_inode(&link).expect("it's a socket")
}

fn far_ends_here() -> HashSet<u32> {
    far_ends_of_unnamed_pairs(std::process::id()).unwrap()
}

/// What `gvfsd-smb` makes for each file an app opens.
#[test]
fn the_far_end_of_a_socket_pair_is_found_until_its_closed() {
    let (kept, handed_out) = UnixStream::pair().unwrap();
    let far_end = inode_of(&handed_out);
    assert!(far_ends_here().contains(&far_end));

    drop(handed_out);
    assert!(!far_ends_here().contains(&far_end), "the app closed the file");
    drop(kept);
}

/// ❗ What an idle GNOME Files window has: a D-Bus connection to the share's process, for as long as
/// it's up. Counting it would keep the share mounted for good.
#[test]
fn a_connection_to_an_address_is_no_open_file() {
    let dir = TestDir::new("gvfs-clients-named");
    let address = dir.join("socket");
    let listener = UnixListener::bind(&address).unwrap();
    let app = UnixStream::connect(&address).unwrap();
    let (daemon, _) = listener.accept().unwrap();

    let found = far_ends_here();
    // Either way around: the daemon's own connection to the session bus is one from the other side.
    assert!(!found.contains(&inode_of(&app)));
    assert!(!found.contains(&inode_of(&daemon)));
}

#[test]
fn a_socket_that_isnt_a_unix_one_is_no_open_file() {
    let _to_the_server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    assert!(far_ends_of_unnamed_pairs(std::process::id()).is_ok());
}

/// The answer is about the one socket asked for, among however many.
#[test]
fn one_pair_among_hundreds_is_told_apart() {
    let crowd: Vec<_> = (0..200).map(|_| UnixStream::pair().unwrap()).collect();
    let kernel = SocketDiagnostics::open().unwrap();
    for (ours, theirs) in &crowd {
        assert_eq!(kernel.unnamed_peer(inode_of(ours)).unwrap(), Some(inode_of(theirs)));
    }
}

#[test]
fn only_a_sockets_link_has_a_sockets_inode() {
    assert_eq!(socket_inode(Path::new("socket:[4242]")), Some(4242));
    for other in ["pipe:[4242]", "/tmp/socket:[4242]", "anon_inode:[eventfd]", "socket:[]"] {
        assert_eq!(socket_inode(Path::new(other)), None, "{other}");
    }
}

#[test]
fn a_reply_cut_short_or_about_no_socket_names_nobody() {
    let mut reply = vec![0_u8; HEADER_LEN + MESSAGE_LEN];
    reply[4..6].copy_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
    reply.extend(8_u16.to_ne_bytes());
    reply.extend(UNIX_DIAG_PEER.to_ne_bytes());
    reply.extend(4242_u32.to_ne_bytes());
    assert_eq!(unnamed_peer_in(&reply), Some(4242));
    for length in 0..reply.len() {
        assert_eq!(unnamed_peer_in(&reply[..length]), None, "cut at {length}");
    }
    // An attribute with no length would otherwise be read forever.
    let attribute = HEADER_LEN + MESSAGE_LEN;
    reply[attribute..attribute + 2].copy_from_slice(&0_u16.to_ne_bytes());
    assert_eq!(unnamed_peer_in(&reply), None);
}

/// `gio save`, given the start of a file and then nothing more: an app between two writes that
/// never touches the FUSE mount. Killed when dropped.
struct Saving(Child);

impl Saving {
    fn start(url: &str) -> Self {
        use std::io::Write;
        let mut gio = Command::new("gio")
            .args(["save", url])
            .stdin(Stdio::piped())
            .spawn()
            .expect("`gio` is installed");
        gio.stdin.as_mut().unwrap().write_all(b"the start\n").unwrap();
        Self(gio)
    }
}

impl Drop for Saving {
    fn drop(&mut self) {
        // One that already exited has nothing left to stop.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The whole path against a real GVFS (#2345). `CMDR_TEST_GVFS_URL` is the `smb://` address of a
/// writable share that's mounted, and `CMDR_TEST_GVFS_SHARE` its folder under
/// `/run/user/<uid>/gvfs`. Leave a GNOME Files window open on it: that idle window must be neither
/// found nor in the way. ❗ Ends with the share unmounted.
#[test]
#[ignore = "needs a session bus with a GVFS share mounted: run it with --run-ignored=ignored-only and the two variables set"]
fn on_a_real_share_a_saving_app_stops_the_unmount_and_an_idle_one_doesnt() {
    use super::super::super::super::unmount_tool::ToolOutcome;
    use super::super::gvfs_unmount::unmount;
    use super::super::open_files::{holder, pids_using_share};

    let share = std::env::var("CMDR_TEST_GVFS_SHARE").expect("the share's folder");
    let url = std::env::var("CMDR_TEST_GVFS_URL").expect("the share's address");
    let using = || pids_using_share(Path::new(&share)).expect("/proc is readable");
    assert_eq!(using(), [0; 0], "nobody saves yet");

    for _ in 0..20 {
        let saving = Saving::start(&format!("{url}/cmdr-test-saving.txt"));
        wait_until(Duration::from_secs(10), "the saving app to be found", || {
            using() == [saving.0.id()]
        });
        assert_eq!(holder(saving.0.id()).map(|app| app.name).as_deref(), Some("gio"));
        let refused = unmount(&share, false);
        assert!(matches!(refused, ToolOutcome::Exited { .. }), "got {refused:?}");
        assert_eq!(crate::volumes::gvfs_shares::is_mounted(&share), Some(true));

        drop(saving);
        wait_until(Duration::from_secs(10), "the app to be forgotten", || {
            using().is_empty()
        });
    }
    assert_eq!(unmount(&share, false), ToolOutcome::Succeeded);
    assert_eq!(crate::volumes::gvfs_shares::is_mounted(&share), Some(false));
}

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

/// ❗ Whoever holds the far end, or nobody: a process that hides from `/proc` has its file open too.
#[test]
fn a_pair_is_open_until_either_end_closes() {
    let (kept, handed_out) = UnixStream::pair().unwrap();
    let far_end = inode_of(&handed_out);
    assert_eq!(still_open([far_end]), HashSet::from([far_end]));
    drop(kept);
    assert!(still_open([far_end]).is_empty());
}

/// ❗ In another PID namespace the bus's number for the share's process can be anyone's.
#[test]
fn only_gvfss_own_processes_pass_for_it() {
    assert!(!is_gvfs_itself(std::process::id()));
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

fn attribute(kind: u16, value: &[u8]) -> Vec<u8> {
    let mut attribute = Vec::from(((ATTRIBUTE_LEN + value.len()) as u16).to_ne_bytes());
    attribute.extend(kind.to_ne_bytes());
    attribute.extend(value);
    attribute.resize(attribute.len().next_multiple_of(4), 0);
    attribute
}

proptest::proptest! {
    /// Kernels differ in what they send along, asked for or not, and a newer one may add more.
    #[test]
    fn a_peer_is_found_among_attributes_of_any_kind_and_length(
        others in proptest::collection::vec((3_u16.., proptest::collection::vec(proptest::num::u8::ANY, 0..40)), 0..6),
        at in 0_usize..6,
        peer in 1_u32..,
        cut in 0_usize..400,
    ) {
        let mut attributes: Vec<_> = others.iter().map(|(kind, value)| attribute(*kind, value)).collect();
        let at = at.min(attributes.len());
        attributes.insert(at, attribute(UNIX_DIAG_PEER, &peer.to_ne_bytes()));
        let reply = |attributes: &[Vec<u8>]| {
            let mut reply = vec![0_u8; HEADER_LEN + MESSAGE_LEN];
            reply[4..6].copy_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
            reply.extend(attributes.concat());
            reply
        };
        let whole = reply(&attributes);
        proptest::prop_assert_eq!(unnamed_peer_in(&whole), Some(peer));
        let short = unnamed_peer_in(&whole[..cut.min(whole.len())]);
        proptest::prop_assert!(short.is_none_or(|found| found == peer));

        attributes.insert(at, attribute(UNIX_DIAG_NAME, b"/run/user/1000/bus"));
        proptest::prop_assert_eq!(unnamed_peer_in(&reply(&attributes)), None);
    }

    #[test]
    fn a_reply_that_makes_no_sense_is_read_to_its_end(mut reply in proptest::collection::vec(proptest::num::u8::ANY, 6..200)) {
        reply[4..6].copy_from_slice(&SOCK_DIAG_BY_FAMILY.to_ne_bytes());
        proptest::prop_assert_ne!(unnamed_peer_in(&reply), Some(0));
    }
}

/// As the kernel writes it, in `/sys/fs/fuse/connections/<device>/waiting`.
#[test]
fn a_fuse_mount_awaits_an_answer_while_it_has_a_request_open() {
    assert!(counts_any("2\n"));
    assert!(!counts_any("0\n"));
    assert!(!counts_any(""));
    assert!(!fuse_mount_awaits_an_answer(u64::MAX), "no such mount");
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

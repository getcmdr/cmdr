//! Whether links are told from folders, and left alone, on every Samba somebody points this at:
//! what a server does with a link changed four times between 4.12 and 4.23, and the fixtures hold
//! one version (`DETAILS.md` § "Which servers name a link", with a recipe for the containers).
//!
//! `SMB_LINK_SERVERS` names them as `port/share`, comma-separated: guest shares over `/share`
//! in a local container, so the cells can make links there. Unset, the cells skip themselves.

#![allow(clippy::print_stdout, reason = "what each server did is the point of a run by hand")]

use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{EntryKind, FolderTwins, FoldersGo, Volume, VolumeError};
use tokio_util::sync::CancellationToken;

use super::super::test_support::{docker, *};
use super::super::{MountAnchor, SmbConnectionParams, SmbVolume, connect_smb_volume};
use super::LinkSense;

struct Server {
    name: String,
    port: String,
    volume: SmbVolume,
    dir: String,
}

async fn connect(port: u16, share: &str) -> SmbVolume {
    connect_smb_volume(
        share,
        MountAnchor::at_share_root(TEST_MOUNT_ROOT),
        &cmdr_fs::volume::smb_volume_id("127.0.0.1", port, share),
        SmbConnectionParams::new("127.0.0.1", share, port, None, None),
        VolumeHost::detached(),
    )
    .await
    .unwrap_or_else(|e| panic!("{port}/{share}: {e:?}"))
}

impl Server {
    /// Every server named, each with `picked` and what its links lead to:
    /// `{elsewhere/{keep.txt, deep/below.txt}, empty, picked/{sub/more.txt, sibling/kept.txt,
    /// link, siblink, up, emptylink, sub2, filelink.txt, keep.txt}}`.
    async fn all() -> Vec<Self> {
        let named = std::env::var("SMB_LINK_SERVERS").unwrap_or_default();
        let mut servers = Vec::new();
        for name in named.split(',').filter(|name| !name.is_empty()) {
            let (port, share) = name.split_once('/').expect("port/share");
            let number: u16 = port.parse().expect("a port");
            let volume = connect(number, share).await;
            let server = Self {
                name: name.to_string(),
                port: port.to_string(),
                volume,
                dir: test_dir_name(),
            };
            server.on_disk(
                "mkdir -p elsewhere/deep elsewhere/sub2 empty picked/sub picked/sibling && echo keep > elsewhere/keep.txt \
                 && echo below > elsewhere/deep/below.txt && echo more > picked/sub/more.txt \
                 && echo kept > picked/sibling/kept.txt && ln -s ../elsewhere picked/link \
                 && ln -s sibling picked/siblink && ln -s .. picked/up && ln -s ../empty picked/emptylink \
                 && ln -s ../elsewhere/sub2 picked/sub2 \
                 && ln -s ../elsewhere/keep.txt picked/keep.txt && ln -s ../elsewhere/keep.txt picked/filelink.txt && chmod -R a+rwX .",
            );
            servers.push(server);
        }
        servers
    }

    fn on_disk(&self, script: &str) -> String {
        let container = docker(&[
            "ps",
            "--filter",
            &format!("publish={}", self.port),
            "--format",
            "{{.Names}}",
        ]);
        let at = format!("/share/{}", self.dir);
        docker(&[
            "exec",
            container.trim(),
            "sh",
            "-c",
            &format!("mkdir -p {at} && cd {at} && {script}"),
        ])
    }

    fn at(&self, rel: &str) -> AppPathBuf {
        app_at(self.volume.root(), &format!("{}/{rel}", self.dir))
    }

    async fn kind(&self, rel: &str) -> EntryKind {
        self.volume
            .entry_kind(&self.at(rel))
            .await
            .unwrap_or_else(|e| panic!("{}: {rel}: {e:?}", self.name))
    }

    async fn sense(&self) -> LinkSense {
        let mut lease = self.volume.clone_session().await.expect("connected");
        self.volume.link_sense_on(&mut lease).await.expect("asked")
    }

    /// What every link leads to is there, whole and in its own place.
    fn assert_targets_kept(&self, after: &str) {
        let found = self.on_disk(
            "cat elsewhere/keep.txt elsewhere/deep/below.txt picked/sibling/kept.txt; ls -d empty elsewhere/sub2",
        );
        assert_eq!(
            found, "keep\nbelow\nkept\nelsewhere/sub2\nempty\n",
            "{}: after {after}",
            self.name
        );
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.on_disk("rm -rf ./* && rmdir $PWD");
    }
}

#[tokio::test]
#[ignore = "Requires Samba containers of several versions, named in SMB_LINK_SERVERS"]
async fn smb_integration_a_link_is_never_called_a_folder_where_the_server_is_said_to_tell() {
    for server in Server::all().await {
        let tells = server.volume.tells_links_apart().await.expect("asked");
        let sense = server.sense().await;
        println!("{}: {sense:?}, tells: {tells}", server.name);
        assert_eq!(
            tells,
            !matches!(sense, LinkSense::Place | LinkSense::Nothing),
            "{}",
            server.name
        );
        for real in ["picked", "picked/sub", "picked/sibling", "empty", "elsewhere/deep"] {
            assert_eq!(server.kind(real).await, EntryKind::Directory, "{}: {real}", server.name);
        }
        // Every version gives these away, `wide links` or not.
        for link in ["picked/link", "picked/up", "picked/emptylink", "picked/sub2"] {
            assert_eq!(server.kind(link).await, EntryKind::Symlink, "{}: {link}", server.name);
        }
        // Its `..` is right, so only a name can.
        let beside = server.kind("picked/siblink").await;
        let link_unnamed = beside == EntryKind::Directory;
        let picked = [server.at("picked/sub"), server.at("picked/siblink")];
        let undecided = server
            .volume
            .undecided_folder(&picked, FoldersGo::Whole)
            .await
            .expect("asked");
        // The real one of the two is as doubtful, and a folder with no other beside it never is.
        let real = [server.at("picked/sibling")];
        let the_real_one = server
            .volume
            .undecided_folder(&real, FoldersGo::Whole)
            .await
            .expect("asked");
        let twins = |picked, beside: &str| {
            let beside = beside.to_string();
            (tells && link_unnamed).then_some(FolderTwins { picked, beside })
        };
        assert_eq!(undecided, twins(1, "sibling"), "{}: {beside:?}", server.name);
        assert_eq!(the_real_one, twins(0, "siblink"), "{}: {beside:?}", server.name);
        // Both go under a delete of both, and a synchronize takes only some of what's in them.
        let both = [server.at("picked/sibling"), server.at("picked/siblink")];
        for (go, told) in [(FoldersGo::Whole, None), (FoldersGo::InPart, twins(0, "siblink"))] {
            let found = server.volume.undecided_folder(&both, go).await.expect("asked");
            assert_eq!(found, told, "{}: {go:?}", server.name);
        }
        let plain = [server.at("picked/sub"), server.at("empty"), server.at("elsewhere")];
        let none = server
            .volume
            .undecided_folder(&plain, FoldersGo::Whole)
            .await
            .expect("asked");
        assert_eq!(none, None, "{}: plain folders", server.name);
        // Through a link further up, a real folder is still one.
        for real in ["picked/link/deep", "picked/up/picked/sub"] {
            assert_eq!(server.kind(real).await, EntryKind::Directory, "{}: {real}", server.name);
        }
        let through = server.kind("picked/link/keep.txt").await;
        assert_eq!(through, EntryKind::File, "{}: a file through a link", server.name);
        server.assert_targets_kept("the questions");
    }
}

/// Asked about first or not, a delete or a rename of a link takes the link, or nothing.
#[tokio::test]
#[ignore = "Requires Samba containers of several versions, named in SMB_LINK_SERVERS"]
async fn smb_integration_a_link_is_deleted_and_renamed_as_one_or_not_at_all() {
    for ask_first in [false, true] {
        for server in Server::all().await {
            for link in ["link", "siblink", "up", "emptylink", "sub2", "filelink.txt", "keep.txt"] {
                let at = server.at(&format!("picked/{link}"));
                let moved = server.at(&format!("picked/moved-{link}"));
                if ask_first {
                    server.kind(&format!("picked/{link}")).await;
                }
                let renamed = server.volume.rename(&at, &moved, false).await;
                server.assert_targets_kept(&format!("renaming {link}: {renamed:?}"));
                let now = if renamed.is_ok() { &moved } else { &at };
                let deleted = server.volume.delete(now).await;
                server.assert_targets_kept(&format!("deleting {link}: {deleted:?}"));
                println!(
                    "{}: {link}: renamed {}, deleted {}",
                    server.name,
                    renamed.is_ok(),
                    deleted.is_ok()
                );
            }
            // A file and a folder that are what they say still go.
            server
                .volume
                .delete(&server.at("picked/sub/more.txt"))
                .await
                .expect("a file");
            server.volume.delete(&server.at("picked/sub")).await.expect("a folder");
        }
    }
}

/// Files picked out of a big folder are asked about themselves: listing the folder to find out
/// would cost what it holds, before a single one goes.
#[tokio::test]
#[ignore = "Requires Samba containers of several versions, named in SMB_LINK_SERVERS"]
async fn smb_integration_files_picked_out_of_a_big_folder_never_cost_its_listing() {
    for server in Server::all().await {
        server.on_disk(
            "mkdir -p big && cd big && i=0; while [ $i -lt 5000 ]; do echo x > photo$i; i=$((i+1)); done; chmod -R a+rwX .",
        );
        server.volume.tells_links_apart().await.expect("asked");
        let spent = |before: u64| wire_bytes(&server.volume) - before;
        let before = wire_bytes(&server.volume);
        let rows = server
            .volume
            .list_directory(&server.at("big"), None)
            .await
            .expect("listed");
        let (listing, before) = (spent(before), wire_bytes(&server.volume));
        assert_eq!(rows.len(), 5000);
        let picked: Vec<_> = (0..50).map(|i| server.at(&format!("big/photo{i}"))).collect();
        assert_eq!(
            server
                .volume
                .undecided_folder(&picked, FoldersGo::Whole)
                .await
                .expect("asked"),
            None
        );
        let asking = spent(before);
        println!(
            "{}: asking about 50 files put {asking} B on the wire, the listing {listing} B",
            server.name
        );
        assert!(asking < listing / 2, "{}", server.name);
    }
}

/// A relay to one server that can be pointed at another: what a restart on an older Samba, or a NAS
/// swapped for a spare, looks like from here.
struct Relay {
    port: u16,
    to: Arc<AtomicU16>,
    cut: Arc<std::sync::Mutex<CancellationToken>>,
}

impl Relay {
    async fn to(server: u16) -> Self {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.expect("a port");
        let port = listener.local_addr().expect("bound").port();
        let (to, cut) = (
            Arc::new(AtomicU16::new(server)),
            Arc::new(std::sync::Mutex::new(CancellationToken::new())),
        );
        let (target, token) = (Arc::clone(&to), Arc::clone(&cut));
        tokio::spawn(async move {
            while let Ok((mut near, _)) = listener.accept().await {
                let cut = token.lock_ignore_poison().clone();
                let server = target.load(Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut far = tokio::net::TcpStream::connect(("127.0.0.1", server)).await.expect("up");
                    tokio::select! {
                        () = cut.cancelled() => {}
                        _ = tokio::io::copy_bidirectional(&mut near, &mut far) => {}
                    }
                });
            }
        });
        Self { port, to, cut }
    }

    fn point_at(&self, server: u16) {
        self.to.store(server, Ordering::SeqCst);
        std::mem::take(&mut *self.cut.lock_ignore_poison()).cancel();
    }
}

/// An operation set out because the server tells its links apart, and mid-way another one
/// answers that can't: its folders are refused until somebody asks anew, ❌ never taken for
/// folders on the first server's word.
#[tokio::test]
#[ignore = "Requires Samba containers of several versions, named in SMB_LINK_SERVERS"]
async fn smb_integration_a_server_that_comes_back_older_is_not_taken_at_the_old_ones_word() {
    let servers = Server::all().await;
    let (mut tell, mut silent) = (Vec::new(), Vec::new());
    for server in &servers {
        match server.volume.tells_links_apart().await.expect("asked") {
            true => tell.push(server),
            false => silent.push(server),
        }
    }
    let Some(first) = tell.iter().find(|server| server.name.ends_with("/pub")) else {
        return;
    };
    for later in silent.iter().filter(|server| server.name.ends_with("/pub")) {
        let relay = Relay::to(first.port.parse().expect("a port")).await;
        let volume = connect(relay.port, "pub").await;
        assert!(volume.tells_links_apart().await.expect("asked"));
        relay.point_at(later.port.parse().expect("a port"));

        let folder = app_at(volume.root(), &format!("{}/picked/sub", later.dir));
        let link = app_at(volume.root(), &format!("{}/picked/link", later.dir));
        let what = format!("{} after {}", later.name, first.name);
        // The dropped session is noticed by whichever call meets it.
        let mut answered = volume.entry_kind(&folder).await;
        for _ in 0..50 {
            if !matches!(&answered, Err(error) if error.transport_fault().is_some()) {
                break;
            }
            let _ = volume.attempt_reconnect().await;
            answered = volume.entry_kind(&folder).await;
        }
        assert!(
            matches!(answered, Err(VolumeError::IoError { .. })),
            "{what}: {answered:?}"
        );
        assert_eq!(
            volume.entry_kind(&link).await.expect("told"),
            EntryKind::Symlink,
            "{what}"
        );
        // Asked anew, it says so itself, and whoever goes on then does so knowing it.
        assert!(!volume.tells_links_apart().await.expect("asked"), "{what}");
        assert_eq!(
            volume.entry_kind(&folder).await.expect("asked"),
            EntryKind::Directory,
            "{what}"
        );
    }
}

/// A thousand questions one after another, for the numbers in `DETAILS.md`.
#[tokio::test]
#[ignore = "Requires Samba containers of several versions, named in SMB_LINK_SERVERS"]
async fn smb_integration_what_asking_about_each_folder_costs() {
    for server in Server::all().await {
        server.on_disk(
            "mkdir -p many && cd many && i=0; while [ $i -lt 1000 ]; do mkdir f$i; i=$((i+1)); done; chmod -R a+rwX .",
        );
        server.volume.tells_links_apart().await.expect("asked");
        let paths: Vec<_> = (0..1000).map(|i| server.at(&format!("many/f{i}"))).collect();
        let started = std::time::Instant::now();
        for path in &paths {
            assert_eq!(
                server.volume.entry_kind(path).await.expect("asked"),
                EntryKind::Directory
            );
        }
        println!("{}: 1,000 folders asked in {:?}", server.name, started.elapsed());
    }
}

/// Samba drops a stream's name behind a link, so an attribute written to a link would replace the
/// content of the file it leads to.
#[tokio::test]
#[ignore = "Requires Samba containers of several versions, named in SMB_LINK_SERVERS"]
async fn smb_integration_a_tag_on_a_link_never_reaches_the_content_it_leads_to() {
    for server in Server::all().await {
        let streams = !matches!(
            server
                .volume
                .write_xattr(&server.at("picked/sub/more.txt"), "user.tag", b"value")
                .await,
            Err(VolumeError::NotSupported)
        );
        for link in [
            "picked/filelink.txt",
            "picked/link",
            "picked/siblink",
            "picked/emptylink",
        ] {
            let written = server.volume.write_xattr(&server.at(link), "user.tag", b"value").await;
            server.assert_targets_kept(&format!("a tag on {link}"));
            let removed = server.volume.remove_xattr(&server.at(link), "user.tag").await;
            server.assert_targets_kept(&format!("a tag taken off {link}"));
            println!("{}: {link}: {written:?}, {removed:?}", server.name);
            for answer in [written, removed].into_iter().filter(|_| streams) {
                assert!(
                    matches!(answer, Ok(()) | Err(VolumeError::LinkActsOnTarget(_))),
                    "{}: {link}: {answer:?}",
                    server.name
                );
            }
        }
        let own = server.at("picked/sub/more.txt");
        let tagged = server.volume.write_xattr(&own, "user.tag", b"value").await;
        assert_eq!(tagged.is_ok(), streams, "{}: a file", server.name);
        assert_eq!(server.on_disk("cat picked/sub/more.txt"), "more\n", "{}", server.name);
    }
}

/// The top of a share is what every other link's place is told against, so one there that leads back to
/// the share itself is the hardest to place.
#[tokio::test]
#[ignore = "Requires Samba containers of several versions, named in SMB_LINK_SERVERS"]
async fn smb_integration_a_link_at_the_top_back_to_the_share_is_never_a_folder() {
    for server in Server::all().await {
        let (dot, whole) = (format!("{}-dot", server.dir), format!("{}-whole", server.dir));
        server.on_disk(&format!("ln -s . ../{dot} && ln -s /share ../{whole}"));
        let mut kinds = Vec::new();
        for link in [&dot, &whole] {
            kinds.push(server.volume.entry_kind(&app_at(server.volume.root(), link)).await);
        }
        server.on_disk(&format!("rm ../{dot} ../{whole}"));
        for kind in kinds {
            assert!(matches!(kind, Ok(EntryKind::Symlink)), "{}: {kind:?}", server.name);
        }
    }
}

/// A folder that made room for a new one of its name, which holds a link into it: the link's `..` is
/// the id the name had before.
#[tokio::test]
#[ignore = "Requires Samba containers of several versions, named in SMB_LINK_SERVERS"]
async fn smb_integration_a_link_into_the_folder_that_had_the_name_before_is_never_a_folder() {
    let servers = Server::all().await;
    for server in &servers {
        server.volume.tells_links_apart().await.expect("asked");
        assert_eq!(server.kind("elsewhere/deep").await, EntryKind::Directory);
        server.on_disk("mv elsewhere before && mkdir elsewhere && ln -s ../before/deep elsewhere/deep");
    }
    // An id answers for its name for five seconds.
    // allowed-test-sleep: the age of the kept id is the subject, and one wait covers every server.
    tokio::time::sleep(Duration::from_millis(5_100)).await;
    for server in &servers {
        assert_eq!(
            server.kind("elsewhere/deep").await,
            EntryKind::Symlink,
            "{}",
            server.name
        );
    }
}

//! Session-free volume builders, for this crate's own suites.
//!
//! These build an [`SmbVolume`] by struct literal, so they reach every field of
//! [`SmbVolumeInner`] and can't leave this crate. Everything a suite on the
//! APP's side of the seam needs is in [`super::testing`], which this module
//! re-exports so one `use super::test_support::*` covers both.
//!
//! A hand-built volume has no client and no tree, which is what the unit tests
//! exercising state transitions, retirement, and the reconnect early-exits want:
//! no server, no Docker, no wire. [`make_docker_volume`] is the connected path.

use super::*;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::test_volume_id;

pub(super) use super::MountAnchor;
pub(super) use super::session::{SessionLease, TransferLease};
pub(super) use super::state::SessionGeneration;
pub(super) use super::testing::*;

// The vocabulary the suites speak, re-exported so one glob covers it. It lives
// here rather than as a prelude on `mod.rs` because the prod modules import what
// they use: an `allow(unused_imports)` over the whole backend would hide a
// genuinely dead import in any of them.
pub(super) use cmdr_fs::entry::FileEntry;
pub(super) use cmdr_fs::volume::host::VolumeHost;
pub(super) use cmdr_fs::volume::{SourceItemInfo, Volume, VolumeError, VolumeReadStream, WatchCoverage};
pub(super) use std::sync::Arc;
pub(super) use std::sync::atomic::Ordering;
pub(super) use std::time::Duration;

/// A disconnected test volume for the share `TestShare` at `/Volumes/TestShare`.
pub(super) fn make_test_volume() -> SmbVolume {
    make_test_volume_with_id("volumestestshare")
}

/// A disconnected test volume under an explicit volume id, for the tests that
/// need the id to be unique or to match what they registered.
pub(super) fn make_test_volume_with_id(volume_id: &str) -> SmbVolume {
    make_test_volume_with(volume_id, VolumeHost::detached())
}

/// A disconnected test volume for a mount anchored INSIDE the share, the shape a
/// DFS sub-mount and a subdirectory mount both take.
pub(super) fn make_test_volume_anchored(share_root: &str, mount_path: &str) -> SmbVolume {
    make_test_volume_full("volumestestshare", VolumeHost::detached(), share_root, mount_path)
}

/// A disconnected test volume over a host the caller wired, for the tests that
/// assert on what the backend told a seam.
pub(super) fn make_test_volume_with(volume_id: &str, host: VolumeHost) -> SmbVolume {
    make_test_volume_full(volume_id, host, "", "/Volumes/TestShare")
}

fn make_test_volume_full(volume_id: &str, host: VolumeHost, share_root: &str, mount_path: &str) -> SmbVolume {
    let params = SmbConnectionParams {
        server: "192.168.1.100".to_string(),
        share_name: "TestShare".to_string(),
        port: 445,
        username: "Guest".to_string(),
        password: String::new(),
    };
    make_test_volume_from(params, volume_id, host, share_root, mount_path)
}

/// A disconnected test volume for `params`' share, mounted at
/// `/Volumes/{share}`: a sibling share, another server, or another account,
/// for the tests that ask whether two volumes can copy on the server.
pub(super) fn make_test_volume_for(params: SmbConnectionParams) -> SmbVolume {
    let mount_path = format!("/Volumes/{}", params.share_name);
    let volume_id = format!("{}:{}/{}", params.server, params.port, params.share_name);
    make_test_volume_from(params, &volume_id, VolumeHost::detached(), "", &mount_path)
}

/// A disconnected test volume rooted at an in-app-only synthetic root
/// (`smb-in-app://…`): the shape the app's "keep SMB shares inside Cmdr only"
/// mode registers, with no OS mount behind it.
pub(super) fn make_in_app_only_test_volume() -> SmbVolume {
    make_test_volume_from(
        SmbConnectionParams::new("testnas.local", "TestShare", 445, None, None),
        "smb-in-app-test",
        VolumeHost::detached(),
        "",
        "smb-in-app://testnas.local:445/TestShare",
    )
}

fn make_test_volume_from(
    params: SmbConnectionParams,
    volume_id: &str,
    host: VolumeHost,
    share_root: &str,
    mount_path: &str,
) -> SmbVolume {
    let share_name = params.share_name.clone();
    let mount_path = cmdr_fs::native_text::os_path(mount_path).to_path_buf();
    let share_root = share_root.to_string();
    let volume_id = test_volume_id(volume_id);
    let params = Arc::new(tokio::sync::RwLock::new(params));
    SmbVolume {
        name: share_name.clone(),
        mount_path: MountRoot::new(mount_path.clone()),
        share_root: share_root.clone(),
        mount_root_gone: AtomicBool::new(false),
        beside_the_active_root: false,
        inner: Arc::new_cyclic(|me| SmbVolumeInner {
            transfer: transfer_session::TransferSession::new(
                Arc::clone(&params),
                volume_id.clone(),
                host.runtime(),
                me.clone(),
            ),
            share_root_by_mount: StdRwLock::new(std::collections::HashMap::from([(mount_path.clone(), share_root)])),
            share_name,
            volume_id,
            params,
            session: Arc::new(tokio::sync::Mutex::new(None)),
            state: SessionCell::new(ConnectionState::Disconnected, SessionGeneration::FIRST),
            watcher_cancel: std::sync::Mutex::new(None),
            retired_watcher_session: std::sync::Mutex::new(None),
            stores_xattrs: AtomicBool::new(true),
            link_sense: link_sense::LinkSenseCell::default(),
            reconnect_lock: Arc::new(tokio::sync::Mutex::new(())),
            unmounted: Arc::new(AtomicBool::new(false)),
            switched_off: tokio_util::sync::CancellationToken::new(),
            retirement: Arc::new(Retirement::new()),
            me: me.clone(),
            scan_pool: tokio::sync::RwLock::new(None),
            tag_pool: tokio::sync::RwLock::new(None),
            tag_density: tag_density::TagDensity::default(),
            scan_session_refs: AtomicUsize::new(0),
            credit_copy_capacity: AtomicUsize::new(0),
            spellings: spelling::SpellingCache::default(),
            link_paths: dfs_links::LinkPaths::default(),
            link_watches: Arc::default(),
            closing_reads: Arc::default(),
            sidecars: apple_double::Sidecars::default(),
            space_refusals: space_refusal::SpaceRefusals::new(),
            write_checkpoints: checkpointed_write::WriteCheckpoints::default(),
            staging_refused: small_write::StagingRefused::default(),
            live_connection: liveness::LiveConnection::new(None),
            same_share: same_share::SameShare::default(),
            came_back_at: std::sync::Mutex::new(None),
            active_mount_path: Arc::new(StdRwLock::new(mount_path)),
            host,
        }),
    }
}

/// A test volume already flipped to `Direct`, for the paths that only run on a
/// connected volume (the reconnect no-op, the watch-coverage claim).
pub(super) fn make_test_volume_direct() -> SmbVolume {
    let vol = make_test_volume();
    vol.inner.state.set_for_test(ConnectionState::Direct);
    vol
}

/// Drains a read stream to the end and hands back everything it produced.
///
/// Shared, because both byte-path suites need it: the read suite drains a
/// hinted read whose size drifted, and the wire-shape suite drains one while
/// counting the frames it cost.
pub(super) async fn drain(mut stream: Box<dyn VolumeReadStream>) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        out.extend_from_slice(&chunk.expect("no read error"));
    }
    out
}

/// `(requests_sent, compound_requests_sent)` across the volume's main connection
/// AND its transfer session, where the byte paths ride (`transfer_session.rs`):
/// sub-ops, then frames. Shared by every suite that counts what a call cost on
/// the wire (`DETAILS.md` § "The suites" says why a frame assertion needs both).
///
/// Opens the transfer session first, so its login lands before the count a
/// suite takes as "before", never inside the call it measures.
///
/// ❌ Refuses a watched volume: see [`make_counting_volume`].
pub(super) async fn request_counts(vol: &SmbVolume) -> (u64, u64) {
    assert!(
        vol.inner.watcher_cancel.lock_ignore_poison().is_none(),
        "a watcher's stats land in the count, so count on `make_counting_volume`"
    );
    drop(vol.transfer_lease().await.expect("a connected volume leases"));
    let d = vol.diagnostics().await.expect("a connected volume has diagnostics");
    let mut counts = (
        d.primary.metrics.requests_sent,
        d.primary.metrics.compound_requests_sent,
    );
    if let Some(member) = vol.inner.transfer.member_for_test() {
        let t = member.client.lock().await.diagnostics();
        counts.0 += t.primary.metrics.requests_sent;
        counts.1 += t.primary.metrics.compound_requests_sent;
    }
    counts
}

/// [`make_docker_volume`] with no watcher, for a suite counting frames.
///
/// A share's watcher stats every change it hears about over the MAIN session, and
/// the fixture's share is everyone's: another suite's writes alongside landed in a
/// count as extra `(1, 5)` frames, up to 20 of them in one window (#638).
///
/// The server is already asked how it treats links (`link_sense.rs`), once per session, so a
/// count holds a call's own frames.
pub(super) async fn make_counting_volume() -> SmbVolume {
    let params = docker_guest_params();
    let volume_id = cmdr_fs::volume::smb_volume_id("127.0.0.1", params.port, "public");
    let (client, tree) = build_session(&params, None)
        .await
        .unwrap_or_else(|e| panic!("Couldn't connect to the Docker SMB container. Is it running? ({e:?})"));
    let volume = SmbVolume::new(
        "public",
        MountAnchor::at_share_root(TEST_MOUNT_ROOT),
        &volume_id,
        params,
        client,
        tree,
        VolumeHost::detached(),
    );
    volume.tells_links_apart().await.expect("the server answers");
    volume
}

/// Runs `command` inside the guest fixture container, as root, against the
/// share's disk at `/shares/public`: the one way to make what a client can't
/// (an aged date, a Unix symlink). Panics naming what couldn't be run.
pub(super) fn run_in_the_guest_container(command: &[&str]) -> String {
    let port = docker_guest_params().port;
    let container = docker(&["ps", "--filter", &format!("publish={port}"), "--format", "{{.Names}}"]);
    let container = container.lines().next().unwrap_or_default().to_string();
    assert!(
        !container.is_empty(),
        "no container publishes the guest SMB port {port}"
    );
    let mut args = vec!["exec", container.as_str()];
    args.extend_from_slice(command);
    docker(&args)
}

/// One `docker` invocation, or a panic naming what could not be run.
pub(super) fn docker(args: &[&str]) -> String {
    let out = std::process::Command::new("docker")
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("this cell reaches into the fixture container and needs the `docker` CLI: {e}"));
    assert!(
        out.status.success(),
        "`docker {}` did not run: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

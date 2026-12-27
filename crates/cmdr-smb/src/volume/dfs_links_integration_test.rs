//! Every call family through a DFS link inside the share (`dfs_links.rs`):
//! transfers, listings, stats, scans, and mutations, against
//! smb2's own DFS fixtures: `smb-dfs-root` (port 10456) holds a share `dfs`
//! whose `data` folder is an `msdfs:` link to `smb-dfs-target`'s `files` share
//! (port 10457).
//!
//! These fixtures live in smb2's INTERNAL Docker stack, not the consumer stack
//! Cmdr vendors, so the cells are opt-in: they need the two containers started
//! by hand from the smb2 repo,
//! `docker compose -f crates/smb2/tests/docker/internal/docker-compose.yml up -d --build smb-dfs-root smb-dfs-target`,
//! then `CMDR_SMB_DFS_FIXTURE=1 cargo nextest run -p cmdr-smb --run-ignored all -E 'test(smb_dfs_)'`.
//!
//! ❗ `#[ignore]` alone doesn't keep them out of a gating run: the integration
//! lane runs EVERY ignored cell in `package(cmdr-smb)` against the consumer
//! stack, which has no DFS containers. Without the variable each cell says
//! "skipped" and passes ([`dfs_fixture_not_requested`]).
//!
//! The nested-link cell adds what those fixtures lack (a link inside the link's target
//! share) through `docker exec` ([`seed_a_nested_link`]), leaving `data` and `files` as they
//! are.
//!
//! ❗ The link's target is another host, so every cell that follows it allows the
//! pair first ([`dfs_volume_with_host`]); `smb_dfs_a_link_to_another_host_*` pin
//! what happens without that.

use super::session_build::TEST_DFS_TARGET_OVERRIDES;
use super::test_support::*;
use super::*;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::host::listings::{ListingHost, RecordingListings};
use cmdr_fs::volume::{DirectoryChange, LandedWrite, StreamLength, WriteMode};
use std::path::Path;

const DFS_ROOT_PORT: u16 = 10456;
const DFS_TARGET_ADDR: &str = "127.0.0.1:10457";

/// The variable that says smb2's DFS containers are up (this file's header).
const DFS_FIXTURE_ENV: &str = "CMDR_SMB_DFS_FIXTURE";

/// Answers true, having said why, when nobody asked for the DFS cells: the
/// shared fixture lane selects them with the rest of the package, and its stack
/// has no DFS containers. Asked for and unreachable still FAILS, in
/// [`dfs_volume`].
#[allow(
    clippy::print_stderr,
    reason = "a skip notice belongs in the test runner's captured output, where nextest attributes it to the cell"
)]
fn dfs_fixture_not_requested() -> bool {
    if std::env::var_os(DFS_FIXTURE_ENV).is_some_and(|v| !v.is_empty()) {
        return false;
    }
    eprintln!("skipped: set {DFS_FIXTURE_ENV}=1 once smb2's DFS containers are up (see this file's header)");
    true
}

/// A volume on the DFS root share, with the link's target name pointed at the
/// target container's port-mapped address.
async fn dfs_volume() -> SmbVolume {
    dfs_volume_with_host(VolumeHost::detached()).await
}

/// [`dfs_volume`] reporting to `host`.
async fn dfs_volume_with_host(host: VolumeHost) -> SmbVolume {
    dfs_volume_reaching_the_target_at(DFS_TARGET_ADDR, host).await
}

/// [`dfs_volume_with_host`] with the link's target name pointed at `target_addr`
/// (a proxy in front of the target container).
async fn dfs_volume_reaching_the_target_at(target_addr: &str, host: VolumeHost) -> SmbVolume {
    TEST_DFS_TARGET_OVERRIDES
        .lock_ignore_poison()
        .get_or_insert_with(Default::default)
        .insert("smb-dfs-target".to_string(), target_addr.to_string());
    assert!(crate::LinkConsents::allow("127.0.0.1", "smb-dfs-target"));
    let params = SmbConnectionParams::new("127.0.0.1", "dfs", DFS_ROOT_PORT, None, None);
    connect_smb_volume(
        "dfs",
        MountAnchor::at_share_root(TEST_MOUNT_ROOT),
        &cmdr_fs::volume::smb_volume_id("127.0.0.1", DFS_ROOT_PORT, "dfs"),
        params,
        host,
    )
    .await
    .unwrap_or_else(|e| {
        panic!("Couldn't reach smb2's smb-dfs-root at 127.0.0.1:{DFS_ROOT_PORT}; see this file's header ({e:?})")
    })
}

fn payload(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 7 % 251) as u8).collect()
}

async fn upload(vol: &SmbVolume, path: &str, bytes: Vec<u8>, mode: WriteMode) {
    let len = bytes.len() as u64;
    let written = vol
        .write_from_stream(
            &app_at(vol.root(), path),
            mode,
            StreamLength::Known(len),
            inline_read_stream(bytes),
            &|_| std::ops::ControlFlow::Continue(()),
        )
        .await
        .unwrap_or_else(|e| panic!("an upload through the link lands: {e:?}"));
    assert_eq!(written.bytes, len);
}

/// One dead link refuses the paths behind it and nothing else (vdavid/smb2#28):
/// the link's target name points at a closed port, the share stays `Direct`, and
/// a path outside the link still answers.
#[tokio::test]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_a_dead_link_target_refuses_the_path_and_leaves_the_share_up() {
    if dfs_fixture_not_requested() {
        return;
    }
    TEST_DFS_TARGET_OVERRIDES
        .lock_ignore_poison()
        .get_or_insert_with(Default::default)
        .insert("smb-dfs-target".to_string(), "127.0.0.1:1".to_string());
    assert!(crate::LinkConsents::allow("127.0.0.1", "smb-dfs-target"));
    let params = SmbConnectionParams::new("127.0.0.1", "dfs", DFS_ROOT_PORT, None, None);
    let vol = connect_smb_volume(
        "dfs",
        MountAnchor::at_share_root(TEST_MOUNT_ROOT),
        &cmdr_fs::volume::smb_volume_id("127.0.0.1", DFS_ROOT_PORT, "dfs"),
        params,
        VolumeHost::detached(),
    )
    .await
    .expect("the share itself connects");

    let refused = vol.list_directory(&app_at(vol.root(), "data"), None).await;
    assert!(
        matches!(refused, Err(VolumeError::LinkTargetUnreachable(_))),
        "a listing behind the dead link refuses that path: {refused:?}"
    );
    let stat = vol.get_metadata(&app_at(vol.root(), "data/hello.txt")).await;
    assert!(
        matches!(stat, Err(VolumeError::LinkTargetUnreachable(_))),
        "so does a stat: {stat:?}"
    );

    assert_eq!(vol.inner.state.state(), ConnectionState::Direct, "the share stays up");
    vol.list_directory(&app_at(vol.root(), ""), None)
        .await
        .expect("a path outside the link still answers");
}

/// Whether `result` is the typed refusal naming both servers.
#[track_caller]
fn assert_needs_consent<T: std::fmt::Debug>(result: Result<T, VolumeError>, server: &str, what: &str) {
    match result {
        Err(VolumeError::LinkNeedsConsent(sign_in)) => {
            assert_eq!(sign_in.server, server, "{what}");
            assert_eq!(sign_in.target, "smb-dfs-target", "{what}");
        }
        other => panic!("expected a consent refusal from {what}: {other:?}"),
    }
}

/// The security line: a link to another host, with nobody's consent. Every call
/// family refuses that path alone, typed, the other host accepts not one
/// connection (so no sign-in could have gone there), and the share stays up.
///
/// Connects as `localhost`, so the pair differs from the one [`dfs_volume`] allows.
#[tokio::test]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_a_link_to_another_host_hears_nothing_without_consent() {
    if dfs_fixture_not_requested() {
        return;
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_addr = listener.local_addr().unwrap().to_string();
    let accepted = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&accepted);
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            counter.fetch_add(1, Ordering::SeqCst);
            drop(socket);
        }
    });
    TEST_DFS_TARGET_OVERRIDES
        .lock_ignore_poison()
        .get_or_insert_with(Default::default)
        .insert("smb-dfs-target".to_string(), target_addr);
    let params = SmbConnectionParams::new("localhost", "dfs", DFS_ROOT_PORT, None, None);
    let vol = connect_smb_volume(
        "dfs",
        MountAnchor::at_share_root(TEST_MOUNT_ROOT),
        &cmdr_fs::volume::smb_volume_id("localhost", DFS_ROOT_PORT, "dfs"),
        params,
        VolumeHost::detached(),
    )
    .await
    .expect("the share itself connects");
    let server = "localhost";

    assert_needs_consent(
        vol.list_directory(&app_at(vol.root(), "data"), None).await,
        server,
        "a listing",
    );
    assert_needs_consent(
        vol.get_metadata(&app_at(vol.root(), "data/hello.txt")).await,
        server,
        "a stat",
    );
    assert_needs_consent(
        vol.is_directory(&app_at(vol.root(), "data/subdir")).await,
        server,
        "is_directory",
    );
    assert_needs_consent(
        vol.entry_kind(&app_at(vol.root(), "data/subdir")).await,
        server,
        "entry_kind",
    );
    assert!(
        !vol.exists(&app_at(vol.root(), "data/hello.txt")).await,
        "exists can't say yes"
    );
    assert_needs_consent(
        vol.attributes_impl(&app_at(vol.root(), "data/hello.txt")).await,
        server,
        "attributes",
    );
    assert_needs_consent(
        vol.read_range(&app_at(vol.root(), "data/hello.txt"), 0, 4).await,
        server,
        "read_range",
    );
    assert_needs_consent(
        vol.open_random_reader(&app_at(vol.root(), "data/hello.txt"))
            .await
            .map(|_| ()),
        server,
        "a random reader",
    );
    assert_needs_consent(
        vol.open_read_stream(&app_at(vol.root(), "data/hello.txt"))
            .await
            .map(|_| ()),
        server,
        "a streamed read",
    );
    assert_needs_consent(
        vol.open_read_stream_with_hint(&app_at(vol.root(), "data/hello.txt"), Some(23))
            .await
            .map(|_| ()),
        server,
        "a hinted read",
    );
    assert_needs_consent(
        vol.write_from_stream(
            &app_at(vol.root(), "data/upload.bin"),
            WriteMode::CreateNew,
            StreamLength::Known(5 * 1024 * 1024),
            inline_read_stream(payload(5 * 1024 * 1024)),
            &|_| std::ops::ControlFlow::Continue(()),
        )
        .await
        .map(|w| w.bytes),
        server,
        "a streamed upload",
    );
    assert_needs_consent(
        vol.create_file(&app_at(vol.root(), "data/small.bin"), b"hi").await,
        server,
        "a one-frame create",
    );
    assert_needs_consent(
        vol.create_directory(&app_at(vol.root(), "data/new")).await,
        server,
        "a mkdir",
    );
    assert_needs_consent(
        vol.delete(&app_at(vol.root(), "data/hello.txt")).await,
        server,
        "a delete",
    );
    assert_needs_consent(
        vol.rename(
            &app_at(vol.root(), "data/hello.txt"),
            &app_at(vol.root(), "data/other.txt"),
            false,
        )
        .await,
        server,
        "a rename",
    );
    assert_needs_consent(
        vol.scan_for_copy(&app_at(vol.root(), "data/subdir")).await,
        server,
        "a copy scan",
    );

    vol.begin_scan_session().await;
    let listed = vol
        .list_directory_for_scan(
            &app_at(vol.root(), "data/subdir"),
            None,
            &cmdr_fs::volume::ScanListingClock::start(),
        )
        .await;
    let prefetched = vol
        .open_read_stream_for_scan(&app_at(vol.root(), "data/subdir/nested.txt"), Some(12))
        .await
        .map(|_| ());
    vol.end_scan_session().await;
    assert_needs_consent(listed, server, "an index walk");
    assert_needs_consent(prefetched, server, "an enrichment prefetch");

    assert!(
        vol.watch_listing(&app_at(vol.root(), "data/subdir")).is_none(),
        "no link was followed, so nothing starts a watch there"
    );

    assert_eq!(accepted.load(Ordering::SeqCst), 0, "the other host heard nothing");
    assert_eq!(vol.inner.state.state(), ConnectionState::Direct, "the share stays up");
    vol.list_directory(&app_at(vol.root(), ""), None)
        .await
        .expect("a path outside the link still answers");
}

/// Taking consent back stops a link that already worked on its next call, and
/// allowing it again brings it back.
#[tokio::test]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_a_link_to_another_host_stops_when_consent_is_forgotten() {
    if dfs_fixture_not_requested() {
        return;
    }
    let vol = dfs_volume().await;
    vol.list_directory(&app_at(vol.root(), "data"), None)
        .await
        .expect("allowed");

    assert!(crate::LinkConsents::forget("127.0.0.1", "smb-dfs-target"));
    assert_needs_consent(
        vol.list_directory(&app_at(vol.root(), "data"), None).await,
        "127.0.0.1",
        "a known link, forgotten",
    );
    assert_eq!(vol.inner.state.state(), ConnectionState::Direct, "the share stays up");

    assert!(crate::LinkConsents::allow("127.0.0.1", "smb-dfs-target"));
    vol.list_directory(&app_at(vol.root(), "data"), None)
        .await
        .expect("allowed again");
}

#[tokio::test]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_a_file_behind_a_link_downloads_streamed_and_hinted() {
    if dfs_fixture_not_requested() {
        return;
    }
    let vol = dfs_volume().await;
    let expected = b"Hello from DFS target!\n".to_vec();

    let streamed = drain(
        vol.open_read_stream(&app_at(vol.root(), "data/hello.txt"))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        streamed, expected,
        "a streamed read through the link reads the target's file"
    );

    let hinted = drain(
        vol.open_read_stream_with_hint(&app_at(vol.root(), "data/hello.txt"), Some(expected.len() as u64))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(
        hinted, expected,
        "a hinted read through the link falls through to the link stream"
    );
}

#[tokio::test]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_uploads_through_a_link_land_on_the_target_streamed_and_single_frame() {
    if dfs_fixture_not_requested() {
        return;
    }
    let vol = dfs_volume().await;
    let folder = run_folder();
    vol.create_directory(&app_at(vol.root(), &folder)).await.unwrap();
    let big_path = &format!("{folder}/big.bin");
    let small_path = &format!("{folder}/small.bin");

    // Bigger than a fresh connection's one-frame limit, so it streams, and
    // spans several of the link download's windows on the way back.
    let big = payload(5 * 1024 * 1024 + 123);
    upload(&vol, big_path, big.clone(), WriteMode::CreateOrReplace).await;
    let small = payload(4096);
    upload(&vol, small_path, small.clone(), WriteMode::CreateOrReplace).await;

    let big_back = drain(vol.open_read_stream(&app_at(vol.root(), big_path)).await.unwrap()).await;
    assert_eq!(big_back.len(), big.len());
    assert!(big_back == big, "the streamed upload reads back byte for byte");
    let small_back = drain(vol.open_read_stream(&app_at(vol.root(), small_path)).await.unwrap()).await;
    assert_eq!(small_back, small, "the one-frame upload reads back byte for byte");

    for path in [big_path, small_path, &folder] {
        vol.delete(&app_at(vol.root(), path)).await.unwrap();
    }
}

/// The transfer engine's small upload, whose temp and final name both sit behind the link:
/// it lands on the target, and a name taken there is refused.
#[tokio::test]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_a_small_upload_through_a_link_lands_and_never_replaces() {
    if dfs_fixture_not_requested() {
        return;
    }
    let vol = dfs_volume().await;
    let folder = run_folder();
    vol.create_directory(&app_at(vol.root(), &folder)).await.unwrap();
    let path = app_at(vol.root(), &format!("{folder}/small.bin"));
    let temp = app_at(vol.root(), &format!("{folder}/small.bin.cmdr-tmp-dfs"));
    let ours = payload(4096);
    let send = |bytes: Vec<u8>| {
        let length = StreamLength::Known(bytes.len() as u64);
        vol.write_and_land(&temp, &path, length, inline_read_stream(bytes), &|_| {
            std::ops::ControlFlow::Continue(())
        })
    };

    let landed = send(ours.clone()).await;
    assert!(matches!(landed, Ok(LandedWrite::Landed(_))), "{landed:?}");
    let again = send(payload(100)).await;
    assert!(
        matches!(again, Ok(LandedWrite::RenameRefused(VolumeError::AlreadyExists(_)))),
        "{again:?}"
    );
    assert_eq!(drain(vol.open_read_stream(&path).await.unwrap()).await, ours);

    ensure_clean(&vol, &folder).await;
}

/// A folder name of this run's own inside the link, so runs never collide.
fn run_folder() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!("data/cmdr-dfs-{}-{nanos}", std::process::id())
}

fn names(entries: &[FileEntry]) -> Vec<String> {
    let mut names: Vec<String> = entries.iter().map(|e| e.name.wire().into_owned()).collect();
    names.sort();
    names
}

#[tokio::test]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_a_folder_behind_a_link_lists() {
    if dfs_fixture_not_requested() {
        return;
    }
    let vol = dfs_volume().await;

    let top = vol.list_directory(&app_at(vol.root(), "data"), None).await.unwrap();
    let top_names = names(&top);
    assert!(
        top_names.contains(&"hello.txt".to_string()) && top_names.contains(&"subdir".to_string()),
        "the link's folder lists the target share, got {top_names:?}"
    );
    let hello = top.iter().find(|e| e.name == "hello.txt").unwrap();
    assert_eq!(hello.size, Some(23));
    assert!(
        hello.path.wire().ends_with("data/hello.txt"),
        "an entry keeps the caller's path, link folder included, got {:?}",
        hello.path
    );

    let nested = vol
        .list_directory(&app_at(vol.root(), "data/subdir"), None)
        .await
        .unwrap();
    assert_eq!(
        names(&nested),
        vec!["nested.txt".to_string()],
        "a folder deeper in the link"
    );
}

#[tokio::test]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_stats_behind_a_link_describe_the_target() {
    if dfs_fixture_not_requested() {
        return;
    }
    let vol = dfs_volume().await;

    let file = vol.get_metadata(&app_at(vol.root(), "data/hello.txt")).await.unwrap();
    assert_eq!((file.is_directory, file.size), (false, Some(23)), "get_metadata");
    assert!(
        vol.is_directory(&app_at(vol.root(), "data/subdir")).await.unwrap(),
        "is_directory"
    );
    assert!(
        !vol.is_directory(&app_at(vol.root(), "data/hello.txt")).await.unwrap(),
        "is_directory on a file"
    );
    assert!(
        vol.exists(&app_at(vol.root(), "data/subdir/nested.txt")).await,
        "exists"
    );
    assert!(
        !vol.exists(&app_at(vol.root(), "data/no-such-file.txt")).await,
        "exists on a miss"
    );
    assert!(matches!(
        vol.get_metadata(&app_at(vol.root(), "data/no-such-file.txt")).await,
        Err(VolumeError::NotFound(_))
    ));
    assert_eq!(
        vol.entry_kind(&app_at(vol.root(), "data/subdir")).await.unwrap(),
        cmdr_fs::volume::EntryKind::Directory,
        "entry_kind"
    );
    let attributes = vol
        .attributes_impl(&app_at(vol.root(), "data/hello.txt"))
        .await
        .unwrap();
    assert!(!attributes.contains(smb2::FileAttributes::DIRECTORY), "attributes");
    assert_eq!(
        vol.read_range(&app_at(vol.root(), "data/hello.txt"), 6, 4)
            .await
            .unwrap(),
        b"from".to_vec(),
        "read_range"
    );
    let reader = vol
        .open_random_reader(&app_at(vol.root(), "data/hello.txt"))
        .await
        .unwrap();
    assert_eq!(reader.size(), 23, "open_random_reader");
}

#[tokio::test]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_a_copy_scan_walks_behind_a_link() {
    if dfs_fixture_not_requested() {
        return;
    }
    let vol = dfs_volume().await;

    let scan = vol.scan_for_copy(&app_at(vol.root(), "data/subdir")).await.unwrap();
    assert_eq!((scan.file_count, scan.total_bytes), (1, 12), "a folder behind the link");

    let batch = vol
        .scan_for_copy_batch(&[app_at(vol.root(), "data/hello.txt"), app_at(vol.root(), "data/subdir")])
        .await
        .unwrap();
    assert_eq!(
        (batch.aggregate.file_count, batch.aggregate.total_bytes),
        (2, 35),
        "the batch scan's pipelined top-level stats follow the link too"
    );
}

#[tokio::test]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_mutations_behind_a_link_land_on_the_target() {
    if dfs_fixture_not_requested() {
        return;
    }
    let vol = dfs_volume().await;
    let folder = run_folder();
    let file = format!("{folder}/note.txt");
    let renamed = format!("{folder}/renamed.txt");

    vol.create_directory(&app_at(vol.root(), &folder)).await.unwrap();
    vol.create_file(&app_at(vol.root(), &file), b"hi").await.unwrap();
    assert!(
        matches!(
            vol.create_file(&app_at(vol.root(), &file), b"again").await,
            Err(VolumeError::AlreadyExists(_))
        ),
        "create_file still refuses to clobber through the link"
    );
    vol.rename(&app_at(vol.root(), &file), &app_at(vol.root(), &renamed), false)
        .await
        .unwrap();
    vol.create_file(&app_at(vol.root(), &file), b"second").await.unwrap();
    vol.rename(&app_at(vol.root(), &file), &app_at(vol.root(), &renamed), true)
        .await
        .unwrap();
    assert_eq!(
        vol.read_range(&app_at(vol.root(), &renamed), 0, 6).await.unwrap(),
        b"second".to_vec(),
        "the forced rename swapped the new file in"
    );
    assert_eq!(
        names(&vol.list_directory(&app_at(vol.root(), &folder), None).await.unwrap()),
        vec!["renamed.txt".to_string()]
    );

    vol.delete(&app_at(vol.root(), &renamed)).await.unwrap();
    vol.delete(&app_at(vol.root(), &folder)).await.unwrap();
    assert!(
        !vol.exists(&app_at(vol.root(), &folder)).await,
        "the folder is gone from the target"
    );
}

/// Once a call has followed a link, a call under it goes straight to the
/// target: smb2's resolver answers from its referral cache, so the share's own
/// connection sends nothing, where each call used to pay a refused CREATE there
/// (twice: ours, then smb2's own first try).
#[tokio::test]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_a_call_under_a_known_link_skips_the_refused_round_trip() {
    if dfs_fixture_not_requested() {
        return;
    }
    let vol = dfs_volume().await;
    vol.list_directory(&app_at(vol.root(), "data"), None).await.unwrap();
    // A watcher's stats would land in the count (`make_counting_volume`).
    drop(vol.inner.watcher_cancel.lock_ignore_poison().take());

    let before = request_counts(&vol).await;
    let file = vol.get_metadata(&app_at(vol.root(), "data/hello.txt")).await.unwrap();
    let nested = vol
        .list_directory(&app_at(vol.root(), "data/subdir"), None)
        .await
        .unwrap();
    let after = request_counts(&vol).await;

    assert_eq!(file.size, Some(23));
    assert_eq!(names(&nested), vec!["nested.txt".to_string()]);
    assert_eq!(
        after.0 - before.0,
        0,
        "the share's connection sends nothing for a path under a known link"
    );
}

/// A move between two folders behind one link lands on the target (smb2
/// 0.36.2 places a SET_INFO's destination inside the link), both with a free
/// destination and replacing a taken one. Before it, smb2 could follow a rename
/// only within one directory and refused this.
#[tokio::test]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_a_move_between_folders_behind_a_link_lands() {
    if dfs_fixture_not_requested() {
        return;
    }
    let vol = dfs_volume().await;
    let folder = run_folder();
    let inner = format!("{folder}/inner");
    let file = format!("{folder}/moved.txt");
    let moved = format!("{inner}/moved.txt");
    vol.create_directory(&app_at(vol.root(), &folder)).await.unwrap();
    vol.create_directory(&app_at(vol.root(), &inner)).await.unwrap();
    vol.create_file(&app_at(vol.root(), &file), b"first").await.unwrap();

    vol.rename(&app_at(vol.root(), &file), &app_at(vol.root(), &moved), false)
        .await
        .unwrap_or_else(|e| panic!("a move inside the link lands: {e:?}"));
    assert!(!vol.exists(&app_at(vol.root(), &file)).await, "the source is gone");
    assert_eq!(
        vol.read_range(&app_at(vol.root(), &moved), 0, 5).await.unwrap(),
        b"first".to_vec()
    );

    vol.create_file(&app_at(vol.root(), &file), b"again").await.unwrap();
    vol.rename(&app_at(vol.root(), &file), &app_at(vol.root(), &moved), true)
        .await
        .unwrap_or_else(|e| panic!("a forced move inside the link replaces: {e:?}"));
    assert_eq!(
        vol.read_range(&app_at(vol.root(), &moved), 0, 5).await.unwrap(),
        b"again".to_vec(),
        "the forced move swapped the new file in"
    );

    vol.delete(&app_at(vol.root(), &moved)).await.unwrap();
    vol.delete(&app_at(vol.root(), &inner)).await.unwrap();
    vol.delete(&app_at(vol.root(), &folder)).await.unwrap();
}

#[tokio::test]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_a_foreign_spelling_behind_a_link_resolves() {
    if dfs_fixture_not_requested() {
        return;
    }
    let vol = dfs_volume().await;
    // Exact already: nothing to correct.
    assert_eq!(
        vol.find_stored_spelling(&app_at(vol.root(), "data/subdir/nested.txt"), None)
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_the_index_scan_pool_lists_behind_a_link() {
    if dfs_fixture_not_requested() {
        return;
    }
    let vol = dfs_volume().await;
    vol.begin_scan_session().await;
    assert!(
        vol.inner.scan_pool.read().await.is_some(),
        "the pool is open, so the listing rides a member"
    );
    let listed = vol
        .list_directory_for_scan(
            &app_at(vol.root(), "data/subdir"),
            None,
            &cmdr_fs::volume::ScanListingClock::start(),
        )
        .await;
    let prefetched = vol
        .open_read_stream_for_scan(&app_at(vol.root(), "data/subdir/nested.txt"), Some(12))
        .await;
    vol.end_scan_session().await;
    assert_eq!(names(&listed.unwrap()), vec!["nested.txt".to_string()]);
    assert_eq!(
        drain(prefetched.unwrap()).await,
        b"Nested file\n".to_vec(),
        "an enrichment prefetch behind the link streams through it"
    );
}

/// The share's CHANGE_NOTIFY watch runs on the share's own server, so it never
/// hears a change on a link's target: a listing behind a link isn't kept fresh,
/// and the fresh-listing oracle must not stand in for a read there.
#[tokio::test]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_a_listing_behind_a_link_claims_no_watch() {
    if dfs_fixture_not_requested() {
        return;
    }
    let vol = dfs_volume().await;
    assert_eq!(
        vol.listing_watch_coverage(&app_at(vol.root(), "")),
        WatchCoverage::EveryWriter
    );
    vol.list_directory(&app_at(vol.root(), "data/subdir"), None)
        .await
        .unwrap();
    assert_eq!(
        vol.listing_watch_coverage(&app_at(vol.root(), "data/subdir")),
        WatchCoverage::None
    );
    assert_eq!(
        vol.listing_watch_coverage(&app_at(vol.root(), "data/subdir/deeper")),
        WatchCoverage::None,
        "below a followed path too"
    );
    assert_eq!(
        vol.listing_watch_coverage(&app_at(vol.root(), "")),
        WatchCoverage::EveryWriter,
        "the share itself stays watched"
    );
}

/// While a pane shows a folder behind a link, the link's target is watched:
/// another client's change there reaches the pane under the path the pane
/// keyed it on, the listing claims the watch, and once the last listing behind
/// the link closes the watch goes and the claim with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_a_shown_folder_behind_a_link_hears_another_clients_change() {
    if dfs_fixture_not_requested() {
        return;
    }
    let listings = Arc::new(RecordingListings::new());
    let host = VolumeHost::builder()
        .listings(Arc::clone(&listings) as Arc<dyn ListingHost>)
        .build();
    let vol = dfs_volume_with_host(host).await;
    let other_client = dfs_volume().await;
    let folder = run_folder();
    other_client
        .create_directory(&app_at(vol.root(), &folder))
        .await
        .unwrap();

    // The pane's read, which follows the link, then what the listing engine
    // asks for while the listing is open.
    vol.list_directory(&app_at(vol.root(), &folder), None).await.unwrap();
    let hold = vol
        .watch_listing(&app_at(vol.root(), &folder))
        .expect("a listing behind a link keeps a watch on it");
    cmdr_fs::testing::wait_until_async(Duration::from_secs(10), "the link watch is live", || {
        vol.listing_watch_coverage(&app_at(vol.root(), &folder)) == WatchCoverage::EveryWriter
    })
    .await;

    // The watch arms on its own session before it says it's live, so one write
    // is enough; the loop only rides out the server's notify fan-out.
    let pane_path = Path::new(TEST_MOUNT_ROOT).join(&folder);
    let name = "from-another-client.txt";
    other_client
        .create_file(&app_at(vol.root(), &format!("{folder}/{name}")), b"outside")
        .await
        .unwrap();
    cmdr_fs::testing::wait_until_async(
        Duration::from_secs(20),
        "another client's file reaches the pane",
        || {
            listings.changes().iter().any(|(_, parent, change)| {
                matches!(change, DirectoryChange::Added(entry) if entry.name == name)
                    && &*parent.wire() == pane_path.to_str().expect("a Unicode test path")
            })
        },
    )
    .await;

    drop(hold);
    assert_eq!(
        vol.listing_watch_coverage(&app_at(vol.root(), &folder)),
        WatchCoverage::None,
        "with no listing behind the link left, nothing watches it"
    );

    other_client
        .delete(&app_at(vol.root(), &format!("{folder}/{name}")))
        .await
        .unwrap();
    other_client.delete(&app_at(vol.root(), &folder)).await.unwrap();
}

#[tokio::test]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_a_server_side_copy_through_a_link_asks_the_caller_to_stream() {
    if dfs_fixture_not_requested() {
        return;
    }
    let vol = dfs_volume().await;
    let result = Volume::copy_within(
        &vol,
        &app_at(vol.root(), "data/hello.txt"),
        &app_at(vol.root(), "data/never.txt"),
        &|_, _| std::ops::ControlFlow::Continue(()),
    )
    .await;
    assert!(
        matches!(result, Err(VolumeError::NotSupported)),
        "the engine's 'stream it instead', got {result:?}"
    );
}

/// A held reader behind a link owns the TARGET's connection. When only that one
/// drops, the reader reopens through the link on the share's own session (smb2
/// dials the target again), and the share never reads as disconnected: its
/// connection was fine all along.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_a_held_reader_behind_a_link_reopens_after_the_target_drops() {
    if dfs_fixture_not_requested() {
        return;
    }
    let target_port: u16 = DFS_TARGET_ADDR.rsplit(':').next().unwrap().parse().unwrap();
    let proxy = black_hole_proxy::BlackHoleProxy::start(target_port).await;
    let events = Arc::new(cmdr_fs::volume::host::events::RecordingVolumeEvents::new());
    let host = VolumeHost::builder().events(events.clone()).build();
    let vol = dfs_volume_reaching_the_target_at(&format!("127.0.0.1:{}", proxy.port()), host).await;

    let reader = vol
        .open_random_reader(&app_at(vol.root(), "data/hello.txt"))
        .await
        .unwrap();
    assert_eq!(reader.read_at(6, 4).await.unwrap(), b"from".to_vec());

    assert_eq!(proxy.connections(), 1, "the reader reads through the proxy");
    proxy.cut();
    assert_eq!(
        reader.read_at(6, 4).await.expect("the reader reopens through the link"),
        b"from".to_vec()
    );
    assert_eq!(proxy.connections(), 2, "the reopen dialed the target again");
    assert_eq!(vol.session_state(), ConnectionState::Direct);
    assert!(
        events.transitions().is_empty(),
        "the share's own connection never went, so nothing may say it did: {:?}",
        events.transitions()
    );
    reader.close().await.unwrap();
}

/// A download behind a link carries on through the link when the target's
/// connection drops mid-file, from the byte the consumer got to.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_a_download_behind_a_link_resumes_after_the_target_drops() {
    if dfs_fixture_not_requested() {
        return;
    }
    let target_port: u16 = DFS_TARGET_ADDR.rsplit(':').next().unwrap().parse().unwrap();
    let proxy = black_hole_proxy::BlackHoleProxy::start(target_port).await;
    let vol = dfs_volume_reaching_the_target_at(&format!("127.0.0.1:{}", proxy.port()), VolumeHost::detached()).await;
    let folder = run_folder();
    vol.create_directory(&app_at(vol.root(), &folder)).await.unwrap();
    let path = format!("{folder}/big.bin");
    let big = payload(32 * 1024 * 1024);
    upload(&vol, &path, big.clone(), WriteMode::CreateOrReplace).await;

    let mut stream = vol.open_read_stream(&app_at(vol.root(), &path)).await.unwrap();
    let mut got = stream.next_chunk().await.unwrap().unwrap();
    let before = proxy.connections();
    proxy.cut();
    while let Some(chunk) = stream.next_chunk().await {
        got.extend(chunk.expect("the download resumes through the link"));
    }
    assert!(proxy.connections() > before, "the resume dialed the target again");
    assert_eq!(got.len(), big.len());
    assert!(got == big, "the resumed download reads back byte for byte");

    vol.delete(&app_at(vol.root(), &path)).await.unwrap();
    vol.delete(&app_at(vol.root(), &folder)).await.unwrap();
}

/// The held reader's target, away for a moment (a server restarting): the first try meets
/// nobody there, and a later one gets through (#2242).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_a_held_reader_waits_out_a_target_that_is_away_for_a_moment() {
    if dfs_fixture_not_requested() {
        return;
    }
    let (proxy, vol) = dfs_volume_behind_a_proxy().await;
    let reader = vol
        .open_random_reader(&app_at(vol.root(), "data/hello.txt"))
        .await
        .unwrap();

    proxy.refuse_new(true);
    proxy.cut();
    let (read, ()) = tokio::join!(reader.read_at(6, 4), back_up_soon(&proxy));

    assert_eq!(
        read.expect("the reader reopens once the target is back"),
        b"from".to_vec()
    );
    assert_eq!(vol.session_state(), ConnectionState::Direct);
    reader.close().await.unwrap();
}

/// [`smb_dfs_a_held_reader_waits_out_a_target_that_is_away_for_a_moment`] for a download.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_a_download_waits_out_a_target_that_is_away_for_a_moment() {
    if dfs_fixture_not_requested() {
        return;
    }
    let (proxy, vol) = dfs_volume_behind_a_proxy().await;
    let (folder, path, big) = upload_a_long_download(&vol).await;
    let mut stream = vol.open_read_stream(&app_at(vol.root(), &path)).await.unwrap();
    let mut got = stream.next_chunk().await.unwrap().unwrap();

    proxy.refuse_new(true);
    proxy.cut();
    let rest = async {
        while let Some(chunk) = stream.next_chunk().await {
            got.extend(chunk.expect("the download carries on once the target is back"));
        }
    };
    tokio::join!(rest, back_up_soon(&proxy));

    assert!(got == big, "the resumed download reads back byte for byte");
    vol.delete(&app_at(vol.root(), &path)).await.unwrap();
    vol.delete(&app_at(vol.root(), &folder)).await.unwrap();
}

/// A target that stays away ends both with the typed "the link's server is out of reach",
/// ❌ never as a lost share, which is up all along.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_a_target_that_stays_away_is_named_and_the_share_stays_up() {
    if dfs_fixture_not_requested() {
        return;
    }
    const SHORT: [Duration; 4] = [Duration::from_millis(50); 4];
    resume::TEST_BACKOFF.lock_ignore_poison().replace(&SHORT);
    let (proxy, vol) = dfs_volume_behind_a_proxy().await;
    let (folder, path, _big) = upload_a_long_download(&vol).await;
    let reader = vol
        .open_random_reader(&app_at(vol.root(), "data/hello.txt"))
        .await
        .unwrap();
    let mut stream = vol.open_read_stream(&app_at(vol.root(), &path)).await.unwrap();
    stream.next_chunk().await.unwrap().unwrap();

    proxy.refuse_new(true);
    proxy.cut();

    let read = reader.read_at(6, 4).await;
    assert!(matches!(read, Err(VolumeError::LinkTargetUnreachable(_))), "{read:?}");
    let stopped = loop {
        match stream.next_chunk().await {
            Some(Ok(_)) => {}
            other => break other,
        }
    };
    assert!(
        matches!(stopped, Some(Err(VolumeError::LinkTargetUnreachable(_)))),
        "{:?}",
        stopped.map(|chunk| chunk.map(|bytes| bytes.len()))
    );
    assert_eq!(vol.session_state(), ConnectionState::Direct);

    proxy.refuse_new(false);
    vol.delete(&app_at(vol.root(), &path)).await.unwrap();
    vol.delete(&app_at(vol.root(), &folder)).await.unwrap();
}

/// A volume whose link's target is reached through a proxy the test can cut.
async fn dfs_volume_behind_a_proxy() -> (black_hole_proxy::BlackHoleProxy, SmbVolume) {
    let target_port: u16 = DFS_TARGET_ADDR.rsplit(':').next().unwrap().parse().unwrap();
    let proxy = black_hole_proxy::BlackHoleProxy::start(target_port).await;
    let vol = dfs_volume_reaching_the_target_at(&format!("127.0.0.1:{}", proxy.port()), VolumeHost::detached()).await;
    (proxy, vol)
}

/// A file behind the link that outlasts what a download reads ahead (some 6 MiB), so a cut
/// after its first chunk always lands mid-file. Answers its folder, its path, and its bytes.
async fn upload_a_long_download(vol: &SmbVolume) -> (String, String, Vec<u8>) {
    let folder = run_folder();
    vol.create_directory(&app_at(vol.root(), &folder)).await.unwrap();
    let path = format!("{folder}/big.bin");
    let big = payload(16 * 1024 * 1024);
    upload(vol, &path, big.clone(), WriteMode::CreateOrReplace).await;
    (folder, path, big)
}

/// Lets the target answer again after the first try at it (at once) and before the second (a
/// second later).
async fn back_up_soon(proxy: &black_hole_proxy::BlackHoleProxy) {
    // allowed-test-sleep: the outage's own length, between two known tries
    tokio::time::sleep(Duration::from_millis(500)).await;
    proxy.refuse_new(false);
}

/// Change attributes never crosses a DFS link: the link's own folder reads as a link (so a
/// selected one is skipped, never written) and is where the share leads to another drive (so
/// a walk counts it and never enters), while a path behind it is an ordinary item that
/// crosses nothing new. A share root and a plain file in it cross nothing.
#[tokio::test]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_change_attributes_treats_the_link_as_a_wall() {
    if dfs_fixture_not_requested() {
        return;
    }
    let vol = dfs_volume().await;
    let at = |path: &str| app_at(vol.root(), path);

    assert!(
        vol.leads_to_another_drive(&at("data")).await.unwrap(),
        "the link's folder"
    );
    let link = vol.read_attributes(&at("data")).await.unwrap();
    assert_eq!(
        link.kind,
        cmdr_fs::volume::EntryKind::Symlink,
        "the link reads as a link: {link:?}"
    );

    for inside in ["data/subdir", "data/hello.txt"] {
        assert!(
            !vol.leads_to_another_drive(&at(inside)).await.unwrap(),
            "{inside} is behind the link, no new crossing"
        );
    }
    let behind = vol.read_attributes(&at("data/subdir")).await.unwrap();
    assert_eq!(behind.kind, cmdr_fs::volume::EntryKind::Directory, "{behind:?}");

    assert!(!vol.leads_to_another_drive(vol.root()).await.unwrap());
    assert!(!vol.leads_to_another_drive(&at("Root-File.txt")).await.unwrap());
}

/// A DFS link inside a DFS link's target share is a wall too (#2068): the root share's
/// `nest` links to the target's `nest` share, itself a DFS root whose `inner` links on to
/// the target's `files` share. Reached through `nest`, `inner` reads as a link and leads to
/// another drive, while a folder beside it and a path behind it cross nothing new.
#[tokio::test]
#[ignore = "Requires smb2's smb-dfs-root and smb-dfs-target containers and CMDR_SMB_DFS_FIXTURE=1 (see this file's header)"]
async fn smb_dfs_change_attributes_treats_a_nested_link_as_a_wall() {
    if dfs_fixture_not_requested() {
        return;
    }
    seed_a_nested_link();
    let vol = dfs_volume().await;
    let at = |path: &str| app_at(vol.root(), path);

    assert!(vol.leads_to_another_drive(&at("nest")).await.unwrap(), "the outer link");
    assert!(
        vol.leads_to_another_drive(&at("nest/inner")).await.unwrap(),
        "the link inside the outer link's target share"
    );
    let inner = vol.read_attributes(&at("nest/inner")).await.unwrap();
    assert_eq!(
        inner.kind,
        cmdr_fs::volume::EntryKind::Symlink,
        "the nested link reads as a link: {inner:?}"
    );

    for plain in ["nest/plain", "nest/inner/hello.txt", "nest/inner/subdir"] {
        assert!(
            !vol.leads_to_another_drive(&at(plain)).await.unwrap(),
            "no new crossing at {plain}"
        );
    }
    let beside = vol.read_attributes(&at("nest/plain")).await.unwrap();
    assert_eq!(beside.kind, cmdr_fs::volume::EntryKind::Directory, "{beside:?}");
}

/// Adds the nested link [`smb_dfs_change_attributes_treats_a_nested_link_as_a_wall`] needs
/// to smb2's DFS containers, which don't carry one: a `nest` share on the target (a DFS root
/// holding `plain/` and `inner` → `files`), and `nest` → that share on the root. Idempotent,
/// and it leaves `data` and `files` as they were, so the other cells see what they always
/// did.
fn seed_a_nested_link() {
    fn exec_on_port(port: u16, script: &str) {
        let ps = std::process::Command::new("docker")
            .args(["ps", "-q", "--filter", &format!("publish={port}")])
            .output()
            .expect("docker runs");
        let id = String::from_utf8(ps.stdout).expect("a UTF-8 container id");
        let id = id
            .lines()
            .next()
            .unwrap_or_else(|| panic!("no container publishes {port}"));
        let out = std::process::Command::new("docker")
            .args(["exec", id, "sh", "-c", script])
            .output()
            .expect("docker exec runs");
        assert!(out.status.success(), "seeding on {port}: {out:?}");
    }
    exec_on_port(
        10457,
        r#"grep -q '^\[nest\]' /etc/samba/smb.conf && exit 0
mkdir -p /srv/nest/plain && chmod -R 777 /srv/nest
ln -sfn 'msdfs:smb-dfs-target\files' /srv/nest/inner
printf '\n[nest]\npath = /srv/nest\nmsdfs root = yes\nguest ok = yes\nread only = no\n' >> /etc/samba/smb.conf
smbcontrol all reload-config"#,
    );
    exec_on_port(10456, r#"ln -sfn 'msdfs:smb-dfs-target\nest' /srv/dfs/nest"#);
}

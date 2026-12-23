//! Extended attributes against real servers: `smb-consumer-fruit` (named streams and
//! `vfs_fruit`, what a Mac-friendly NAS runs) and the plain guest fixture, which has no
//! streams at all. Docker-gated, like every `smb_integration_*` test.

use super::test_support::*;
use super::*;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{Volume, VolumeError, XattrReadMode, conformance};

const TAGS: &str = "com.apple.metadata:_kMDItemUserTags";

/// macOS's own plist for `["Red\n6"]`, and for no tags at all.
const RED: &[u8] = &[
    0x62, 0x70, 0x6C, 0x69, 0x73, 0x74, 0x30, 0x30, 0xA1, 0x01, 0x55, 0x52, 0x65, 0x64, 0x0A, 0x36, 0x08, 0x0A, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10,
];

async fn fruit_volume() -> SmbVolume {
    let port = smb2::testing::fruit_port();
    let params = SmbConnectionParams::new("127.0.0.1", "public", port, None, None);
    let volume_id = cmdr_fs::volume::smb_volume_id("127.0.0.1", port, "public").into_unswept();
    connect_smb_volume(
        "public",
        MountAnchor::at_share_root("/Volumes/fruit-test"),
        &volume_id,
        params,
        VolumeHost::detached(),
    )
    .await
    .unwrap_or_else(|e| panic!("Failed to connect to smb-consumer-fruit on 127.0.0.1:{port}. Is it running? ({e:?})"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_xattrs_keep_the_shared_contract() {
    let volume = fruit_volume().await;
    let base = test_dir_name();
    ensure_clean(&volume, &base).await;
    volume.create_directory(&app_at(volume.root(), &base)).await.unwrap();
    let file = format!("{base}/plain.txt");
    volume.create_file(&app_at(volume.root(), &file), b"x").await.unwrap();

    conformance::assert_xattrs_keep_their_promises(
        &volume,
        &app_at(volume.root(), &file),
        &app_at(volume.root(), &format!("{base}/gone.txt")),
    )
    .await;

    ensure_clean(&volume, &base).await;
}

/// A tag travels by its macOS name, on a file and on a folder, and survives a batch where
/// neighbors have none: the shape of a pane's sweep.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_finder_tag_reads_back_through_a_batch() {
    let volume = fruit_volume().await;
    let base = test_dir_name();
    ensure_clean(&volume, &base).await;
    volume.create_directory(&app_at(volume.root(), &base)).await.unwrap();

    let folder = format!("{base}/folder");
    volume.create_directory(&app_at(volume.root(), &folder)).await.unwrap();
    let mut paths = vec![app_at(volume.root(), &folder)];
    for i in 0..40 {
        let file = format!("{base}/file-{i}.txt");
        volume.create_file(&app_at(volume.root(), &file), b"x").await.unwrap();
        paths.push(app_at(volume.root(), &file));
    }
    volume.write_xattr(&paths[0], TAGS, RED).await.unwrap();
    volume.write_xattr(&paths[7], TAGS, RED).await.unwrap();

    for mode in [XattrReadMode::Verified, XattrReadMode::AssumePathsExist] {
        let answers = volume.read_xattr_many(&paths, TAGS, mode).await;
        assert_eq!(answers.len(), paths.len());
        for (index, answer) in answers.iter().enumerate() {
            let expected = (index == 0 || index == 7).then_some(RED);
            assert_eq!(answer.as_ref().unwrap().as_deref(), expected, "row {index} in {mode:?}");
        }
    }

    ensure_clean(&volume, &base).await;
}

/// The whole point: the share's macOS mount going away changes nothing here.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_tags_work_with_the_mount_gone() {
    let volume = fruit_volume().await;
    let base = test_dir_name();
    ensure_clean(&volume, &base).await;
    volume.create_directory(&app_at(volume.root(), &base)).await.unwrap();
    let file = format!("{base}/f.txt");
    volume.create_file(&app_at(volume.root(), &file), b"x").await.unwrap();

    volume.note_root_mount_gone();
    assert!(!volume.paths_are_os_visible(), "fixture precondition: no mount");

    volume
        .write_xattr(&app_at(volume.root(), &file), TAGS, RED)
        .await
        .unwrap();
    let answer = volume
        .read_xattr_many(&[app_at(volume.root(), &file)], TAGS, XattrReadMode::Verified)
        .await
        .pop()
        .unwrap();
    assert_eq!(answer.unwrap().as_deref(), Some(RED));

    ensure_clean(&volume, &base).await;
}

/// A plain Samba has no streams. It says so at connect, reads as "no attribute", and
/// refuses a write with the typed answer rather than an I/O failure.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_server_without_streams_says_so() {
    let volume = make_docker_volume().await;
    let base = test_dir_name();
    ensure_clean(&volume, &base).await;
    volume.create_directory(&app_at(volume.root(), &base)).await.unwrap();
    let file = format!("{base}/f.txt");
    volume.create_file(&app_at(volume.root(), &file), b"x").await.unwrap();

    assert!(!volume.supports_xattrs(), "the plain fixture reports no named streams");
    assert!(!volume.capabilities().can_store_xattrs, "and the menu hears it");
    let answer = volume
        .read_xattr_many(&[app_at(volume.root(), &file)], TAGS, XattrReadMode::Verified)
        .await
        .pop()
        .unwrap();
    assert_eq!(answer.unwrap(), None);
    assert!(matches!(
        volume.write_xattr(&app_at(volume.root(), &file), TAGS, RED).await,
        Err(VolumeError::NotSupported)
    ));

    ensure_clean(&volume, &base).await;
}

/// `fruit_volume` connects to a server that has them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_server_with_streams_says_so() {
    assert!(fruit_volume().await.capabilities().can_store_xattrs);
}

/// Another client's tag arrives as a change the watch reports on the file, and the listing
/// host hears it should read that row's tags again, with no new size or date to go by.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_another_clients_tag_reaches_the_listing_host() {
    use cmdr_fs::testing::wait_until_async;
    use cmdr_fs::volume::host::listings::RecordingListings;
    use std::time::Duration;

    let recording = Arc::new(RecordingListings::new());
    let host = VolumeHost::builder().listings(recording.clone()).build();
    let port = smb2::testing::fruit_port();
    let params = SmbConnectionParams::new("127.0.0.1", "public", port, None, None);
    let volume_id = cmdr_fs::volume::smb_volume_id("127.0.0.1", port, "public").into_unswept();
    let mount = "/Volumes/fruit-watch-test";
    let watched = connect_smb_volume("public", MountAnchor::at_share_root(mount), &volume_id, params, host)
        .await
        .unwrap();
    let other = fruit_volume().await;

    let base = test_dir_name();
    ensure_clean(&other, &base).await;
    other.create_directory(&app_at(other.root(), &base)).await.unwrap();
    let file = format!("{base}/f.txt");
    other.create_file(&app_at(other.root(), &file), b"x").await.unwrap();

    let expected = Path::new(mount).join(&file);
    // Over and over, because the watch may arm after the first write and nothing says when.
    let other = Arc::new(other);
    let tagger = {
        let (other, file) = (other.clone(), file.clone());
        tokio::spawn(async move {
            loop {
                other
                    .write_xattr(&app_at(other.root(), &file), TAGS, RED)
                    .await
                    .unwrap();
                // allowed-test-sleep: paces the repeated outside write, past the watcher's 200 ms debounce or no batch ever closes; the wait below is the probe
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        })
    };
    wait_until_async(Duration::from_secs(20), "a re-read of the row is asked for", || {
        recording
            .retagged()
            .iter()
            .any(|path| Some(&*path.wire()) == expected.to_str())
    })
    .await;
    tagger.abort();

    drop(watched);
    ensure_clean(other.as_ref(), &base).await;
}

/// A folder of `count` files on the fruit fixture, every 7th tagged: the row paths and what each reads.
async fn tagged_folder(volume: &SmbVolume, base: &str, count: usize) -> (Vec<AppPathBuf>, Vec<Option<&'static [u8]>>) {
    ensure_clean(volume, base).await;
    volume.create_directory(&app_at(volume.root(), base)).await.unwrap();
    let (mut paths, mut expected) = (Vec::new(), Vec::new());
    for i in 0..count {
        let path = app_at(volume.root(), &format!("{base}/file-{i:04}.txt"));
        volume.create_file(&path, b"x").await.unwrap();
        let tagged = i % 7 == 0;
        if tagged {
            volume.write_xattr(&path, TAGS, RED).await.unwrap();
        }
        paths.push(path);
        expected.push(tagged.then_some(RED));
    }
    (paths, expected)
}

async fn assert_reads(volume: &SmbVolume, paths: &[AppPathBuf], expected: &[Option<&'static [u8]>], what: &str) {
    for mode in [XattrReadMode::Verified, XattrReadMode::AssumePathsExist] {
        let answers = volume.read_xattr_many(paths, TAGS, mode).await;
        assert_eq!(answers.len(), paths.len(), "{what}: {mode:?}");
        for (i, answer) in answers.iter().enumerate() {
            assert_eq!(
                answer.as_ref().unwrap().as_deref(),
                expected[i],
                "{what}: row {i} in {mode:?}"
            );
        }
    }
}

/// `AssumePathsExist` means a row gone since the listing reads as no tags, on whichever wire the
/// share's tag density picked: sparse (listing streams first) and dense (opening by name).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_assume_paths_exist_reads_a_gone_row_as_no_tags_on_both_wires() {
    let volume = fruit_volume().await;
    let base = test_dir_name();
    let (mut paths, mut expected) = tagged_folder(&volume, &base, 20).await;
    paths.insert(3, app_at(volume.root(), &format!("{base}/gone.txt")));
    expected.insert(3, None);

    assert!(volume.inner.tag_density.prefers_listing(), "a fresh share lists first");
    let sparse = volume
        .read_xattr_many(&paths, TAGS, XattrReadMode::AssumePathsExist)
        .await;
    for (i, answer) in sparse.iter().enumerate() {
        assert_eq!(answer.as_ref().unwrap().as_deref(), expected[i], "sparse wire, row {i}");
    }
    // Every file tagged: the density flips to opening by name.
    for path in &paths {
        if path.wire().ends_with("gone.txt") {
            continue;
        }
        volume.write_xattr(path, TAGS, RED).await.unwrap();
    }
    let all: Vec<Option<&[u8]>> = paths
        .iter()
        .map(|p| (!p.wire().ends_with("gone.txt")).then_some(RED))
        .collect();
    for _ in 0..3 {
        volume
            .read_xattr_many(&paths, TAGS, XattrReadMode::AssumePathsExist)
            .await;
    }
    assert!(
        !volume.inner.tag_density.prefers_listing(),
        "a dense share opens by name"
    );
    let dense = volume
        .read_xattr_many(&paths, TAGS, XattrReadMode::AssumePathsExist)
        .await;
    for (i, answer) in dense.iter().enumerate() {
        assert_eq!(answer.as_ref().unwrap().as_deref(), all[i], "dense wire, row {i}");
    }
    ensure_clean(&volume, &base).await;
}

/// A sweep (more than one chunk) opens the tag pool and reads every row right, in order; a
/// screenful never opens one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_tag_sweep_spreads_over_its_own_sessions() {
    let volume = fruit_volume().await;
    let base = test_dir_name();
    let (paths, expected) = tagged_folder(&volume, &base, 300).await;

    assert_reads(&volume, &paths[..60], &expected[..60], "a screenful").await;
    assert!(
        volume.inner.tag_pool.read().await.is_none(),
        "a visible range opens no pool"
    );

    assert_reads(&volume, &paths, &expected, "a sweep").await;
    assert!(volume.inner.tag_pool.read().await.is_some(), "a sweep opens the pool");

    volume.close_tag_pool().await;
    assert!(volume.inner.tag_pool.read().await.is_none());
    ensure_clean(&volume, &base).await;
}

/// A member dying, and then every member dying, change no answer: the chunk retries on a sibling,
/// then on the main session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_tag_sweep_survives_dead_members() {
    let volume = fruit_volume().await;
    let base = test_dir_name();
    let (paths, expected) = tagged_folder(&volume, &base, 300).await;
    assert_reads(&volume, &paths, &expected, "opening").await;

    let pool = volume
        .inner
        .tag_pool
        .read()
        .await
        .clone()
        .expect("a sweep opened the pool");
    pool.kill_member_for_test(0).await;
    assert_reads(&volume, &paths, &expected, "one member dead").await;
    for idx in 0..pool.member_count_for_test() {
        pool.kill_member_for_test(idx).await;
    }
    assert_reads(&volume, &paths, &expected, "every member dead").await;

    volume.close_tag_pool().await;
    ensure_clean(&volume, &base).await;
}

/// A scan's pool and a sweep share one login budget: with the scan's pool open the sweep draws from
/// it and opens none, and a scan starting under a sweep's pool takes the budget over.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_tag_sweep_and_a_scan_share_one_login_budget() {
    let volume = fruit_volume().await;
    let base = test_dir_name();
    let (paths, expected) = tagged_folder(&volume, &base, 300).await;

    volume.open_scan_pool().await;
    assert_reads(&volume, &paths, &expected, "under a scan").await;
    assert!(
        volume.inner.tag_pool.read().await.is_none(),
        "the sweep rode the scan's pool"
    );
    volume.close_scan_pool().await;

    assert_reads(&volume, &paths, &expected, "alone").await;
    assert!(volume.inner.tag_pool.read().await.is_some());
    volume.open_scan_pool().await;
    assert!(
        volume.inner.tag_pool.read().await.is_none(),
        "a scan took the budget over"
    );
    assert_reads(&volume, &paths, &expected, "after the takeover").await;
    volume.close_scan_pool().await;
    ensure_clean(&volume, &base).await;
}

/// What the delete of a compress's originals asks: the names macOS uses, for many files at once,
/// and an `Err` for a path that isn't there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_many_files_list_their_xattrs_by_name() {
    let volume = fruit_volume().await;
    let base = test_dir_name();
    ensure_clean(&volume, &base).await;
    volume
        .create_directory(&app_at(volume.root(), &base))
        .await
        .expect("create the folder");
    let mut paths: Vec<AppPathBuf> = Vec::new();
    for n in 0..100 {
        let path = app_at(volume.root(), &format!("{base}/{n}.txt"));
        volume.create_file(&path, b"same").await.expect("create a file");
        paths.push(path);
    }
    let mut info = [0; 32];
    info[..8].copy_from_slice(b"TEXTttxt");
    volume.write_xattr(&paths[7], TAGS, RED).await.expect("tag");
    volume
        .write_xattr(&paths[7], "com.apple.FinderInfo", &info)
        .await
        .expect("type");
    volume
        .write_xattr(&paths[8], "com.apple.ResourceFork", b"a fork")
        .await
        .expect("fork");
    paths.push(app_at(volume.root(), &format!("{base}/missing.txt")));

    let answers = volume.list_xattrs_many(&paths).await;

    assert!(answers.last().expect("one per path").is_err());
    let named = |index: usize, name: &str| {
        let names = answers[index].as_ref().expect("a file that's there lists");
        names.iter().any(|listed| listed == name)
    };
    assert!(named(7, TAGS) && named(7, "com.apple.FinderInfo"));
    assert!(named(8, "com.apple.ResourceFork"));
    for plain in (0..100).filter(|n| ![7, 8].contains(n)) {
        assert_eq!(answers[plain].as_deref().ok(), Some([].as_slice()), "file {plain}");
    }
    ensure_clean(&volume, &base).await;
}

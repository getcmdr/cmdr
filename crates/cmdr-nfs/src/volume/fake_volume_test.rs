//! The read side against `fake_nfs.rs`: listings over both READDIR shapes, the
//! handle cache's two rules, the read window under reordering and short
//! answers, links, and a silent server on a paused clock.

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPathBuf;

use std::sync::Mutex;
use std::time::Duration;

use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{EntryKind, ListingProgress, SignInShape, SpaceInfo, Volume, VolumeError, WriteAccess};
use tokio_util::sync::CancellationToken;

use super::fake_nfs::{FAKE_EXPORT, FakeNfs, proc};
use super::{Dialer, NfsVolume, connect_with};
use crate::dial::DialOptions;

fn host() -> VolumeHost {
    VolumeHost::builder().runtime(tokio::runtime::Handle::current()).build()
}

/// A volume on `fake` through the real dial over loopback TCP.
async fn over_tcp(fake: &FakeNfs) -> NfsVolume {
    connect_with(
        "fake",
        fake.params(),
        host(),
        Dialer::over_tcp(DialOptions::PRODUCTION),
        CancellationToken::new(),
    )
    .await
    .expect("the fake mounts")
}

/// A volume on `fake` over an in-memory pipe: exact on a paused clock.
async fn over_pipe(fake: &FakeNfs) -> NfsVolume {
    connect_with(
        "fake",
        fake.params(),
        host(),
        fake.duplex_dialer(DialOptions::PRODUCTION),
        CancellationToken::new(),
    )
    .await
    .expect("the fake mounts")
}

/// Every 16-byte line holds its own number, so any offset says where it
/// belongs (the fixture's `large.bin` shape).
fn numbered(len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len);
    let mut line = 0u64;
    while out.len() < len {
        out.extend_from_slice(format!("{line:015}\n").as_bytes());
        line += 1;
    }
    out.truncate(len);
    out
}

/// `remote` as the app addresses it on `volume`: a bare `/photos` is refused,
/// the way a pane never sends one.
fn at(volume: &NfsVolume, remote: &str) -> AppPathBuf {
    crate::volume::testing::app_path(volume, remote)
}

fn names(entries: &[cmdr_fs::entry::FileEntry]) -> Vec<String> {
    let mut names: Vec<String> = entries.iter().map(|entry| entry.name.wire().into_owned()).collect();
    names.sort();
    names
}

fn seeded() -> FakeNfs {
    let fake = FakeNfs::new();
    fake.add_dir("/photos");
    fake.add_dir("/photos/2024");
    fake.add_file("/photos/2024/beach.txt", b"sand");
    for index in 0..10 {
        fake.add_file(&format!("/file-{index:02}.txt"), &[b'x'; 10]);
    }
    fake.add_file_named("/", b"caf\xE9.txt", b"latin-1");
    fake.add_link("/link-inside", "photos/2024/beach.txt");
    fake.add_link("/link-outside", "/etc/hostname");
    fake.add_link("/photo-dir", "photos");
    fake
}

async fn read_all(volume: &NfsVolume, path: &str) -> Vec<u8> {
    let mut stream = volume
        .open_read_stream(&at(volume, path))
        .await
        .expect("the file opens");
    let mut out = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        out.extend_from_slice(&chunk.expect("a chunk"));
    }
    out
}

/// The shared dates claim, in the default lane: `fattr3` has no creation date,
/// and the default `supported_dates` claims none.
#[tokio::test]
async fn listing_dates_honor_the_shared_claim_contract() {
    let fake = FakeNfs::start_with(seeded()).await;
    let volume = over_tcp(&fake).await;

    cmdr_fs::volume::conformance::assert_listing_dates_are_claimed(&volume, &at(&volume, "/photos")).await;
    cmdr_fs::volume::conformance::assert_listing_dates_are_claimed(&volume, &at(&volume, "/photos/2024")).await;
}

#[tokio::test]
async fn a_listing_spans_pages_reports_each_batch_and_lists_a_name_that_isnt_utf8_by_its_escape() {
    let fake = FakeNfs::start_with(seeded()).await;
    fake.set_page_entries(4);
    let volume = over_tcp(&fake).await;
    let reports = Mutex::new(Vec::<ListingProgress>::new());
    let on_progress = |progress: ListingProgress| reports.lock().unwrap().push(progress);

    let entries = volume
        .list_directory(app_path!("/"), Some(&on_progress))
        .await
        .expect("the root lists");

    let mut expected: Vec<String> = (0..10).map(|index| format!("file-{index:02}.txt")).collect();
    expected.extend(["link-inside", "link-outside", "photo-dir", "photos"].map(str::to_string));
    expected.push(app_path::escape_bytes(b"caf\xE9.txt").into_owned());
    expected.sort();
    assert_eq!(
        names(&entries),
        expected,
        "no `.`/`..`; the non-UTF-8 name by its byte escape"
    );
    let reports = reports.into_inner().unwrap();
    assert!(
        reports.len() >= 3,
        "one report per page, ❌ not one at the end: {reports:?}"
    );
    assert_eq!(reports.last().unwrap().entries(), 15);
    let photos = entries.iter().find(|entry| entry.name == "photos").unwrap();
    assert!(photos.is_directory);
    assert_eq!(photos.path, format!("{}/photos", volume.params().app_root()));
    assert!(
        entries
            .iter()
            .find(|entry| entry.name == "link-inside")
            .unwrap()
            .is_symlink
    );
}

/// A name that isn't UTF-8 round-trips: its row's path reads, stats, renames, and deletes the
/// server's own bytes, and a literal escape-range code point reaches the server as its UTF-8,
/// ❌ never as the byte its spelling would decode to.
#[tokio::test]
async fn a_name_that_isnt_utf8_is_read_renamed_and_deleted_by_its_own_bytes() {
    use cmdr_fs::app_path::{AppNameBuf, Namer, PathArithmetic};
    let fake = FakeNfs::start_with(seeded()).await;
    let volume = over_tcp(&fake).await;

    let entries = volume
        .list_directory(app_path!("/"), None)
        .await
        .expect("the root lists");
    let row = entries
        .iter()
        .find(|entry| entry.name.as_app_name() == AppNameBuf::from_native_bytes(b"caf\xE9.txt").unwrap().as_app_name())
        .expect("the non-UTF-8 row");
    assert_eq!(
        row.path.file_name(),
        Some(row.name.as_app_name()),
        "a row names its own path"
    );
    assert_eq!(volume.get_metadata(&row.path).await.expect("it stats").size, Some(7));
    let mut stream = volume.open_read_stream(&row.path).await.expect("it opens");
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        bytes.extend_from_slice(&chunk.expect("a chunk"));
    }
    assert_eq!(bytes, b"latin-1");

    let renamed = at(&volume, "/")
        .join(&AppNameBuf::from_native_bytes(b"caf\xE9 (1).txt").unwrap())
        .expect("a path");
    volume
        .rename(&row.path, &renamed, false)
        .await
        .expect("the rename lands");
    assert_eq!(
        fake.contents_named("/", b"caf\xE9 (1).txt").as_deref(),
        Some(&b"latin-1"[..])
    );
    assert!(!fake.names_in("/").contains(&b"caf\xE9.txt".to_vec()));
    volume.delete(&renamed).await.expect("the delete lands");
    assert!(!fake.names_in("/").iter().any(|name| name.starts_with(b"caf")));

    let literal = at(&volume, "/")
        .join(&AppNameBuf::from_native_text("x\u{10FEE9}.txt", Namer::Bytes).unwrap())
        .expect("a path");
    volume
        .create_file(&literal, b"plane 16")
        .await
        .expect("the create lands");
    assert_eq!(
        fake.contents_named("/", "x\u{10FEE9}.txt".as_bytes()).as_deref(),
        Some(&b"plane 16"[..]),
        "the literal text, ❌ never `x\\xE9.txt`"
    );
    assert!(!fake.names_in("/").contains(&b"x\xE9.txt".to_vec()));
}

#[tokio::test]
async fn a_server_without_readdirplus_lists_the_same_through_readdir_and_lookup() {
    let fake = FakeNfs::start_with(seeded()).await;
    fake.refuse_readdirplus(true);
    let volume = over_tcp(&fake).await;

    let entries = volume.list_directory(&at(&volume, "/photos"), None).await.unwrap();

    assert_eq!(names(&entries), vec!["2024"]);
    assert!(fake.calls(proc::READDIR) >= 1);
    assert!(fake.calls(proc::LOOKUP) >= 2, "a LOOKUP per entry on the fallback");
}

#[tokio::test]
async fn a_deep_folder_costs_no_lookup_once_its_parent_was_listed() {
    let fake = FakeNfs::start_with(seeded()).await;
    let volume = over_tcp(&fake).await;
    volume.list_directory(&at(&volume, "/photos"), None).await.unwrap();
    let lookups = fake.calls(proc::LOOKUP);

    volume.list_directory(&at(&volume, "/photos/2024"), None).await.unwrap();
    volume.list_directory(&at(&volume, "/photos/2024"), None).await.unwrap();

    assert_eq!(fake.calls(proc::LOOKUP), lookups, "both levels came from the cache");
}

#[tokio::test]
async fn a_stale_cached_handle_is_looked_up_once_more_and_the_listing_lands() {
    let fake = FakeNfs::start_with(seeded()).await;
    let volume = over_tcp(&fake).await;
    volume.list_directory(&at(&volume, "/photos/2024"), None).await.unwrap();
    let lookups = fake.calls(proc::LOOKUP);

    fake.make_stale("/photos/2024");
    let entries = volume.list_directory(&at(&volume, "/photos/2024"), None).await.unwrap();

    assert_eq!(names(&entries), vec!["beach.txt"]);
    assert_eq!(
        fake.calls(proc::LOOKUP),
        lookups + 1,
        "one fresh LOOKUP of the stale level, no more"
    );
}

#[tokio::test]
async fn a_file_streams_byte_exact_through_reordered_and_short_answers() {
    let fake = FakeNfs::new();
    let data = numbered(300 * 1024 + 7);
    fake.add_file("/big.bin", &data);
    fake.set_transfer_size(16 * 1024);
    let fake = FakeNfs::start_with(fake).await;
    let volume = over_tcp(&fake).await;

    fake.reorder_reads(true);
    assert!(
        read_all(&volume, "/big.bin").await == data,
        "reordered READs reassemble in file order"
    );

    fake.reorder_reads(false);
    fake.answer_reads_short(5000);
    assert!(
        read_all(&volume, "/big.bin").await == data,
        "a short READ mid-file is re-asked, ❌ not the end"
    );
}

#[tokio::test]
async fn a_stream_declares_its_length_date_and_mode_before_the_first_byte() {
    let fake = FakeNfs::start_with(seeded()).await;
    let volume = over_tcp(&fake).await;
    let stream = volume
        .open_read_stream(&at(&volume, "/photos/2024/beach.txt"))
        .await
        .unwrap();
    assert_eq!(stream.total_size(), cmdr_fs::volume::StreamLength::Known(4));
    assert!(stream.modified_at().is_some());

    let empty = FakeNfs::new();
    empty.add_file("/zero", b"");
    let empty = FakeNfs::start_with(empty).await;
    let volume = over_tcp(&empty).await;
    assert_eq!(read_all(&volume, "/zero").await, Vec::<u8>::new());
    assert!(matches!(
        volume.open_read_stream(app_path!("/")).await.err(),
        Some(VolumeError::IsADirectory(_))
    ));
}

#[tokio::test]
async fn read_range_answers_exactly_the_window_and_short_only_at_the_end() {
    let fake = FakeNfs::new();
    let data = numbered(200_000);
    fake.add_file("/big.bin", &data);
    fake.set_transfer_size(8 * 1024);
    let fake = FakeNfs::start_with(fake).await;
    let volume = over_tcp(&fake).await;

    for (offset, len) in [(0usize, 100usize), (65_531, 70_000), (199_990, 100)] {
        let read = volume
            .read_range(&at(&volume, "/big.bin"), offset as u64, len)
            .await
            .unwrap();
        let end = (offset + len).min(data.len());
        assert!(read == data[offset..end], "read_range({offset}, {len})");
    }
    assert!(
        volume
            .read_range(&at(&volume, "/big.bin"), 300_000, 10)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn a_link_inside_the_export_is_followed_and_one_outside_it_is_only_a_link() {
    let fake = FakeNfs::start_with(seeded()).await;
    let volume = over_tcp(&fake).await;

    assert_eq!(read_all(&volume, "/link-inside").await, b"sand");
    let inside = volume.get_metadata(&at(&volume, "/link-inside")).await.unwrap();
    assert_eq!(
        inside.size,
        Some(4),
        "`get_metadata` reads through the link, like `stat`"
    );
    let through = volume
        .list_directory(&at(&volume, "/photo-dir/2024"), None)
        .await
        .unwrap();
    assert_eq!(
        names(&through),
        vec!["beach.txt"],
        "a folder link in the middle of a path"
    );

    let outside = volume.get_metadata(&at(&volume, "/link-outside")).await.unwrap();
    assert!(outside.is_symlink, "a link we may not follow answers as itself");
    assert!(matches!(
        volume.open_read_stream(&at(&volume, "/link-outside")).await.err(),
        Some(VolumeError::NotSupported)
    ));
    assert_eq!(
        volume.entry_kind(&at(&volume, "/photo-dir")).await.unwrap(),
        EntryKind::Symlink
    );
    assert_eq!(
        volume.entry_kind(&at(&volume, "/photos")).await.unwrap(),
        EntryKind::Directory
    );
}

/// `reached_node` names the folder a walk reaches through a link (`fsid` + `fileid`),
/// so a copy can tell a link back up its own path from one elsewhere (ERR-BGEKC).
#[tokio::test]
async fn reached_node_follows_a_link_to_the_folder_it_reaches() {
    let fake = seeded();
    fake.add_link("/photos/2024/up", "..");
    let fake = FakeNfs::start_with(fake).await;
    let volume = over_tcp(&fake).await;

    let photos = volume.reached_node(&at(&volume, "/photos")).await;
    assert!(photos.is_some(), "NFS names its nodes");
    assert_eq!(volume.reached_node(&at(&volume, "/photo-dir")).await, photos);
    assert_eq!(volume.reached_node(&at(&volume, "/photos/2024/up")).await, photos);
    assert_ne!(volume.reached_node(&at(&volume, "/photos/2024")).await, photos);
    assert_eq!(volume.reached_node(&at(&volume, "/missing")).await, None);
}

/// A listed folder's row names the node `reached_node` would, so a walk's loop
/// guard reads it off the row with no round trip per folder (#1544).
#[tokio::test]
async fn a_listed_folder_names_the_node_reached_node_answers() {
    let fake = FakeNfs::start_with(seeded()).await;
    let volume = over_tcp(&fake).await;

    let rows = volume.list_directory(&at(&volume, "/"), None).await.unwrap();
    let photos = rows.iter().find(|row| row.name == "photos").expect("photos is listed");
    let reached = volume.reached_node(&at(&volume, "/photos")).await;
    assert!(reached.is_some(), "NFS names its nodes");
    assert_eq!(photos.node_id, reached.map(cmdr_fs::entry::ListedNode::Whole));
}

#[tokio::test]
async fn a_missing_path_is_not_found_and_carries_the_path() {
    let fake = FakeNfs::start_with(seeded()).await;
    let volume = over_tcp(&fake).await;
    match volume.get_metadata(&at(&volume, "/photos/nope.txt")).await {
        Err(VolumeError::NotFound(path)) => assert_eq!(path, "/photos/nope.txt"),
        other => panic!("expected NotFound, got {other:?}"),
    }
    assert!(!volume.exists(&at(&volume, "/nope")).await);
    assert!(volume.exists(&at(&volume, "/link-outside")).await);
}

#[tokio::test]
async fn space_comes_from_fsstat_and_write_access_from_access() {
    let fake = FakeNfs::start_with(seeded()).await;
    let volume = over_tcp(&fake).await;
    assert_eq!(
        volume.get_space_info().await.unwrap(),
        SpaceInfo::Bounded {
            total_bytes: 1_000_000,
            available_bytes: 300_000,
            used_bytes: 600_000
        }
    );
    assert_eq!(
        volume.write_access_at(&at(&volume, "/photos")).await,
        WriteAccess::Writable
    );
}

/// An Ask Cmdr turn dials on a runtime of its own, which ends with the turn. The
/// volume it leaves behind has to keep answering.
#[test]
fn a_volume_opened_on_a_runtime_that_ended_still_answers() {
    let build = || tokio::runtime::Runtime::new().expect("a runtime builds");
    let app = build();
    let fake = app.block_on(FakeNfs::start_with(seeded()));
    let host = VolumeHost::builder().runtime(app.handle().clone()).build();
    let dialer = Dialer::over_tcp(DialOptions::PRODUCTION);

    let turn = build();
    let volume = turn
        .block_on(connect_with(
            "fake",
            fake.params(),
            host,
            dialer,
            CancellationToken::new(),
        ))
        .expect("the fake mounts");
    drop(turn);

    let listed = build().block_on(volume.list_directory(volume.root(), None));
    assert!(!listed.expect("the connection outlived the turn").is_empty());
}

#[tokio::test]
async fn a_typed_path_under_the_export_resolves_to_the_export_and_a_start_folder() {
    let fake = FakeNfs::start_with(seeded()).await;
    let mut typed = fake.params();
    typed = crate::params::NfsConnectionParams::new(typed.server, "/export/photos/2024", typed.identity);

    let volume = connect_with(
        "fake",
        typed,
        host(),
        Dialer::over_tcp(DialOptions::PRODUCTION),
        CancellationToken::new(),
    )
    .await
    .unwrap();

    let params = volume.params();
    assert_eq!(params.export(), FAKE_EXPORT);
    assert_eq!(params.start_folder.as_deref(), Some("/photos/2024"));
    assert_eq!(volume.volume_id(), &params.volume_id());
    assert_eq!(volume.root().wire(), format!("{}/", params.app_root()));
    assert_eq!(volume.sign_in_prompt(), SignInShape::Nothing);
}

/// ❗ The export root's own text keeps its trailing `/` (`nfs://h:2049/export/`),
/// in `Volume::root` and in the root's own row: both reach the wire, and a
/// canonical app path would drop it.
#[tokio::test]
async fn the_export_root_keeps_its_trailing_slash_on_the_wire() {
    let fake = FakeNfs::start_with(seeded()).await;
    let volume = over_tcp(&fake).await;
    let root_text = format!("{}/", volume.params().app_root());

    assert_eq!(volume.root().wire(), root_text);
    let row = volume.get_metadata(volume.root()).await.unwrap();
    assert_eq!(row.path, root_text);
    assert_eq!(
        volume.get_metadata(&at(&volume, "/photos")).await.unwrap().path,
        format!("{}/photos", volume.params().app_root()),
        "a row under the root is the root's text plus its name, one `/` between"
    );
}

#[tokio::test]
async fn a_dropped_connection_comes_back_unattended_with_nothing_to_offer() {
    let fake = FakeNfs::start_with(seeded()).await;
    let volume = over_tcp(&fake).await;
    let generation = volume.connection_generation();

    volume.simulate_session_loss().await;
    volume.attempt_reconnect().await.expect("no secret needed to redial");

    assert_ne!(volume.connection_generation(), generation);
    assert_eq!(
        volume.connection_state(),
        Some(cmdr_fs::volume::ConnectionState::Direct)
    );
    volume.list_directory(&at(&volume, "/photos"), None).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_silent_server_is_disconnected_inside_the_ladder_and_every_waiting_call_answers() {
    let fake = seeded();
    let volume = over_pipe(&fake).await;
    volume.list_directory(app_path!("/"), None).await.unwrap();
    // Long enough for any watch the warm-up started to see nothing waiting and
    // end, so the ladder below is the one the SESSION starts.
    // allowed-test-sleep: virtual time on a paused clock, so the warm-up's watch ends.
    tokio::time::sleep(Duration::from_secs(30)).await;

    fake.go_silent(true);
    let started = tokio::time::Instant::now();
    let (photos, beach) = (at(&volume, "/photos"), at(&volume, "/photos/2024/beach.txt"));
    let (listing, stat) = tokio::join!(volume.list_directory(&photos, None), volume.get_metadata(&beach),);

    assert!(
        matches!(listing, Err(VolumeError::DeviceDisconnected(_))),
        "{listing:?}"
    );
    assert!(matches!(stat, Err(VolumeError::DeviceDisconnected(_))), "{stat:?}");
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_secs(14) && waited <= Duration::from_secs(16),
        "5 s quiet, then two 5 s probes: {waited:?}"
    );
    assert_eq!(
        volume.connection_state(),
        Some(cmdr_fs::volume::ConnectionState::Disconnected)
    );
}

#[tokio::test]
async fn a_mutation_finds_a_folder_another_client_renamed_away() {
    let fake = FakeNfs::start_with(seeded()).await;
    let volume = over_tcp(&fake).await;
    let client = volume.client().await.unwrap();
    let held = volume.dir_for_mutation(&client, "/photos/2024").await.unwrap();
    let lookups = fake.calls(proc::LOOKUP);

    // Nothing moved: the chain is proven by GETATTRs alone.
    let again = volume.dir_for_mutation(&client, "/photos/2024").await.unwrap();
    assert_eq!(again, held);
    assert_eq!(fake.calls(proc::LOOKUP), lookups, "no LOOKUP while the chain stands");

    // Another client moves the folder: the cached handle still WORKS, and now
    // names `/moved`. The mutation must not act on it.
    fake.add_dir("/elsewhere");
    fake.rename("/photos/2024", "/elsewhere/2024");
    match volume.dir_for_mutation(&client, "/photos/2024").await {
        Err(VolumeError::NotFound(path)) => assert_eq!(path, "/photos/2024"),
        other => panic!("the moved folder must not be acted on: {other:?}"),
    }
}

#[tokio::test]
async fn our_own_change_in_a_folder_keeps_its_children_vouched_for() {
    let fake = FakeNfs::start_with(seeded()).await;
    let volume = over_tcp(&fake).await;
    let client = volume.client().await.unwrap();
    volume.dir_for_mutation(&client, "/photos/2024").await.unwrap();
    let lookups = fake.calls(proc::LOOKUP);

    // A change in `/photos` that we made, reported by its own `wcc_data`.
    let photos = volume
        .resolve(&client, "/photos", super::handles::Follow::Always, false)
        .await
        .unwrap();
    let wcc = client
        .nfs
        .mkdir(&photos.handle, b"new", &crate::proto::nfs3::Sattr3::default())
        .await
        .unwrap()
        .dir_wcc;
    volume.inner.handles.note_dir_changed("/photos", &wcc);

    volume.dir_for_mutation(&client, "/photos/2024").await.unwrap();
    assert_eq!(
        fake.calls(proc::LOOKUP),
        lookups,
        "our own mkdir didn't cost a re-LOOKUP"
    );
}

//! Extracts, and moves out of a zip, that carry on past what's damaged in the archive (`carry_on.rs`).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_archive::{ArchiveFormat, ArchiveVolume, TarCodec};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, RoutedKind, Volume, root_volume_id};
use cmdr_operation_log::types::{ExecutionStatus, Initiator, NotTransferredReason, OperationId};

use crate::carry_on_retry_tests::refusing_names_once;
use crate::event_sinks::CollectorEventSink;
use crate::testing::{TestOperations, app_path_buf, app_path_of, app_paths_of};
use crate::types::{ConflictResolution, NotTransferred, VolumeCopyConfig, WriteOperationError};
use crate::undo_test_support::{Journaled, Route};

const FILES: [&str; 5] = ["d/a.txt", "d/bad.txt", "d/sub/ok.txt", "d/z.txt", "last.txt"];

fn text(name: &str) -> Vec<u8> {
    format!("the bytes of {name}\n").repeat(40).into_bytes()
}

/// A zip of [`FILES`], stored.
fn whole_zip(dir: &Path) -> PathBuf {
    let path = dir.join("box.zip");
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).expect("create"));
    let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for name in FILES {
        zip.start_file(name, stored).expect("start");
        zip.write_all(&text(name)).expect("write");
    }
    zip.finish().expect("finish");
    path
}

/// [`whole_zip`] with one byte of `d/bad.txt`'s data flipped.
fn damaged_zip(dir: &Path) -> PathBuf {
    let path = whole_zip(dir);
    let mut bytes = std::fs::read(&path).expect("read");
    let bad = text("d/bad.txt");
    let at = bytes
        .windows(bad.len())
        .position(|window| window == bad)
        .expect("its data");
    bytes[at + 100] ^= 0xff;
    std::fs::write(&path, bytes).expect("write");
    path
}

/// A `.tar.gz` of `files`, with hard links (name, target) after the first. Gzip stores it all as it is, so a
/// cell can find a member in the bytes.
fn tar_gz(dir: &Path, files: &[(&str, Vec<u8>)], links: &[(&str, &str)]) -> PathBuf {
    let mut tar = ::tar::Builder::new(Vec::new());
    let add = |tar: &mut ::tar::Builder<Vec<u8>>, name: &str, data: &[u8]| {
        let mut header = ::tar::Header::new_ustar();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        tar.append_data(&mut header, name, data).expect("append");
    };
    let mut links = links.iter();
    for (at, (name, data)) in files.iter().enumerate() {
        add(&mut tar, name, data);
        // The links sit in the middle, so files come after them.
        if at == 0 {
            for (name, target) in links.by_ref() {
                let mut header = ::tar::Header::new_ustar();
                header.set_entry_type(::tar::EntryType::Link);
                header.set_size(0);
                header.set_mode(0o644);
                tar.append_link(&mut header, name, target).expect("append a link");
            }
        }
    }
    let plain = tar.into_inner().expect("tar");
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::none());
    gz.write_all(&plain).expect("gzip");
    let path = dir.join("box.tar.gz");
    std::fs::write(&path, gz.finish().expect("gzip")).expect("write");
    path
}

fn archive(path: &Path, format: ArchiveFormat) -> Arc<dyn Volume> {
    let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
    Arc::new(ArchiveVolume::new_at(
        parent,
        app_path_of(path),
        format,
        VolumeHost::detached(),
    ))
}

struct Extracted {
    dest: Arc<dyn Volume>,
    events: Arc<CollectorEventSink>,
    ended: Result<(), WriteOperationError>,
}

impl Extracted {
    async fn has(&self, name: &str) -> bool {
        read(&*self.dest, &format!("/{name}")).await == Some(text(name))
    }

    async fn has_anything_at(&self, name: &str) -> bool {
        self.dest.exists(&app_path_buf(&format!("/{name}"))).await
    }
}

async fn read(volume: &dyn Volume, path: &str) -> Option<Vec<u8>> {
    let mut stream = volume.open_read_stream(&app_path_buf(path)).await.ok()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        bytes.extend(chunk.ok()?);
    }
    Some(bytes)
}

async fn extract(path: &Path, format: ArchiveFormat, picked: &[&str]) -> Extracted {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO).carrying_on());
    let events = Arc::new(CollectorEventSink::new());
    let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dest").with_space_info(10_000_000, 10_000_000));
    let ended = crate::copy_volumes_with_progress(
        events.clone(),
        &OperationId::from_wire("extract"),
        &state,
        archive(path, format),
        &app_paths_of(picked.iter().map(|name| path.join(name))),
        Arc::clone(&dest),
        &app_path_buf("/"),
        &VolumeCopyConfig::default(),
    )
    .await
    .map_err(|failure| failure.error);
    // The start is who tells a failure; the list goes with it from the state.
    if ended.is_err() {
        *events.errors.lock_ignore_poison() = vec![
            crate::types::WriteErrorEvent::new(
                &OperationId::from_wire("extract"),
                crate::types::WriteOperationType::Copy,
                WriteOperationError::Cancelled { message: "x".into() },
            )
            .listing(state.carry_on.not_transferred()),
        ];
    }
    Extracted { dest, events, ended }
}

fn names(list: &NotTransferred) -> Vec<String> {
    let name = |path: &str| {
        path.split_once("box.")
            .expect("in the archive")
            .1
            .split_once('/')
            .expect("a name")
            .1
            .to_owned()
    };
    let mut names: Vec<String> = list.items.iter().map(|item| name(&item.path)).collect();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_damaged_entry_in_a_zip_is_listed_and_the_healthy_ones_come_out() {
    let dir = TestDir::new("carry-on-zip");
    let path = damaged_zip(&dir);
    for picked in [&["d", "last.txt"][..], &["d/a.txt", "d/bad.txt", "d/z.txt"][..]] {
        let out = extract(&path, ArchiveFormat::Zip, picked).await;
        out.ended.as_ref().expect("it goes through");
        let list = out.events.complete.lock_ignore_poison()[0]
            .not_transferred
            .clone()
            .expect("a list");
        assert_eq!((list.files, names(&list)), (1, vec!["d/bad.txt".to_owned()]));
        assert!(
            matches!(list.items[0].reason, WriteOperationError::ArchiveEntryDamaged { .. }),
            "{list:?}"
        );
        let (healthy, damaged) = match picked[0] {
            "d" => (["d/a.txt", "d/z.txt", "d/sub/ok.txt", "last.txt"].to_vec(), "d/bad.txt"),
            _ => (Vec::new(), "bad.txt"),
        };
        for name in healthy {
            assert!(out.has(name).await, "{name}");
        }
        assert!(
            !out.has_anything_at(damaged).await,
            "❗ no damaged bytes under its name"
        );
    }
}

/// The link can't be read, and the one pass over the rest goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broken_hard_link_in_a_tar_gz_is_listed_and_the_pass_goes_on() {
    let dir = TestDir::new("carry-on-link");
    let files: Vec<(&str, Vec<u8>)> = ["d/a.txt", "d/sub/ok.txt", "d/z.txt", "last.txt"]
        .map(|n| (n, text(n)))
        .to_vec();
    let path = tar_gz(&dir, &files, &[("d/bad.txt", "nope")]);
    let out = extract(&path, ArchiveFormat::Tar(TarCodec::Gzip), &["d", "last.txt"]).await;
    out.ended.as_ref().expect("only the link is broken, so it goes through");
    let list = out.events.complete.lock_ignore_poison()[0]
        .not_transferred
        .clone()
        .expect("a list");
    assert_eq!((list.files, names(&list)), (1, vec!["d/bad.txt".to_owned()]));
    for (name, _) in &files {
        assert!(out.has(name).await, "{name}");
    }
}

/// ❗ Past the break nothing can be read: every file left is listed, under each picked folder, and the
/// extract doesn't end as finished.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tar_gz_broken_halfway_lists_everything_left_and_isnt_finished() {
    // Garbage in the middle of the fifth file, and zeros from its header on, which read as the end of
    // the archive.
    // Picked as folders, and as the files themselves.
    for (past_the_header, garbage, folders) in [(100_000, 0xff, true), (0, 0, true), (100_000, 0xff, false)] {
        let dir = TestDir::new("carry-on-broken");
        // Noise, so nothing decodes by luck.
        let noise = |seed: u64| -> Vec<u8> {
            let mut at = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
            let next = move || {
                at ^= at << 13;
                at ^= at >> 7;
                at ^= at << 17;
                at as u8
            };
            std::iter::repeat_with(next).take(300_000).collect()
        };
        let folder = |n: usize| if n < 6 { "d" } else { "e" };
        let members: Vec<String> = (0..8).map(|n| format!("{}/{n}.bin", folder(n))).collect();
        let files: Vec<(&str, Vec<u8>)> = members
            .iter()
            .zip(1..)
            .map(|(name, seed)| (&**name, noise(seed)))
            .collect();
        let path = tar_gz(&dir, &files, &[]);
        // A tar that was cut off has no listing at all, so what a person meets is one that broke after it
        // was listed: the same size and date, which is all a server says. A disk of this computer also
        // says when a file last changed, so it would be listed anew.
        let mut bytes = std::fs::read(&path).expect("read");
        let (parent, at) = (Arc::new(InMemoryVolume::new("parent")), app_path_buf("/box.tar.gz"));
        let imported = parent.import_file_at(&at, bytes.clone(), Some(1_600_000_000)).await;
        imported.expect("import");
        let index: Arc<dyn Volume> = Arc::new(ArchiveVolume::new_at(
            Arc::clone(&parent) as Arc<dyn Volume>,
            at.clone(),
            ArchiveFormat::Tar(TarCodec::Gzip),
            VolumeHost::detached(),
        ));
        let listed = index.list_directory(&at, None).await;
        listed.expect("it lists while it's whole");
        let header = bytes
            .windows(7)
            .position(|window| window == b"d/4.bin")
            .expect("a header");
        bytes[header + past_the_header..].fill(garbage);
        parent.replace_file_from_outside(&at, bytes, 1_600_000_000);

        let engine = TestOperations::new();
        let state = Arc::new(engine.new_operation_state(Duration::ZERO).carrying_on());
        let events = Arc::new(CollectorEventSink::new());
        let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dest").with_space_info(10_000_000, 10_000_000));
        let picked: Vec<PathBuf> = match folders {
            true => ["d", "e"].map(|name| Path::new("/box.tar.gz").join(name)).to_vec(),
            false => members.iter().map(|name| Path::new("/box.tar.gz").join(name)).collect(),
        };
        let ended = crate::copy_volumes_with_progress(
            events.clone(),
            &OperationId::from_wire("broken"),
            &state,
            index,
            &app_paths_of(&picked),
            Arc::clone(&dest),
            &app_path_buf("/"),
            &VolumeCopyConfig::default(),
        )
        .await;

        let error = ended.expect_err("❗ it isn't finished").error;
        assert!(
            matches!(error, WriteOperationError::ArchiveEntryDamaged { .. }),
            "{error:?}"
        );
        assert!(events.complete.lock_ignore_poison().is_empty());
        let list = state.carry_on.not_transferred().expect("a list");
        assert_eq!((list.files, names(&list)), (4, members[4..].to_vec()));
        for (n, (name, data)) in files.iter().enumerate() {
            let lands_at = if folders { name } else { &name[2..] };
            let there = read(&*dest, &format!("/{lands_at}")).await;
            assert_eq!(there.is_some(), n < 4, "{name}");
            assert!(there.is_none_or(|bytes| bytes == *data), "❗ {name} is whole");
        }
    }
}

/// ❗ A move out of a zip leaves the damaged entry in the zip, and with it the picked folder it's in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_out_of_a_zip_leaves_the_damaged_entry_in_the_zip() {
    let dir = TestDir::new("carry-on-move-out");
    let path = damaged_zip(&dir);
    let journaled = Journaled::with(|b| b.carrying_on_past_failures());
    let events = journaled.events.clone();
    let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dest").with_space_info(10_000_000, 10_000_000));
    let started = journaled
        .engine
        .route_archive_move_out(
            events.clone(),
            root_volume_id(),
            archive(&path, ArchiveFormat::Zip),
            app_paths_of(["d", "last.txt"].map(|name| path.join(name))),
            cmdr_fs::testing::test_volume_id("dest"),
            Arc::clone(&dest),
            app_path_buf("/"),
            VolumeCopyConfig::default(),
            Initiator::User,
        )
        .await
        .expect("starts");
    cmdr_fs::testing::wait_until_async(Duration::from_secs(10), "the move settles", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;

    let complete = events.complete.lock_ignore_poison().clone();
    assert_eq!(complete.len(), 1, "{:?}", events.errors.lock_ignore_poison());
    let list = complete[0].not_transferred.clone().expect("a list");
    journaled.log.writer().flush_blocking().expect("the journal drains");
    let detail = journaled.detail(&OperationId::from_wire(started.operation_id));
    assert_eq!(detail.operation.execution_status, ExecutionStatus::PartlyDone);
    let kept = detail.not_transferred.expect("❗ the history has the list too");
    assert_eq!(kept.items[0].reason, NotTransferredReason::DamagedInArchive);
    assert_eq!((list.files, names(&list)), (1, vec!["d/bad.txt".to_owned()]));
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&path).expect("open")).expect("still a zip");
    let mut left: Vec<String> = zip
        .file_names()
        .map(|name| name.expect("a name").into_owned())
        .collect();
    left.sort();
    assert_eq!(
        left,
        ["d/a.txt", "d/bad.txt", "d/sub/ok.txt", "d/z.txt"],
        "only `last.txt` left it"
    );
    assert!(zip.by_name("d/bad.txt").is_ok());
    assert_eq!(read(&*dest, "/last.txt").await, Some(text("last.txt")));
    assert_eq!(read(&*dest, "/d/z.txt").await, Some(text("d/z.txt")));
}

/// ❗ And its Retry takes what stayed to its own folders, and only then out of the zip.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_of_a_move_out_of_a_zip_takes_each_entry_to_its_own_folder() {
    let dir = TestDir::new("carry-on-move-out-again");
    let path = whole_zip(&dir);
    let journaled = Journaled::with(|b| b.carrying_on_past_failures());
    let volumes = journaled.engine.volumes();
    volumes.route(
        &app_path_of(&path),
        RoutedKind::Archive,
        archive(&path, ArchiveFormat::Zip),
    );
    let dest = Arc::new(InMemoryVolume::new("dest").with_space_info(10_000_000, 10_000_000));
    let refused = ["/d/bad.txt", "/d/sub/ok.txt"];
    let faulty = refusing_names_once(&dest, refused);
    volumes.register(&cmdr_fs::testing::test_volume_id("dest"), faulty);
    let route = Route {
        is_move: true,
        from: "root",
        to: "dest",
    };
    let picked = app_paths_of([path.join("d")]);
    let (skip, rows) = (ConflictResolution::Skip, journaled.keeping_rows());
    let id = journaled.transfer(route, picked, &app_path_buf("/"), skip, rows).await;
    let row = journaled.partly_done(&id);
    assert!(row.can_retry, "{row:?}");
    assert_eq!(
        names(&row.not_transferred.expect("a list")),
        ["d/bad.txt", "d/sub/ok.txt"]
    );
    let in_the_zip = || {
        let zip = zip::ZipArchive::new(std::fs::File::open(&path).expect("open")).expect("still a zip");
        let names = zip.file_names().map(|name| name.expect("a name").into_owned());
        names.collect::<Vec<String>>()
    };
    assert!(
        refused
            .iter()
            .all(|name| in_the_zip().iter().any(|left| left == &name[1..]))
    );

    let (_, complete) = journaled.retry(&id).await;

    assert!(complete.not_transferred.is_none(), "{complete:?}");
    for name in &FILES[..4] {
        assert_eq!(read(&*dest, &format!("/{name}")).await, Some(text(name)), "❗ {name}");
    }
    let left = in_the_zip();
    assert!(
        !refused.iter().any(|name| left.iter().any(|left| left == &name[1..])),
        "{left:?}"
    );
}

//! A compress whose archive Cmdr couldn't open afterwards (#2238): refused from the plan, at
//! exactly the reader's limits, for a zip and a 7z alike. The limits here are small ones handed
//! in; that they're counted as the reader counts is `cmdr-archive`'s
//! `check_names_draws_the_line_where_reading_the_archive_does`.

use super::fresh_7z;
use super::fresh_plan::{FreshPlan, PlannedEntry, PlannedSource};
use super::fresh_validate::check_readable_size;
use super::left_out::LeftOut;
use super::test_support::*;
use crate::types::{ArchiveReadLimit, CompressFormat, CompressSettings, ReadLimits, WriteOperationPhase};
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_fs::volume::InMemoryVolume;

/// `project/` with a file, an empty one, and `sub/` with a file: with the archive's own root,
/// six items.
const ITEMS: usize = 6;
/// `project`, `project/readme.txt`, `project/empty.txt`, `project/sub`, `project/sub/deep.txt`.
const PATH_BYTES: usize = 7 + 18 + 17 + 11 + 20;
/// The same as a zip spells them, which the reader counts too: its two folders end in a slash.
const ZIP_NAME_BYTES: usize = PATH_BYTES + 2;

/// Compresses the tree above to `name` under `read_limits`: what it was refused with, if it
/// was, once the refusal is seen to have cost nothing.
async fn compress(name: &str, read_limits: ReadLimits) -> Option<WriteOperationError> {
    use cmdr_local::LocalVolume;

    let source = cmdr_fs::testing::TestDir::new("compress_too_big_source");
    std::fs::create_dir_all(source.join("project/sub")).expect("mkdir");
    std::fs::write(source.join("project/readme.txt"), b"notes").expect("a file");
    std::fs::write(source.join("project/empty.txt"), b"").expect("an empty file");
    std::fs::write(source.join("project/sub/deep.txt"), b"nested").expect("a nested file");
    let dest = cmdr_fs::testing::TestDir::new("compress_too_big_dest");

    let engine = TestOperations::new();
    let events = Arc::new(CollectorEventSink::new());
    engine
        .compress_start_leaving_out(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            Arc::new(LocalVolume::local_folder(
                "src",
                source.to_path_buf(),
                crate::host::testing::pane_order_host(),
            )),
            vec![crate::testing::app_path_of(&source.join("project"))],
            crate::testing::app_path_of(&dest.join(name)),
            unique_lane_id(),
            ConflictResolution::Overwrite,
            0,
            CompressSettings {
                read_limits,
                ..CompressSettings::default()
            },
            None,
            cmdr_operation_log::types::Initiator::User,
            OsJunkFiles::Include,
            None,
        )
        .await
        .expect("start compress");
    wait_until_async(Duration::from_secs(20), "the compress to settle", || {
        !events.complete.lock_ignore_poison().is_empty() || !events.errors.lock_ignore_poison().is_empty()
    })
    .await;

    let refused = events
        .errors
        .lock_ignore_poison()
        .first()
        .map(|event| event.error.clone());
    let packed = events
        .progress
        .lock_ignore_poison()
        .iter()
        .any(|event| event.phase == WriteOperationPhase::Compressing);
    let landed = cmdr_fs::dir_read::read_dir(&*dest).expect("list dest").count();
    match refused {
        Some(_) => assert_eq!((packed, landed), (false, 0), "refused before packing a byte: {name}"),
        None => assert_eq!((packed, landed), (true, 1), "the archive is made: {name}"),
    }
    refused
}

/// Asserts `refused` is the limit named, at `max`.
fn assert_too_big(refused: Option<WriteOperationError>, limit: ArchiveReadLimit, max: usize) {
    assert!(
        matches!(
            refused,
            Some(WriteOperationError::ArchiveTooBigToOpen { limit: got, max: at }) if got == limit && at == max as u64
        ),
        "{limit:?} {max}: {refused:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_selection_with_an_item_too_many_is_refused_before_packing_and_one_at_the_limit_isnt() {
    for name in ["project.zip", "project.7z"] {
        let limits = |items| ReadLimits {
            items,
            ..ReadLimits::default()
        };
        assert!(compress(name, limits(ITEMS)).await.is_none(), "{name}: at the limit");
        let refused = compress(name, limits(ITEMS - 1)).await;
        assert_too_big(refused, ArchiveReadLimit::Items, ITEMS - 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_selection_with_a_path_byte_too_many_is_refused_before_packing_and_one_at_the_limit_isnt() {
    for (name, needed) in [("project.zip", ZIP_NAME_BYTES), ("project.7z", PATH_BYTES)] {
        let limits = |path_bytes| ReadLimits {
            path_bytes,
            ..ReadLimits::default()
        };
        assert!(compress(name, limits(needed)).await.is_none(), "{name}: at the limit");
        let refused = compress(name, limits(needed - 1)).await;
        assert_too_big(refused, ArchiveReadLimit::PathBytes, needed - 1);
    }
}

/// Millions of ordinary files are over both limits. The item count is the one a person can act
/// on, so it's the one they hear, whichever format they picked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_selection_past_both_limits_hears_about_the_items() {
    for name in ["project.zip", "project.7z"] {
        let limits = ReadLimits {
            items: ITEMS - 1,
            path_bytes: PATH_BYTES - 1,
            ..ReadLimits::default()
        };
        let refused = compress(name, limits).await;
        assert_too_big(refused, ArchiveReadLimit::Items, ITEMS - 1);
    }
}

/// A 7z has a limit of its own, on the memory its list of files takes to read. A zip of the same
/// plan has none.
#[test]
fn a_7z_whose_list_takes_a_byte_too_much_memory_is_refused_and_a_zip_isnt() {
    let entry = |name: &str, size| PlannedEntry {
        name: name.to_string(),
        original: crate::testing::app_path_buf("/source"),
        look: None,
        source: PlannedSource::Bytes(Vec::new()),
        size,
        is_directory: name.ends_with('/'),
        modified: None,
        unix_mode: None,
    };
    let plan = FreshPlan {
        source_volume: Arc::new(InMemoryVolume::new("source")),
        entries: vec![entry("docs/", 0), entry("docs/a.txt", 12), entry("docs/b.txt", 0)],
        source_bytes: 12,
        left_out: LeftOut::default(),
        sidecars: true,
    };
    let needed = fresh_7z::header_bytes(&plan.entries);
    let check = |format, sevenz_header_bytes| {
        let limits = ReadLimits {
            sevenz_header_bytes,
            ..ReadLimits::default()
        };
        check_readable_size(&plan, format, limits, &tokio_util::sync::CancellationToken::new()).err()
    };

    assert!(check(CompressFormat::SevenZ, needed).is_none());
    assert_too_big(
        check(CompressFormat::SevenZ, needed - 1),
        ArchiveReadLimit::ListMemory,
        needed - 1,
    );
    assert!(check(CompressFormat::Zip, 0).is_none());
}

#[test]
fn a_compress_is_held_to_the_readers_own_limits() {
    let limits = CompressSettings::default().read_limits;
    assert_eq!(
        (limits.items, limits.path_bytes, limits.sevenz_header_bytes),
        (2_000_000, 256 * 1024 * 1024, 1024 * 1024 * 1024)
    );
}

//! A compress whose archive Cmdr couldn't open afterwards, at exactly the reader's limits, for a
//! zip and a 7z alike: an agent's is refused from the plan (#2238), a person is asked before a
//! byte is packed (#2306). The limits here are small ones handed
//! in; that they're counted as the reader counts is `cmdr-archive`'s
//! `check_names_draws_the_line_where_reading_the_archive_does`.

use super::fresh_7z;
use super::fresh_plan::{FreshPlan, PlannedEntry, PlannedSource};
use super::fresh_validate::check_readable_size;
use super::left_out::LeftOut;
use super::test_support::*;
use crate::types::{
    ArchivePassword, ArchiveReadLimit, AskedAboutArchive, CompressEncryption, CompressFormat, CompressSettings,
    ReadLimits, SidecarReaders, TransferWaitReason, UnopenableArchiveAnswer, UnopenableArchiveAnswerOutcome,
    WriteOperationConfig, WriteUnopenableArchiveEvent,
};
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_fs::volume::InMemoryVolume;
use cmdr_operation_log::types::{Initiator, OperationId};

/// `project/` with a file, an empty one, and `sub/` with a file: with the archive's own root,
/// six items.
const ITEMS: usize = 6;
/// `project`, `project/readme.txt`, `project/empty.txt`, `project/sub`, `project/sub/deep.txt`.
const PATH_BYTES: usize = 7 + 18 + 17 + 11 + 20;
/// The same as a zip spells them, which the reader counts too: its two folders end in a slash.
const ZIP_NAME_BYTES: usize = PATH_BYTES + 2;

/// One compress of the tree above, and what came of it.
struct Compress {
    engine: TestOperations,
    events: Arc<CollectorEventSink>,
    source: cmdr_fs::testing::TestDir,
    dest: cmdr_fs::testing::TestDir,
    operation_id: OperationId,
}

/// What a compress is started with, beyond its name.
#[derive(Default)]
struct Settings {
    read_limits: ReadLimits,
    sidecars: SidecarReaders,
    /// `false` is a person.
    agent: bool,
    moves_originals: bool,
    encryption: Option<CompressEncryption>,
    /// Files at the destination before it starts.
    there: &'static [&'static str],
}

impl Compress {
    async fn start(name: &str, settings: Settings) -> Self {
        let source = cmdr_fs::testing::TestDir::new("compress_too_big_source");
        std::fs::create_dir_all(source.join("project/sub")).expect("mkdir");
        std::fs::write(source.join("project/readme.txt"), b"notes").expect("a file");
        std::fs::write(source.join("project/empty.txt"), b"").expect("an empty file");
        std::fs::write(source.join("project/sub/deep.txt"), b"nested").expect("a nested file");
        let dest = cmdr_fs::testing::TestDir::new("compress_too_big_dest");
        for there in settings.there {
            std::fs::write(dest.join(there), b"was here").expect("a file at the destination");
        }

        let engine = TestOperations::new();
        let boot_volume = crate::local_disk::folder_volume(
            "Test root",
            cmdr_fs::mount_layout::boot_volume_root(),
            crate::host::testing::pane_order_host(),
        );
        let volume_id = unique_lane_id();
        engine
            .volumes()
            .register(&volume_id, Arc::clone(&boot_volume) as Arc<dyn Volume>);
        let events = Arc::new(CollectorEventSink::new());
        let started = engine
            .compress_start_leaving_out(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                boot_volume,
                vec![crate::testing::app_path_of(&source.join("project"))],
                crate::testing::app_path_of(&dest.join(name)),
                volume_id.clone(),
                ConflictResolution::Overwrite,
                0,
                CompressSettings {
                    read_limits: settings.read_limits,
                    sidecars: settings.sidecars,
                    remember_originals_on: settings.moves_originals.then_some(volume_id),
                    encryption: settings.encryption,
                    ..CompressSettings::default()
                },
                None,
                if settings.agent {
                    Initiator::Agent
                } else {
                    Initiator::User
                },
                OsJunkFiles::Include,
                None,
            )
            .await
            .expect("start compress");
        Self {
            engine,
            events,
            source,
            dest,
            operation_id: OperationId::from_wire(started.operation_id),
        }
    }

    async fn settled(&self) {
        wait_until_async(Duration::from_secs(20), "the compress to settle", || {
            !self.events.settled.lock_ignore_poison().is_empty()
        })
        .await;
    }

    /// Waits for the question, and sees that it came before anything was packed.
    async fn asked(&self) -> WriteUnopenableArchiveEvent {
        let question = self.question().await;
        assert!(!self.packed(), "asked before packing a byte");
        question
    }

    /// Waits for the question: the one event, and what the operation is parked on.
    async fn question(&self) -> WriteUnopenableArchiveEvent {
        // The event, since it goes out after the operation is parked.
        wait_until_async(Duration::from_secs(20), "the question", || {
            !self.events.unopenable_archives.lock_ignore_poison().is_empty()
        })
        .await;
        let asked = self.events.unopenable_archives.lock_ignore_poison().clone();
        assert_eq!(asked.len(), 1, "one question");
        assert_eq!(
            self.engine.pending_unopenable_archive(&self.operation_id).as_ref(),
            asked.first()
        );
        asked[0].clone()
    }

    async fn answer(&self, answer: UnopenableArchiveAnswer) -> WriteCompleteEvent {
        assert_eq!(
            self.engine.answer_unopenable_archive(&self.operation_id, answer),
            UnopenableArchiveAnswerOutcome::Answered
        );
        self.settled().await;
        let complete = self.events.complete.lock_ignore_poison();
        complete
            .first()
            .cloned()
            .unwrap_or_else(|| panic!("must complete: {:?}", self.events.errors.lock_ignore_poison()))
    }

    /// What the newest progress says the compress waits on.
    fn last_wait(&self) -> Option<TransferWaitReason> {
        let progress = self.events.progress.lock_ignore_poison();
        let activity = progress.last().expect("some progress").activity.as_ref();
        activity.map(|activity| activity.waiting_on)
    }

    fn packed(&self) -> bool {
        let progress = self.events.progress.lock_ignore_poison();
        progress
            .iter()
            .any(|event| event.phase == WriteOperationPhase::Compressing)
    }

    /// The names at the destination, in order.
    fn landed(&self) -> Vec<String> {
        let mut names: Vec<String> = cmdr_fs::dir_read::read_dir(&*self.dest)
            .expect("list dest")
            .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn originals_are_all_there(&self) -> bool {
        ["readme.txt", "empty.txt", "sub/deep.txt"]
            .iter()
            .all(|name| self.source.join("project").join(name).exists())
    }

    fn landed_path(&self, name: &str) -> String {
        crate::testing::app_path_of(&self.dest.join(name)).wire().into_owned()
    }
}

/// An agent's compress to `name` under `read_limits`: what it was refused with, if it was, once
/// the refusal is seen to have cost nothing and to have asked nobody.
async fn compress(name: &str, read_limits: ReadLimits) -> Option<WriteOperationError> {
    let settings = Settings {
        read_limits,
        agent: true,
        ..Settings::default()
    };
    let compress = Compress::start(name, settings).await;
    compress.settled().await;
    assert!(compress.events.unopenable_archives.lock_ignore_poison().is_empty());
    let errors = compress.events.errors.lock_ignore_poison();
    let refused = errors.first().map(|event| event.error.clone());
    let (packed, landed) = (compress.packed(), compress.landed());
    match refused {
        Some(_) => assert_eq!(
            (packed, landed.len()),
            (false, 0),
            "refused before packing a byte: {name}"
        ),
        None => assert_eq!(
            (packed, landed),
            (true, vec![name.to_string()]),
            "the archive is made: {name}"
        ),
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
        node: None,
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
        grown: Default::default(),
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

/// One limit of the reader's, short of what the tree above needs, for each format it holds in.
fn each_limit() -> Vec<(&'static str, ArchiveReadLimit, usize, ReadLimits)> {
    let limits = ReadLimits::default();
    let items = ReadLimits {
        items: ITEMS - 1,
        ..limits
    };
    let paths = |path_bytes| ReadLimits { path_bytes, ..limits };
    let list_memory = ReadLimits {
        sevenz_header_bytes: 1,
        ..limits
    };
    vec![
        ("project.zip", ArchiveReadLimit::Items, ITEMS - 1, items),
        ("project.7z", ArchiveReadLimit::Items, ITEMS - 1, items),
        (
            "project.zip",
            ArchiveReadLimit::PathBytes,
            ZIP_NAME_BYTES - 1,
            paths(ZIP_NAME_BYTES - 1),
        ),
        (
            "project.7z",
            ArchiveReadLimit::PathBytes,
            PATH_BYTES - 1,
            paths(PATH_BYTES - 1),
        ),
        ("project.7z", ArchiveReadLimit::ListMemory, 1, list_memory),
    ]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_can_make_an_archive_past_each_limit_anyway() {
    for (name, limit, max, read_limits) in each_limit() {
        let settings = Settings {
            read_limits,
            ..Settings::default()
        };
        let compress = Compress::start(name, settings).await;
        let question = compress.asked().await;
        assert_eq!((question.limit, question.max), (limit, max as u64), "{name}");
        assert_eq!(question.archive_path, compress.landed_path(name));
        assert!(!question.originals_stay, "nobody asked to move them");
        assert_eq!(
            question.can_make_zip,
            limit == ArchiveReadLimit::ListMemory,
            "{name} {limit:?}"
        );

        let done = compress.answer(UnopenableArchiveAnswer::MakeAnyway).await;

        assert_eq!(done.asked_about_archive, Some(AskedAboutArchive::MadeAnyway));
        assert_eq!(compress.landed(), [name], "the archive and nothing else");
        // For the reader another app has: it holds everything.
        let path = compress.dest.join(name);
        if name.ends_with(".zip") {
            assert_eq!(
                read_entry(&path, "project/sub/deep.txt").as_deref(),
                Some(&b"nested"[..])
            );
        } else {
            let archive = sevenz_rust2::Archive::open(&path).expect("another app opens it");
            assert_eq!(archive.files.len(), ITEMS - 1, "every entry, the root aside");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_no_ends_the_compress_with_nothing_made() {
    for (name, _, _, read_limits) in each_limit() {
        let settings = Settings {
            read_limits,
            ..Settings::default()
        };
        let compress = Compress::start(name, settings).await;
        compress.asked().await;
        compress.engine.cancel_write_operation(&compress.operation_id, false);
        compress.settled().await;
        assert_eq!(compress.events.cancelled.lock_ignore_poison().len(), 1);
        assert!(compress.events.errors.lock_ignore_poison().is_empty());
        assert_eq!((compress.packed(), compress.landed().len()), (false, 0), "{name}");
        assert_eq!(
            compress
                .engine
                .answer_unopenable_archive(&compress.operation_id, UnopenableArchiveAnswer::MakeAnyway),
            UnopenableArchiveAnswerOutcome::UnknownOperation,
            "an answer after the no changes nothing"
        );
    }
}

/// The items fit a zip, so that's on offer: Cmdr opens it, and nothing that's there is replaced.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_7z_past_its_own_limit_can_be_a_zip_instead() {
    for (there, made) in [(&[][..], "project.zip"), (&["project.zip"][..], "project (1).zip")] {
        let settings = Settings {
            read_limits: ReadLimits {
                sevenz_header_bytes: 1,
                ..ReadLimits::default()
            },
            moves_originals: true,
            there,
            ..Settings::default()
        };
        let compress = Compress::start("project.7z", settings).await;
        assert!(compress.asked().await.can_make_zip);

        let done = compress.answer(UnopenableArchiveAnswer::MakeZip).await;

        assert_eq!(
            done.asked_about_archive,
            Some(AskedAboutArchive::MadeZip {
                path: compress.landed_path(made)
            })
        );
        let deep = read_entry(&compress.dest.join(made), "project/sub/deep.txt");
        assert_eq!(deep.as_deref(), Some(&b"nested"[..]), "a whole zip");
        assert_eq!(
            compress.landed().len(),
            there.len() + 1,
            "no 7z, and nothing in the way"
        );
        for there in there {
            assert_eq!(
                std::fs::read(compress.dest.join(there)).expect("still there"),
                b"was here"
            );
        }
        let kept = compress
            .engine
            .stores()
            .packed_originals()
            .of(compress.operation_id.as_str());
        assert!(kept.is_some(), "Cmdr read this one back, so its originals may go");
    }
}

/// The queue's row says where the archive goes, so it follows the person's choice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_queue_names_the_zip_that_is_made_instead() {
    let settings = Settings {
        read_limits: ReadLimits {
            sevenz_header_bytes: 1,
            ..ReadLimits::default()
        },
        ..Settings::default()
    };
    let compress = Compress::start("project.7z", settings).await;
    compress.asked().await;
    let goes_to = || {
        let rows = compress.engine.list_operations();
        rows.first().and_then(|row| row.destination.clone())
    };
    assert_eq!(goes_to(), Some(compress.landed_path("project.7z")));

    // Paused, so the row stays while this looks at it.
    compress.engine.pause_operation(&compress.operation_id);
    compress
        .engine
        .answer_unopenable_archive(&compress.operation_id, UnopenableArchiveAnswer::MakeZip);
    wait_until_async(Duration::from_secs(20), "the row to follow", || {
        goes_to() == Some(compress.landed_path("project.zip"))
    })
    .await;
    compress.engine.resume_operation(&compress.operation_id);
    compress.settled().await;
    assert_eq!(compress.landed(), ["project.zip"]);
}

/// The number of items holds a zip back too, and a zip can't hide its names.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_zip_isnt_offered_where_it_wouldnt_do() {
    let hides_names = CompressEncryption {
        password: ArchivePassword::new("test-secret-1".into()).expect("a password"),
        encrypt_filenames: true,
    };
    let list_memory = ReadLimits {
        sevenz_header_bytes: 1,
        ..ReadLimits::default()
    };
    let both = ReadLimits {
        path_bytes: PATH_BYTES,
        ..list_memory
    };
    for (read_limits, encryption) in [(list_memory, Some(hides_names)), (both, None)] {
        let settings = Settings {
            read_limits,
            encryption,
            ..Settings::default()
        };
        let compress = Compress::start("project.7z", settings).await;
        assert!(!compress.asked().await.can_make_zip);
        let refused = compress
            .engine
            .answer_unopenable_archive(&compress.operation_id, UnopenableArchiveAnswer::MakeZip);
        assert_eq!(refused, UnopenableArchiveAnswerOutcome::NotAsking);
        assert!(
            compress
                .engine
                .pending_unopenable_archive(&compress.operation_id)
                .is_some(),
            "the question stands"
        );
        compress.answer(UnopenableArchiveAnswer::MakeAnyway).await;
        assert_eq!(compress.landed(), ["project.7z"]);
    }
}

/// ❗ "Move into the archive" takes originals away because Cmdr read them back out of the archive.
/// Here it can't, so none go, not even when a delete names this compress.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_original_stays_when_cmdr_cant_open_the_archive() {
    for (name, _, _, read_limits) in each_limit() {
        let settings = Settings {
            read_limits,
            moves_originals: true,
            ..Settings::default()
        };
        let compress = Compress::start(name, settings).await;
        assert!(compress.asked().await.originals_stay, "the question says so");
        compress.answer(UnopenableArchiveAnswer::MakeAnyway).await;

        let events = Arc::new(CollectorEventSink::new());
        compress
            .engine
            .delete_files_start(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                vec![crate::testing::app_path_of(&compress.source.join("project"))],
                WriteOperationConfig {
                    packed_by: Some(compress.operation_id.to_string()),
                    ..WriteOperationConfig::default()
                },
                None,
                Initiator::User,
                None,
            )
            .await
            .expect("start the delete");
        wait_until_async(Duration::from_secs(20), "the delete to settle", || {
            !events.settled.lock_ignore_poison().is_empty()
        })
        .await;
        assert!(compress.originals_are_all_there(), "{name}");
    }
}

/// The names are checked before the question, so nobody says yes only to be turned down.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[cfg(unix)] // A Windows name can't hold a backslash.
async fn a_name_the_archive_cant_hold_is_refused_without_asking() {
    let engine = TestOperations::new();
    let volume = Arc::new(InMemoryVolume::new("Share").with_lane_key(unique_lane_id()));
    let app_path = crate::testing::app_path_buf;
    volume.create_directory(&app_path("/docs")).await.expect("a folder");
    volume
        .create_file(&app_path("/docs/x\\..\\..\\..\\y.txt"), b"notes")
        .await
        .expect("a file");
    let volume_id = unique_lane_id();
    engine
        .volumes()
        .register(&volume_id, Arc::clone(&volume) as Arc<dyn Volume>);
    let events = Arc::new(CollectorEventSink::new());
    engine
        .compress_start_leaving_out(
            Arc::clone(&events) as Arc<dyn OperationEventSink>,
            volume,
            vec![app_path("/docs")],
            app_path("/docs.zip"),
            volume_id,
            ConflictResolution::Overwrite,
            0,
            CompressSettings {
                read_limits: ReadLimits {
                    items: 1,
                    ..ReadLimits::default()
                },
                ..CompressSettings::default()
            },
            None,
            Initiator::User,
            OsJunkFiles::Include,
            None,
        )
        .await
        .expect("start compress");
    wait_until_async(Duration::from_secs(20), "the compress to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;
    assert!(events.unopenable_archives.lock_ignore_poison().is_empty());
    let errors = events.errors.lock_ignore_poison();
    assert!(
        matches!(errors[0].error, WriteOperationError::ArchiveEntryNameRefused { .. }),
        "{errors:?}"
    );
}

/// An archive Cmdr won't list is still held to its size and its number of entries, so one that
/// was cut short on the way never gets its name.
#[tokio::test]
async fn an_archive_cut_short_after_packing_is_refused_though_nobody_can_open_it() {
    use super::fresh_validate::{ReadBack, ReadsBackAs, validate_stage};

    let whole = zip_bytes(&[("docs/a.txt", b"a"), ("docs/b.txt", b"b")]);
    let volume: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("stage"));
    let check = |name: &'static str, entries| {
        let (volume, path) = (Arc::clone(&volume), crate::testing::app_path_buf(name));
        async move {
            let size = volume.get_metadata(&path).await.expect("stat").size.expect("a size");
            let expected = ReadsBackAs::EntryCount {
                entries,
                sevenz_memory_kib: 1024,
            };
            validate_stage(&volume, &path, size, size, expected, ReadBack::ZIP)
                .await
                .is_ok()
        }
    };
    for (name, bytes) in [("/whole.zip", &whole[..]), ("/cut.zip", &whole[..whole.len() - 1])] {
        volume
            .create_file(&crate::testing::app_path_buf(name), bytes)
            .await
            .expect("a stage");
    }
    assert!(check("/whole.zip", 2).await);
    assert!(!check("/whole.zip", 3).await, "an entry is missing");
    assert!(!check("/cut.zip", 2).await, "the end is missing");
}

/// What a Mac keeps beside a file's bytes, for a test on any system: the same few bytes for every
/// file and folder of the tree.
fn tagged(of_file: bool, at: bool) -> SidecarReaders {
    SidecarReaders {
        of_file: if of_file { |_| Some(b"tags".to_vec()) } else { |_| None },
        at: if at { |_| Some(b"tags".to_vec()) } else { |_| None },
    }
}

/// The sidecars' names when every item of the tree has one.
fn sidecar_name_bytes() -> usize {
    [
        "project/",
        "project/readme.txt",
        "project/empty.txt",
        "project/sub/",
        "project/sub/deep.txt",
    ]
    .iter()
    .map(|name| cmdr_archive::mutator::sidecar_entry_name(name).len())
    .sum()
}

fn path_bytes(path_bytes: usize) -> ReadLimits {
    ReadLimits {
        path_bytes,
        ..ReadLimits::default()
    }
}

/// An agent's compress of the tree, held to `limit` bytes of names.
async fn agents_zip(sidecars: SidecarReaders, limit: usize) -> Compress {
    let settings = Settings {
        read_limits: path_bytes(limit),
        sidecars,
        agent: true,
        ..Settings::default()
    };
    let compress = Compress::start("project.zip", settings).await;
    compress.settled().await;
    compress
}

/// Every name in the zip at `path`, the hidden ones with the rest.
fn all_names(path: &Path) -> Vec<String> {
    let file = std::fs::File::open(path).expect("the zip");
    let zip = ZipArchive::new(file).expect("a zip");
    zip.file_names()
        .map(|name| name.expect("a name").into_owned())
        .collect()
}

/// The reader counts the hidden names with the rest (#2309).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_zip_at_the_limit_with_its_hidden_entries_is_made_and_a_byte_less_refuses_it() {
    let limit = ZIP_NAME_BYTES + sidecar_name_bytes();

    let fits = agents_zip(tagged(true, true), limit).await;
    assert_eq!(
        fits.landed(),
        ["project.zip"],
        "{:?}",
        fits.events.errors.lock_ignore_poison()
    );
    let names = all_names(&fits.dest.join("project.zip"));
    assert_eq!(names.len(), 2 * (ITEMS - 1), "a hidden entry beside each");
    assert_eq!(names.iter().map(String::len).sum::<usize>(), limit);
    let deep = read_entry(&fits.dest.join("project.zip"), "project/sub/deep.txt");
    assert_eq!(deep.as_deref(), Some(&b"nested"[..]), "and Cmdr opens it");

    let over = agents_zip(tagged(true, true), limit - 1).await;
    let errors = over.events.errors.lock_ignore_poison();
    assert_too_big(
        errors.first().map(|event| event.error.clone()),
        ArchiveReadLimit::PathBytes,
        limit - 1,
    );
    assert_eq!((over.packed(), over.landed().len()), (false, 0), "known up front");
}

/// A file can gain a tag once the packing started. The compress stops there, not after the rest.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hidden_entries_that_turn_up_while_packing_stop_it_partway() {
    let over = agents_zip(tagged(true, false), ZIP_NAME_BYTES).await;
    let errors = over.events.errors.lock_ignore_poison();
    assert_too_big(
        errors.first().map(|event| event.error.clone()),
        ArchiveReadLimit::PathBytes,
        ZIP_NAME_BYTES,
    );
    assert!(over.packed());
    assert_eq!(over.landed(), [""; 0], "and leaves nothing behind");
    let packed = over.events.progress.lock_ignore_poison();
    let most = packed.iter().map(|event| event.files_done).max();
    assert!(most < Some(ITEMS - 1), "it stopped partway: {most:?}");
}

/// A person is asked, before the packing when it's known then and partway when it isn't. ❗ Either
/// way their originals stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_is_asked_about_hidden_entries_too() {
    for known_up_front in [true, false] {
        for yes in [true, false] {
            let settings = Settings {
                read_limits: path_bytes(ZIP_NAME_BYTES),
                sidecars: tagged(true, known_up_front),
                moves_originals: true,
                ..Settings::default()
            };
            let compress = Compress::start("project.zip", settings).await;
            let question = compress.question().await;
            assert_eq!(compress.packed(), !known_up_front);
            assert_eq!(
                compress.last_wait(),
                Some(TransferWaitReason::Conflict),
                "every window hears it waits for an answer"
            );
            assert_eq!(
                (
                    question.limit,
                    question.max,
                    question.can_make_zip,
                    question.originals_stay
                ),
                (ArchiveReadLimit::PathBytes, ZIP_NAME_BYTES as u64, false, true)
            );
            if !yes {
                compress.engine.cancel_write_operation(&compress.operation_id, false);
                compress.settled().await;
                assert_eq!(compress.events.cancelled.lock_ignore_poison().len(), 1);
                assert_eq!(compress.landed(), [""; 0], "nothing is left behind");
                continue;
            }
            let done = compress.answer(UnopenableArchiveAnswer::MakeAnyway).await;
            assert_eq!(done.asked_about_archive, Some(AskedAboutArchive::MadeAnyway));
            assert_eq!(compress.last_wait(), None, "and that it no longer does");
            assert_eq!(
                compress.events.unopenable_archives.lock_ignore_poison().len(),
                1,
                "one question, however many more turn up"
            );
            let hidden = if known_up_front { ITEMS - 1 } else { 3 };
            assert_eq!(
                all_names(&compress.dest.join("project.zip")).len(),
                ITEMS - 1 + hidden,
                "everything is in it"
            );
            let kept = compress
                .engine
                .stores()
                .packed_originals()
                .of(compress.operation_id.as_str());
            assert!(kept.is_none(), "nothing read it back, so every original stays");
        }
    }
}

/// Holds a check: the reader it asks about each file's tags doesn't answer until it's let go.
static CHECK_HELD: Mutex<Option<bool>> = Mutex::new(None);
static CHECK_LET_GO: Condvar = Condvar::new();

fn holds_the_check(_: &Path) -> Option<Vec<u8>> {
    let mut held = CHECK_HELD.lock_ignore_poison();
    held.get_or_insert(true);
    while *held == Some(true) {
        held = CHECK_LET_GO.wait(held).unwrap_or_else(|poisoned| poisoned.into_inner());
    }
    None
}

/// On a runtime with one thread, so a check that ran on it, or a cancel that waited for the
/// check, would leave this standing here (#2309).
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn cancel_ends_a_compress_at_once_while_its_check_is_held() {
    let settings = Settings {
        read_limits: path_bytes(ZIP_NAME_BYTES),
        sidecars: SidecarReaders {
            at: holds_the_check,
            ..tagged(false, false)
        },
        ..Settings::default()
    };
    let compress = Compress::start("project.zip", settings).await;
    wait_until_async(Duration::from_secs(20), "the check to be under way", || {
        CHECK_HELD.lock_ignore_poison().is_some()
    })
    .await;

    compress.engine.cancel_write_operation(&compress.operation_id, false);
    compress.settled().await;

    assert_eq!(*CHECK_HELD.lock_ignore_poison(), Some(true), "the check is still held");
    assert_eq!(compress.events.cancelled.lock_ignore_poison().len(), 1);
    assert!(compress.events.errors.lock_ignore_poison().is_empty());
    assert_eq!((compress.packed(), compress.landed().len()), (false, 0));
    *CHECK_HELD.lock_ignore_poison() = Some(false);
    CHECK_LET_GO.notify_all();
}

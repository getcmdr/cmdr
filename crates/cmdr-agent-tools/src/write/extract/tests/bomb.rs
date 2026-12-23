//! A bomb's shape and `force`, through the tool's own door.

use super::*;

/// A destination that reports `free_mib` free, with the archive `name` (`bytes`, `format`) routed on
/// disk, and the extract request for it. The engine and the scratch folder stay alive in the rig.
struct MemRig {
    host: Host,
    sink: Arc<cmdr_operations::testing::CollectorEventSink>,
    mem: Arc<InMemoryVolume>,
    archive: std::path::PathBuf,
    _engine: cmdr_operations::testing::TestOperations,
    _dir: tempfile::TempDir,
}

async fn mem_rig(free_mib: u64, name: &str, bytes: &[u8], format: ArchiveFormat) -> MemRig {
    use cmdr_operations::host::OperationEventSink;
    use cmdr_operations::testing::{CollectorEventSink, TestOperations};

    let sink = Arc::new(CollectorEventSink::new());
    let factory_sink = sink.clone();
    let engine = TestOperations::with(|builder| {
        builder.operation_sinks(Box::new(move || factory_sink.clone() as Arc<dyn OperationEventSink>))
    });
    engine.register_local_root();
    let mem = Arc::new(InMemoryVolume::new("mem").with_space_info(1 << 40, free_mib << 20));
    mem.create_directory(cmdr_fs::app_path::AppPath::from_normalized("/dest").expect("canonical"))
        .await
        .expect("seed");
    engine.volumes().register("mem", Arc::clone(&mem) as Arc<dyn Volume>);
    let host = crate::write::host_tests::write_host_gated(
        &engine,
        vec![
            crate::write::host_tests::local_fact("root", "/", true),
            crate::write::host_tests::local_fact("mem", "/", true),
        ],
        None,
        Some(Arc::new(crate::write::host_tests::FsGate::default()) as Arc<dyn crate::host::ContentGate>),
    );
    let dir = tempfile::tempdir().expect("a scratch folder");
    let archive = dir.path().canonicalize().expect("real").join(name);
    std::fs::write(&archive, bytes).expect("seed");
    let at = app_text::parse(&archive.to_string_lossy()).expect("an app path");
    let parent: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("parent").with_local_fs_access());
    engine.volumes().route(
        &at,
        RoutedKind::Archive,
        Arc::new(ArchiveVolume::new_at(
            parent,
            at.clone(),
            format,
            VolumeHost::detached(),
        )),
    );
    MemRig {
        host,
        sink,
        mem,
        archive,
        _engine: engine,
        _dir: dir,
    }
}

impl MemRig {
    fn request(&self, force: bool) -> ExtractRequest {
        serde_json::from_value(json!({
            "path": self.archive.to_string_lossy(),
            "volumeId": "root",
            "destination": "/dest",
            "destinationVolumeId": "mem",
            "force": force,
        }))
        .expect("a request")
    }

    /// Run the extract under `limits`, wait for it to settle, and say whether anything landed.
    async fn lands(&self, force: bool, limits: Limits) -> bool {
        extract_under(&self.host, &agent_call(), &self.request(force), limits)
            .await
            .map_err(|_| ())
            .expect("it starts");
        cmdr_fs::testing::wait_until_async(std::time::Duration::from_secs(10), "the extract to settle", || {
            !self.sink.settled.lock().expect("no poison").is_empty()
        })
        .await;
        !self
            .mem
            .list_directory(
                cmdr_fs::app_path::AppPath::from_normalized("/dest").expect("canonical"),
                None,
            )
            .await
            .expect("a listing")
            .is_empty()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bomb_is_held_to_the_destinations_free_space_less_the_margin() {
    // Two destinations that report their room: 3 MiB free (budget 2 MiB after a 1 MiB margin) and
    // 100 MiB free. The same 8 MiB bomb stops on the first and lands whole on the second.
    let gz = ArchiveFormat::Compressed(cmdr_fs::archive_format::Compression::Gzip);
    for (free_mib, lands) in [(3u64, false), (100, true)] {
        let rig = mem_rig(free_mib, "bomb.gz", &bomb(8), gz).await;
        let limits = Limits {
            top_level: 10,
            entries: 100,
            bytes: 1 << 40,
            margin: 1 << 20,
            bomb_floor: shape::FLOOR,
        };
        assert_eq!(rig.lands(false, limits).await, lands, "{free_mib} MiB free");
    }
}

// ============================================================================
// A bomb's shape, judged before a byte lands
// ============================================================================

const MIB: usize = 1024 * 1024;

/// A zip whose one entry declares `mib` MiB and packs to about 1,000 times less: deflate's ceiling.
fn zeros_zip(mib: usize) -> Vec<u8> {
    build_zip(&[deflated("zeros.bin", vec![0u8; mib * MIB])])
}

/// A zip of two entries whose central records both point at the first one's local header.
fn overlapping_zip() -> Vec<u8> {
    let mut zip = build_zip(&[stored("a.txt", "aaaa"), stored("b.txt", "bbbb")]);
    let central: Vec<usize> = zip
        .windows(4)
        .enumerate()
        .filter(|(_, w)| *w == b"PK\x01\x02")
        .map(|(at, _)| at)
        .collect();
    assert_eq!(central.len(), 2);
    // The local header offset sits 42 bytes into a central record: the first entry is at 0.
    zip[central[1] + 42..central[1] + 46].copy_from_slice(&[0, 0, 0, 0]);
    zip
}

fn looks_like_bomb(failure: &Failure<ExtractRefusal>) -> Option<Sign> {
    match failure {
        Failure::Tool(ExtractRefusal::Extract(ExtractOnly::LooksLikeBomb { sign, .. })) => Some(*sign),
        _ => None,
    }
}

/// Bytes that don't compress (a photo's, or an archive's own).
fn noise(len: usize, salt: u32) -> Vec<u8> {
    (0..len as u32)
        .map(|n| (n.wrapping_add(salt).wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_high_ratio_archive_refuses_before_anything_starts_and_says_what_it_declares() {
    let rig = rig();
    rig.dir("out");
    let zip = rig.zip("zeros.zip", &zeros_zip(80));
    let (_, token, data) = refused(extract(&rig, &rig.extract(&zip, "out")).await);
    assert_eq!(token, "looksLikeBomb", "{data}");
    assert_eq!(data["sign"], "entryRatio", "{data}");
    let request: ExtractRequest = serde_json::from_value(rig.extract(&zip, "out")).expect("a request");
    let message = list(&rig.host, &request, LIMITS).await.err().expect("refuses");
    let Failure::Tool(refusal) = message else {
        panic!("a refusal")
    };
    let message = refusal.message();
    assert!(
        message.contains("80.0 MiB") && message.contains("force: true"),
        "{message}"
    );
    assert!(!rig.started());
    assert!(names_in(&rig.root.join("out")).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_whole_archives_ratio_counts_when_no_one_entry_trips() {
    // Eight entries of 1 MiB zeros: each under the 4 MiB floor, 8 MiB together at 1,000 to 1.
    let rig = rig();
    rig.dir("out");
    let files: Vec<_> = (0..8).map(|n| deflated(format!("z{n}.bin"), vec![0u8; MIB])).collect();
    let zip = rig.zip("many.zip", &build_zip(&files));
    let request: ExtractRequest = serde_json::from_value(rig.extract(&zip, "out")).expect("a request");
    let floor = Limits {
        bomb_floor: 4 * MIB as u64,
        ..LIMITS
    };
    let refusal = list(&rig.host, &request, floor).await.err().expect("refuses");
    assert_eq!(looks_like_bomb(&refusal), Some(Sign::Ratio), "{refusal:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlapping_entries_refuse_whatever_their_ratio() {
    let rig = rig();
    rig.dir("out");
    let zip = rig.zip("quine.zip", &overlapping_zip());
    let request: ExtractRequest = serde_json::from_value(rig.extract(&zip, "out")).expect("a request");
    let refusal = list(&rig.host, &request, LIMITS).await.err().expect("refuses");
    assert_eq!(looks_like_bomb(&refusal), Some(Sign::Overlap), "{refusal:?}");
    // The control: the same two entries, honestly laid out, are fine.
    let honest = rig.zip(
        "honest.zip",
        &build_zip(&[stored("a.txt", "aaaa"), stored("b.txt", "bbbb")]),
    );
    let request: ExtractRequest = serde_json::from_value(rig.extract(&honest, "out")).expect("a request");
    assert!(list(&rig.host, &request, LIMITS).await.is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_nested_archive_made_of_repetition_refuses_and_a_real_one_does_not() {
    let rig = rig();
    rig.dir("out");
    let repeated = rig.zip("layers.zip", &build_zip(&[deflated("inner.zip", vec![7u8; 64 * 1024])]));
    let request: ExtractRequest = serde_json::from_value(rig.extract(&repeated, "out")).expect("a request");
    let refusal = list(&rig.host, &request, LIMITS).await.err().expect("refuses");
    assert_eq!(looks_like_bomb(&refusal), Some(Sign::NestedArchive), "{refusal:?}");
    // A nested archive is already packed: it sits near 1 to 1.
    let real = rig.zip("real.zip", &build_zip(&[stored("inner.zip", noise(64 * 1024, 1))]));
    let request: ExtractRequest = serde_json::from_value(rig.extract(&real, "out")).expect("a request");
    assert!(list(&rig.host, &request, LIMITS).await.is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_archives_are_never_flagged() {
    // Photos past the 64 MiB floor at 1 to 1 (stored), plain text, and a nested archive near 1 to 1.
    // The 13-to-1 log and the other real-data ratios are pinned in `shape.rs` (deflating 70 MiB of
    // log here would only slow the suite).
    let rig = rig();
    rig.dir("out");
    let photo = noise(MIB, 1);
    let files = vec![
        stored("a.jpg", photo.repeat(40)),
        stored("b.jpg", photo.repeat(30)),
        deflated("notes.txt", "some plain text, ".repeat(2000)),
        stored("inner.zip", noise(64 * 1024, 3)),
    ];
    let zip = rig.zip("normal.zip", &build_zip(&files));
    let request: ExtractRequest = serde_json::from_value(rig.extract(&zip, "out")).expect("a request");
    let listed = list(&rig.host, &request, LIMITS).await;
    assert!(listed.is_ok(), "{:?}", listed.err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn force_extracts_a_flagged_archive_but_never_past_the_destinations_free_space() {
    let limits = Limits {
        top_level: 10,
        entries: 100,
        bytes: 1 << 40,
        margin: 1 << 20,
        bomb_floor: MIB as u64,
    };
    // Refused as it is, whatever the room.
    let rig = mem_rig(500, "zeros.zip", &zeros_zip(4), ArchiveFormat::Zip).await;
    let refusal = extract_under(&rig.host, &agent_call(), &rig.request(false), limits)
        .await
        .err()
        .expect("refuses");
    assert_eq!(looks_like_bomb(&refusal), Some(Sign::EntryRatio), "{refusal:?}");
    // Forced, with room (4 MiB under 500 MiB free): it lands.
    assert!(rig.lands(true, limits).await, "forced, with room");
    // Forced, on 3 MiB free (a 2 MiB budget): the real-byte stop holds and nothing lands.
    let tight = mem_rig(3, "zeros.zip", &zeros_zip(4), ArchiveFormat::Zip).await;
    assert!(!tight.lands(true, limits).await, "forced, no room");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn force_lifts_the_size_limits_and_still_answers_to_the_gate() {
    let rig = rig();
    rig.dir("out");
    rig.dir("home/.ssh");
    let zip = rig.zip("wide.zip", &build_zip(&[stored("a.txt", "a"), stored("b.txt", "b")]));
    let small = Limits {
        top_level: 1,
        entries: 1,
        bytes: 1,
        margin: 0,
        bomb_floor: shape::FLOOR,
    };
    let plain: ExtractRequest = serde_json::from_value(rig.extract(&zip, "out")).expect("a request");
    assert!(list(&rig.host, &plain, small).await.is_err());
    let forced: ExtractRequest =
        serde_json::from_value(json!({ "path": zip, "destination": rig.path("out"), "force": true }))
            .expect("a request");
    assert!(list(&rig.host, &forced, small).await.is_ok(), "force lifts the limits");
    // The gate is not the shape check's to skip.
    let params = json!({ "path": zip, "destination": rig.path("home/.ssh"), "force": true });
    let (_, token, _) = refused(extract(&rig, &params).await);
    assert_eq!(token, "writeProtected");
    assert!(!rig.started());
}

/// A tar's hard links each land a whole copy, so each counts at its file's size.
/// One link to a big file is an ordinary backup, never a bomb's shape by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn many_hard_links_to_one_big_file_count_in_full_against_the_size_limit() {
    let rig = rig();
    rig.dir("out");
    let big = "x".repeat(MIB);
    let names: Vec<String> = (0..9).map(|n| format!("d/{n}")).collect();
    let mut members = vec![Member::File("d/file", &big)];
    members.extend(names.iter().map(|name| Member::HardLink(name, "d/file")));
    let tar = rig.archive("links.tar", &tar_of(&members), ArchiveFormat::Tar(TarCodec::Plain));
    let request: ExtractRequest = serde_json::from_value(rig.extract(&tar, "out")).expect("a request");
    let limits = |bytes| Limits {
        bytes,
        bomb_floor: MIB as u64,
        ..LIMITS
    };

    let ten = 10 * MIB as u64;
    let refusal = list(&rig.host, &request, limits(ten - 1)).await.err().expect("refuses");
    assert!(
        matches!(
            refusal,
            Failure::Tool(ExtractRefusal::Extract(ExtractOnly::TooLarge { .. }))
        ),
        "{refusal:?}"
    );
    let listed = list(&rig.host, &request, limits(ten)).await;
    assert!(listed.is_ok(), "{:?}", listed.err());
}

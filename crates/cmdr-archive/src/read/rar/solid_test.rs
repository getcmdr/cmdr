//! Solid groups: what a solid read decodes (and refuses), that a folder copy
//! decodes each group once, that dropping the reader mid-prefix stops the
//! decode, and links into a group. Every member's bytes against its golden is
//! `golden_test.rs`'s job; this pins the mechanics around them.

use std::ops::Range;
use std::sync::Arc;

use cmdr_fs::rt::Runtime;
use jiff::tz::TimeZone;

use super::super::error::ArchiveError;
use super::super::format::ArchiveFormat;
use super::super::gated_source::GatedSource;
use super::super::index::ArchiveIndex;
use super::super::source::{ArchiveByteSource, BytesSource};
use super::checksum::Expected;
use super::decode_test::Recording;
use super::entry::{Encryption, Entry, Kind, Method};
use super::golden::{all_goldens, fixture_bytes, sha256_hex};
use super::read::{Plan, plan};

/// A RAR 5 compression-information vint: method 3, a 4 MiB dictionary (N = 5).
const RAR5_INFO: u64 = (3 << 7) | (5 << 10);

/// A compressed regular file of `size` bytes, opening its own group.
fn file(size: Option<u64>) -> Entry {
    Entry {
        name: "a.txt".into(),
        kind: Kind::File,
        link_target: None,
        size,
        segments: vec![super::entry::Segment::first(0, 0, 0)],
        packed_size: 10,
        method: Method::Rar5(RAR5_INFO),
        group_start: None,
        encryption: None,
        split_after: false,
        checksums: Expected::default(),
        modified: None,
        mode: None,
    }
}

/// `entries`, each regular file a member of the group the first one opens (as
/// the walk records it); a directory in between belongs to none.
fn group(mut entries: Vec<Entry>) -> Vec<Entry> {
    for entry in &mut entries {
        entry.group_start = (entry.kind == Kind::File).then_some(0);
    }
    entries
}

fn dir() -> Entry {
    Entry {
        kind: Kind::Dir,
        ..file(None)
    }
}

#[test]
fn a_solid_read_decodes_its_group_from_the_start_skipping_entries_with_no_data() {
    let entries = group(vec![file(Some(5)), dir(), file(Some(7)), file(Some(9))]);
    let Ok(Plan::Data { run, codec: Some(_) }) = plan(&entries, 3, false) else {
        panic!("a compressed plan");
    };
    assert_eq!(run, [0, 2, 3]);
    let Ok(Plan::Data { run, .. }) = plan(&entries, 0, false) else {
        panic!("a compressed plan");
    };
    assert_eq!(run, [0], "the group's first member decodes alone");
}

#[test]
fn a_solid_read_refuses_typed_what_its_prefix_holds() {
    let unsupported =
        |entries: &[Entry], index| matches!(plan(entries, index, false), Err(ArchiveError::Unsupported(_)));
    // Unknown size: there'd be no telling where the next member starts, and a
    // decoder with no size stops at the first member's last block. So it reads
    // only alone: as a group's first member, never behind or through one.
    let entries = group(vec![file(Some(5)), file(None), file(Some(9))]);
    assert!(unsupported(&entries, 2));
    assert!(unsupported(&entries, 1));
    assert!(plan(&entries, 0, false).is_ok());
    let opens_unknown = group(vec![file(None), file(Some(9))]);
    assert!(plan(&opens_unknown, 0, false).is_ok());
    assert!(unsupported(&opens_unknown, 1));
    // Encrypted stored data is padded to a whole AES block, and with no size
    // there's no telling the file's end from the padding.
    let mut stored = file(None);
    (stored.method, stored.packed_size, stored.group_start) = (Method::Stored, 16, Some(0));
    stored.encryption = Some(Encryption::Rar4 {
        salt: Some([1; 8]),
        unp_ver: 29,
    });
    assert!(matches!(plan(&[stored], 0, true), Err(ArchiveError::Unsupported(_))));
    // An encrypted member before the target needs the password (the prompt),
    // or can't decrypt at all (RAR 2.0's cipher: never a prompt).
    let mut encrypted = file(Some(5));
    encrypted.packed_size = 16;
    encrypted.encryption = Some(Encryption::Rar4 {
        salt: Some([1; 8]),
        unp_ver: 29,
    });
    let behind_encrypted = group(vec![encrypted.clone(), file(Some(9))]);
    assert!(matches!(
        plan(&behind_encrypted, 1, false),
        Err(ArchiveError::Encrypted)
    ));
    assert!(plan(&behind_encrypted, 1, true).is_ok(), "with a password it decrypts");
    encrypted.encryption = Some(Encryption::Rar4 {
        salt: Some([1; 8]),
        unp_ver: 20,
    });
    assert!(unsupported(&group(vec![encrypted, file(Some(9))]), 1));
    // Split into the next volume before the target.
    let mut split = file(Some(5));
    split.split_after = true;
    assert!(unsupported(&group(vec![split, file(Some(9))]), 1));
    // A stored member, and RAR 2 data (compcol's `rar2` has no solid mode).
    let mut stored = file(Some(10));
    stored.method = Method::Stored;
    assert!(unsupported(&group(vec![stored, file(Some(9))]), 1));
    let rar2 = |size| File4 { size, unp_ver: 20 }.entry();
    assert!(unsupported(&group(vec![rar2(5), rar2(9)]), 1));
    assert!(
        plan(&group(vec![rar2(5)]), 0, false).is_ok(),
        "a lone RAR 2 entry decodes"
    );
    // A solid member with nothing before it to continue.
    let mut orphan = vec![file(Some(5))];
    orphan[0].group_start = None;
    assert!(matches!(plan(&orphan, 0, false), Err(ArchiveError::Corrupt(_))));
}

/// A RAR 4 compressed regular file.
struct File4 {
    size: u64,
    unp_ver: u8,
}

impl File4 {
    fn entry(self) -> Entry {
        Entry {
            method: Method::Rar4 { unp_ver: self.unp_ver },
            ..file(Some(self.size))
        }
    }
}

fn index_over(source: &Arc<dyn ArchiveByteSource>) -> ArchiveIndex {
    ArchiveIndex::parse(Arc::clone(source), ArchiveFormat::Rar, None).expect("parse")
}

async fn read_all(index: &ArchiveIndex, source: Arc<dyn ArchiveByteSource>, path: &str) -> Vec<u8> {
    let mut reader = index.open_read(path, source, None, &Runtime::current()).expect("open");
    let mut out = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        out.extend_from_slice(&chunk.expect("chunk"));
    }
    out
}

/// The golden's content hash for `path` in `fixture`.
fn golden_sha(fixture: &str, path: &str) -> String {
    let golden = all_goldens()
        .into_iter()
        .find(|g| g.fixture == fixture)
        .expect("the golden");
    let entry = golden.entries.iter().rfind(|e| e.path == path).expect("the entry");
    entry.sha256.clone().expect("content")
}

/// The last, a middle, and the first member read in that order (each from its
/// group's start), in RAR 5, RAR 5 with a new group every two files, and RAR 4.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn solid_members_read_in_any_order() {
    for fixture in ["cmdr5_solid.rar", "cmdr5_solid_groups.rar", "cmdr4_solid.rar"] {
        let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(fixture_bytes(fixture)));
        let index = index_over(&source);
        for path in ["story.txt", "notes.txt", "docs/extra.txt"] {
            let bytes = read_all(&index, Arc::clone(&source), path).await;
            assert_eq!(sha256_hex(&bytes), golden_sha(fixture, path), "{fixture}: {path}");
        }
    }
}

/// A folder copy of a whole solid archive decodes the group ONCE: every packed
/// byte of it is read exactly once, however many members it delivers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_solid_folder_copy_decodes_its_group_once() {
    for fixture in ["cmdr5_solid.rar", "cmdr4_solid.rar", "cmdr5_solid_groups.rar"] {
        let bytes = fixture_bytes(fixture);
        let (_, parsed) = super::parse_in(&BytesSource::new(bytes.clone()), "", &TimeZone::UTC, None).expect("parse");
        let packed: u64 = parsed.entries().iter().map(|e| e.packed_size).sum();
        let recording = Arc::new(Recording::new(bytes));
        let source: Arc<dyn ArchiveByteSource> = Arc::clone(&recording) as _;
        let index = index_over(&source);
        recording.clear();
        let mut extract = index.open_subtree_extract("", source, None, &Runtime::current());
        let mut members = 0;
        while let Some(member) = extract.next_member().await.expect("member") {
            let mut out = Vec::new();
            while let Some(chunk) = extract.next_chunk().await.expect("chunk") {
                out.extend_from_slice(&chunk);
            }
            assert_eq!(sha256_hex(&out), golden_sha(fixture, &member.inner_path));
            members += 1;
        }
        assert_eq!(members, 6, "{fixture}");
        let read: u64 = recording.ranges().iter().map(|r| r.end - r.start).sum();
        assert_eq!(read, packed, "{fixture}: each packed byte read once");
    }
}

/// Several FILES picked out of a solid group (a multi-file selection, not a
/// folder) read through one pass decode the group once: every packed byte up to
/// the last wanted member is read once, where reading each file alone re-decodes
/// the group's prefix per file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_of_solid_files_decodes_their_group_once_where_single_reads_repeat_its_prefix() {
    let bytes = fixture_bytes("cmdr5_solid.rar");
    let (_, parsed) = super::parse_in(&BytesSource::new(bytes.clone()), "", &TimeZone::UTC, None).expect("parse");
    let files: Vec<&Entry> = parsed.entries().iter().filter(|e| e.kind == Kind::File).collect();
    assert!(files.len() >= 4, "a group worth batching");
    let wanted: Vec<&str> = files.iter().map(|e| e.name.as_str()).collect();
    let packed: u64 = files.iter().map(|e| e.packed_size).sum();
    let recording = Arc::new(Recording::new(bytes));
    let source: Arc<dyn ArchiveByteSource> = Arc::clone(&recording) as _;
    let index = index_over(&source);
    let read_bytes = |recording: &Recording| recording.ranges().iter().map(|r| r.end - r.start).sum::<u64>();

    recording.clear();
    let mut extract = index.open_members_extract(&wanted, Arc::clone(&source), None, &Runtime::current());
    let mut served = 0;
    while let Some(member) = extract.next_member().await.expect("member") {
        let mut out = Vec::new();
        while let Some(chunk) = extract.next_chunk().await.expect("chunk") {
            out.extend_from_slice(&chunk);
        }
        assert_eq!(sha256_hex(&out), golden_sha("cmdr5_solid.rar", &member.inner_path));
        served += 1;
    }
    assert_eq!(served, wanted.len());
    assert_eq!(read_bytes(&recording), packed, "one pass: each packed byte read once");
    // A decode starts at its group's first member, so a group's decodes are the
    // reads of that member's first byte.
    assert_eq!(group_decodes(&recording, &files), 1, "one decode of the group");

    recording.clear();
    for name in &wanted {
        let mut reader = index
            .open_read(name, Arc::clone(&source), None, &Runtime::current())
            .expect("open");
        while let Some(chunk) = reader.next_chunk().await {
            chunk.expect("chunk");
        }
    }
    let members_in_group = files.iter().filter(|e| e.group_start == files[0].group_start).count();
    assert_eq!(
        group_decodes(&recording, &files),
        members_in_group,
        "one by one, every member of the group decodes it from its start again"
    );
    assert!(read_bytes(&recording) > packed);
}

/// How many decodes started at `files[0]`, its group's first member.
fn group_decodes(recording: &Recording, files: &[&Entry]) -> usize {
    let start = files[0].segments[0].offset;
    recording.ranges().iter().filter(|r| r.start == start).count()
}

/// A folder copy of one member near a solid group's END decodes through it and
/// stops: nothing past it is read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_solid_folder_copy_stops_at_its_last_wanted_member() {
    let bytes = fixture_bytes("cmdr5_solid.rar");
    let (_, parsed) = super::parse_in(&BytesSource::new(bytes.clone()), "", &TimeZone::UTC, None).expect("parse");
    let story = parsed.entries().iter().find(|e| e.name == "story.txt").expect("story");
    let story_start = story.segments[0].offset;
    let recording = Arc::new(Recording::new(bytes));
    let source: Arc<dyn ArchiveByteSource> = Arc::clone(&recording) as _;
    let index = index_over(&source);
    recording.clear();
    let mut extract = index.open_subtree_extract("notes.txt", source, None, &Runtime::current());
    let member = extract.next_member().await.expect("member").expect("one");
    let mut out = Vec::new();
    while let Some(chunk) = extract.next_chunk().await.expect("chunk") {
        out.extend_from_slice(&chunk);
    }
    assert_eq!(sha256_hex(&out), golden_sha("cmdr5_solid.rar", &member.inner_path));
    assert!(extract.next_member().await.expect("end").is_none());
    assert!(
        recording.ranges().iter().all(|r| r.end <= story_start),
        "story.txt, after notes.txt, stayed unread"
    );
}

/// `cmdr5_solid_prefix.rar`: 8 MB of `big_notes.txt` (40 KB packed) ahead of
/// `want/notes.txt` in one solid group. The gate holds the producer's first read
/// of the group's data, before it decodes anything.
fn gated_prefix() -> (
    ArchiveIndex,
    Arc<dyn ArchiveByteSource>,
    super::super::gated_source::Gate,
    Range<u64>,
) {
    let bytes = fixture_bytes("cmdr5_solid_prefix.rar");
    let (_, parsed) = super::parse_in(&BytesSource::new(bytes.clone()), "", &TimeZone::UTC, None).expect("parse");
    let at = |name: &str| parsed.entries().iter().find(|e| e.name == name).expect("entry").clone();
    let (big, wanted) = (at("big_notes.txt"), at("want/notes.txt"));
    let wanted_data = wanted.segments[0].offset..wanted.segments[0].offset + wanted.packed_size;
    let index = index_over(&(Arc::new(BytesSource::new(bytes.clone())) as _));
    let (source, gate) = GatedSource::with_gate(bytes, big.segments[0].offset);
    (index, source, gate, wanted_data)
}

/// Closing F3 while a solid prefix decodes stops the decode: discarding sends
/// nothing, so only the per-chunk channel check catches it, and without it the
/// producer would decode all 8 MB and read the wanted member's data.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropping_a_solid_read_mid_prefix_stops_the_decode() {
    let (index, source, gate, wanted_data) = gated_prefix();
    let reader = index
        .open_read("want/notes.txt", source, None, &Runtime::current())
        .expect("open");
    gate.drop_at_gate(|| drop(reader));
    let late: Vec<_> = gate
        .ranges_after_open()
        .into_iter()
        .filter(|r| r.start < wanted_data.end && wanted_data.start < r.end)
        .collect();
    assert!(late.is_empty(), "the wanted member's data was read: {late:?}");
}

/// A hard link whose target is a solid group's later member reads the target's
/// bytes, alone and in a folder copy (after the pass, re-decoding the group).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hard_link_into_a_solid_group_reads_its_target() {
    let fixture = "cmdr5_solid_links.rar";
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(fixture_bytes(fixture)));
    let index = index_over(&source);
    let story = golden_sha(fixture, "story.txt");
    assert_eq!(
        sha256_hex(&read_all(&index, Arc::clone(&source), "twin/up.txt").await),
        story
    );
    let mut extract = index.open_subtree_extract("", source, None, &Runtime::current());
    let mut order = Vec::new();
    while let Some(member) = extract.next_member().await.expect("member") {
        let mut out = Vec::new();
        while let Some(chunk) = extract.next_chunk().await.expect("chunk") {
            out.extend_from_slice(&chunk);
        }
        assert_eq!(sha256_hex(&out), golden_sha(fixture, &member.inner_path));
        order.push(member.inner_path);
    }
    assert_eq!(order, ["notes.txt", "story.txt", "twin/up.txt"]);
}

/// A wanted member's stream ends once its own checksum passed, ❌ never when
/// the NEXT wanted one starts: a member decoded and dropped in between fails on
/// the extract (the next `next_member`), never on the finished file before it,
/// whose bytes were fine. Here `docs/guide.txt` (unwanted) is damaged between
/// the wanted `docs/extra.txt` and `story.txt`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_damaged_member_dropped_between_two_wanted_ones_fails_the_extract_not_the_file_before_it() {
    let mut bytes = fixture_bytes("cmdr5_solid.rar");
    let (_, parsed) = super::parse_in(&BytesSource::new(bytes.clone()), "", &TimeZone::UTC, None).expect("parse");
    let guide = parsed
        .entries()
        .iter()
        .find(|e| e.name == "docs/guide.txt")
        .expect("guide");
    let at = guide.segments[0].offset as usize;
    bytes[at..at + guide.packed_size as usize].fill(0xff);
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(bytes));
    let index = index_over(&source);
    let mut extract = index.open_members_extract(&["docs/extra.txt", "story.txt"], source, None, &Runtime::current());
    let first = extract.next_member().await.expect("the first member").expect("one");
    assert_eq!(first.inner_path, "docs/extra.txt");
    let mut out = Vec::new();
    while let Some(chunk) = extract.next_chunk().await.expect("the first member's bytes were fine") {
        out.extend_from_slice(&chunk);
    }
    assert_eq!(sha256_hex(&out), golden_sha("cmdr5_solid.rar", "docs/extra.txt"));
    assert!(
        matches!(extract.next_member().await, Err(ArchiveError::Corrupt(_))),
        "the damage fails the extract"
    );
}

/// A wanted member the consumer moves past unread (a file skipped on a
/// conflict) is let go of: outside a solid group the producer stops reading it
/// and seeks to the next one, so skipping 8 MiB reads a few chunks of it, ❌
/// never all of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_passed_unread_outside_a_solid_group_is_seeked_past() {
    use super::test_builder::{Builder, File};

    let big: Vec<u8> = (0..8u32 << 20).map(|i| (i % 251) as u8).collect();
    let bytes = Builder::new()
        .file(&File::stored("big.bin", &big))
        .file(&File::stored("small.txt", b"small"))
        .end()
        .build();
    let recording = Arc::new(Recording::new(bytes));
    let source: Arc<dyn ArchiveByteSource> = Arc::clone(&recording) as _;
    let index = index_over(&source);
    recording.clear();
    let mut extract = index.open_members_extract(&["big.bin", "small.txt"], source, None, &Runtime::current());
    let first = extract.next_member().await.expect("member").expect("big");
    assert_eq!(first.inner_path, "big.bin");
    let second = extract.next_member().await.expect("member").expect("small");
    assert_eq!(second.inner_path, "small.txt");
    let mut out = Vec::new();
    while let Some(chunk) = extract.next_chunk().await.expect("chunk") {
        out.extend_from_slice(&chunk);
    }
    assert_eq!(out, b"small");
    let read: u64 = recording.ranges().iter().map(|r| r.end - r.start).sum();
    assert!(read < 2 << 20, "the skipped member was read whole; bytes read: {read}");
}

/// Decoding a solid prefix nobody wants hands the consumer one `Draining` step
/// per dropped chunk (8 MB of `big_notes.txt` is 62 of them), so a copy can
/// stop or park between chunks of an unavoidable drain, ❌ never only once the
/// next wanted member arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_solid_prefix_drains_one_step_per_chunk() {
    use super::super::extract::ExtractStep;

    let source = super::golden::fixture_source("cmdr5_solid_prefix.rar");
    let index = index_over(&source);
    let mut extract = index.open_subtree_extract("want", source, None, &Runtime::current());
    let mut drained = 0;
    let member = loop {
        match extract.advance().await.expect("a step") {
            ExtractStep::Draining => drained += 1,
            ExtractStep::Member(member) => break member,
            ExtractStep::Done => panic!("the wanted member never came"),
        }
    };
    assert_eq!(member.inner_path, "want/notes.txt");
    assert_eq!(drained, 62, "one step per dropped 128 KiB chunk");
}

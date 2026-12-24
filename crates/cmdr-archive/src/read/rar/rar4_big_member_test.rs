//! Compressed RAR 4 members of any packed size: what a read holds in memory
//! (measured with `name_memory_test.rs`'s counting allocator), the limit on the
//! PPMd model a member may ask for, and that a read stops soon after nobody wants
//! it. The members are made at run time (`rar3_streams.rs`).

use std::cell::Cell;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use cmdr_fs::rt::Runtime;
use cmdr_fs::testing::alloc_count::{HeapUse, heap_during};

use super::super::error::ArchiveError;
use super::super::format::{ArchiveFormat, RAR3_PPMD_MEMORY_LIMIT};
use super::super::gated_source::{GatedSource, incompressible};
use super::super::index::ArchiveIndex;
use super::super::source::{ArchiveByteSource, BytesSource};
use super::decode::{Codec, Unpacker};
use super::rar3_streams::{
    Repeating, RepeatingRar, lz_block_before_another, lz_empty_blocks, lz_literals, lz_long_run, ppmd_blocks,
    ppmd_header, ppmd_models,
};
use super::test_builder::{Builder4, File4};

const MIB: u64 = 1024 * 1024;
/// What a RAR 4 read holds beside its PPMd model: compcol's 4 MiB dictionary and
/// about as much output, half that again while its buffers grow, and our own feed
/// and chunks.
const BESIDE_THE_MODEL: u64 = 13 * MIB;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .build()
        .expect("a runtime")
}

/// Reads the last of `members` to its end, through its whole solid group when
/// `solid`: the bytes it unpacked to (their checksum verified by the read), and the
/// heap the read took.
fn read_last(members: &[Repeating], solid: bool) -> (Result<u64, ArchiveError>, HeapUse) {
    let path = format!("m{}", members.len() - 1);
    read(Arc::new(RepeatingRar::new(members, solid)), &path)
}

fn read(source: Arc<dyn ArchiveByteSource>, path: &str) -> (Result<u64, ArchiveError>, HeapUse) {
    let index = ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::Rar, None).expect("parse");
    let runtime = runtime();
    heap_during(|| {
        runtime.block_on(async {
            let mut reader = index.open_read(path, source, None, &Runtime::current())?;
            while let Some(chunk) = reader.next_chunk().await {
                chunk?;
            }
            Ok(reader.bytes_read())
        })
    })
}

/// An archive of one compressed member `m` of these packed bytes, claiming to
/// unpack to `size` bytes.
fn one_member(packed: &[u8], size: u32) -> Vec<u8> {
    let mut file = File4::stored("m", packed);
    file.method = 0x33;
    file.unpacked = Some((size, 0));
    Builder4::new().file(&file).end().build()
}

fn read_one(packed: &[u8], size: u32) -> (Result<u64, ArchiveError>, HeapUse) {
    read(Arc::new(BytesSource::new(one_member(packed, size))), "m")
}

/// `len` letters `a` to `p` at random: they pack to half their size, and a PPMd model
/// of 16 letters decodes several times faster than one of every byte.
fn letters(len: usize) -> Vec<u8> {
    let mut data = incompressible(len, 7);
    data.iter_mut().for_each(|byte| *byte = b'a' + (*byte & 15));
    data
}

/// Reads the last of `members`, which hold more packed bytes than the read may
/// take memory.
fn assert_never_held_whole(members: &[Repeating], model: u64) {
    let (read, used) = read_last(members, members.len() > 1);
    let read = read.expect("reads");
    assert!(read > 8 * MIB, "unpacked only {read}");
    assert!(used.peak < (model + BESIDE_THE_MODEL) as i64, "{used:?}");
}

#[test]
fn a_big_lz_member_is_never_held_whole() {
    let data = letters(64 * 1024);
    let member = || lz_literals(&data, 24 * MIB);
    assert_never_held_whole(&[member()], 0);
    assert_never_held_whole(&[member(), member()], 0);
}

#[test]
fn a_big_ppmd_member_is_never_held_whole() {
    let data = letters(64 * 1024);
    assert_never_held_whole(&[ppmd_blocks(&data, 1, 10 * MIB)], MIB);
}

#[test]
fn a_big_ppmd_member_of_a_solid_group_is_never_held_whole() {
    let data = letters(64 * 1024);
    let member = || ppmd_blocks(&data, 1, 8 * MIB);
    assert_never_held_whole(&[member(), member()], MIB);
}

/// No packed size refuses a member: this one's header says 4 GiB.
#[test]
fn a_member_of_any_packed_size_opens() {
    let mut file = File4::stored("m", b"x");
    file.method = 0x33;
    file.pack_size = Some(u32::MAX);
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(Builder4::new().file(&file).build()));
    let index = ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::Rar, None).expect("parse");
    let runtime = runtime();
    let _in_runtime = runtime.enter();
    assert!(index.open_read("m", source, None, &Runtime::current()).is_ok());
}

/// The biggest model any `rar` writes reads.
#[test]
fn a_ppmd_model_at_the_limit_reads() {
    let mebibytes = (RAR3_PPMD_MEMORY_LIMIT >> 20) as u32;
    let (read, used) = read_last(&[ppmd_blocks(b"some text, ", mebibytes, 1)], false);
    assert_eq!(read.expect("reads"), 22);
    let limit = RAR3_PPMD_MEMORY_LIMIT as i64;
    // Both blocks start a model, the second never beside the last one.
    assert!(
        (limit..limit + BESIDE_THE_MODEL as i64).contains(&used.peak),
        "{used:?}"
    );
}

/// A member asking for a bigger model is refused as too large, before the model is
/// allocated: as a lone member, and as a later one in a solid group.
#[test]
fn a_ppmd_model_over_the_limit_is_too_large() {
    let over = |mebibytes| [&ppmd_header(mebibytes)[..], &[0x55; 64]].concat();
    for mebibytes in [(RAR3_PPMD_MEMORY_LIMIT >> 20) as u32 + 1, 256] {
        let (read, used) = read_one(&over(mebibytes), 1000);
        assert!(matches!(read, Err(ArchiveError::TooLarge(_))), "{read:?}");
        assert!(used.peak < BESIDE_THE_MODEL as i64, "{used:?}");
    }
    let hostile = Repeating::once(over(256), &[0; 1000]);
    let (read, used) = read_last(&[lz_literals(b"12345678", 1), hostile], true);
    assert!(matches!(read, Err(ArchiveError::TooLarge(_))), "{read:?}");
    assert!(used.peak < BESIDE_THE_MODEL as i64, "{used:?}");
}

/// Past the member's first block compcol only says "unsupported", but it still
/// allocates nothing.
#[test]
fn a_ppmd_model_over_the_limit_mid_member_is_refused_without_its_memory() {
    let packed = [
        &lz_block_before_another(b"text first")[..],
        &ppmd_header(256),
        &[0x55; 64],
    ]
    .concat();
    let (read, used) = read_one(&packed, 1000);
    assert!(matches!(read, Err(ArchiveError::Unsupported(_))), "{read:?}");
    assert!(used.peak < BESIDE_THE_MODEL as i64, "{used:?}");
}

/// A few KiB that unpack to more than the header says: the read ends at the
/// declared size, and holds no more than any other.
#[test]
fn a_member_unpacking_past_its_size_takes_no_more_memory() {
    let (packed, unpacked) = lz_long_run(200_000);
    let source = |size| Arc::new(BytesSource::new(one_member(&packed, size)));
    for size in [1000, unpacked as u32, u32::MAX] {
        let (read, used) = read(source(size), "m");
        // The checksum is made up, and a size past the data runs short.
        assert!(matches!(read, Err(ArchiveError::Corrupt(_))), "{read:?}");
        assert!(used.peak < BESIDE_THE_MODEL as i64, "{size}: {used:?}");
    }
}

/// Data that unpacks to nothing sends no chunk that could fail, and it can be as
/// long as the member: closing the reader stops it at the next feed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closing_a_read_stops_a_member_that_unpacks_to_nothing() {
    let blocks = lz_empty_blocks(80_000);
    let bytes = one_member(&blocks.block.repeat(blocks.times), 1000);
    assert!(bytes.len() as u64 > 8 * MIB);
    let index = |source: &Arc<dyn ArchiveByteSource>| {
        ArchiveIndex::parse(Arc::clone(source), ArchiveFormat::Rar, None).expect("parse")
    };
    let budget = MIB;
    let gate_at = 4 * MIB;

    let (source, gate) = GatedSource::with_gate(bytes.clone(), gate_at);
    let reader = index(&source).open_read("m", source, None, &Runtime::current());
    gate.assert_stops_after(|| drop(reader), budget);

    let (source, gate) = GatedSource::with_gate(bytes, gate_at);
    let extract = index(&source).open_subtree_extract("", source, None, &Runtime::current());
    gate.assert_stops_after(|| drop(extract), budget);
}

/// Within one feed too: the decoder gets it in small pieces, and the consumer is
/// asked before each.
#[test]
fn the_consumer_is_asked_many_times_in_a_feed() {
    let blocks = lz_empty_blocks(1000);
    let packed = blocks.block.repeat(blocks.times);
    let feeds = Cell::new(0);
    let mut read = |_member: usize, buf: &mut [u8]| {
        feeds.set(feeds.get() + 1);
        buf.copy_from_slice(&packed[..buf.len()]);
        Ok(buf.len())
    };
    let asked = Cell::new(0);
    let gone = || {
        asked.set(asked.get() + 1);
        asked.get() == 50
    };
    let mut unpacker = Unpacker::new(Codec::Rar3, vec![1000], &[false], &mut read)
        .expect("a decoder")
        .stopping_once(&gone);
    let going = unpacker.next_member(&mut |_| Ok(true)).expect("no error");
    assert!(!going, "the member stops where the consumer left");
    assert_eq!(feeds.get(), 1, "the 50th answer came within the first feed");
}

/// To the member's very end too: compcol holds its last 16 KiB back until the input
/// ends, and they can start two thousand PPMd models, which at the limit is over a
/// minute of work.
#[test]
fn the_consumer_is_asked_all_through_a_members_last_bytes() {
    let models = ppmd_models(1, 2000);
    assert!(models.len() < 16 * 1024, "all of it is held back: {}", models.len());
    let mut packed = &models[..];
    let ended = Cell::new(false);
    let mut read = |_member: usize, buf: &mut [u8]| {
        let (now, later) = packed.split_at(packed.len().min(buf.len()));
        buf[..now.len()].copy_from_slice(now);
        packed = later;
        ended.set(now.is_empty());
        Ok(now.len())
    };
    let asked = Cell::new(0);
    let gone = || {
        asked.set(asked.get() + usize::from(ended.get()));
        asked.get() == 40
    };
    let mut unpacker = Unpacker::new(Codec::Rar3, vec![1000], &[false], &mut read)
        .expect("a decoder")
        .stopping_once(&gone);
    let going = unpacker.next_member(&mut |_| Ok(true)).expect("no error");
    assert!(!going, "the member stops where the consumer left");
}

/// Closing a big member's reader in the middle stops the decode, LZ and PPMd, and
/// until then the bytes read grow with every chunk.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_big_member_moves_and_stops_midway() {
    let data = letters(64 * 1024);
    for member in [lz_literals(&data, 40 * MIB), ppmd_blocks(&data, 1, 40 * MIB)] {
        let source = Arc::new(Counting {
            rar: RepeatingRar::new(&[member], false),
            read: AtomicU64::new(0),
        });
        let index = ArchiveIndex::parse(Arc::clone(&source) as _, ArchiveFormat::Rar, None).expect("parse");
        let mut reader = index
            .open_read("m0", Arc::clone(&source) as _, None, &Runtime::current())
            .expect("open");
        let mut before = 0;
        while reader.bytes_read() < 5 * MIB {
            reader.next_chunk().await.expect("a chunk").expect("sound data");
            assert!(reader.bytes_read() > before, "progress moves with each chunk");
            before = reader.bytes_read();
        }
        drop(reader);
        // The producer holds the source until it stops.
        cmdr_fs::testing::wait_until_async(std::time::Duration::from_secs(30), "the producer to stop", || {
            Arc::strong_count(&source) == 1
        })
        .await;
        let read = source.read.load(Ordering::SeqCst);
        assert!(read < 16 * MIB, "read {read} packed bytes for the first 5 MiB");
    }
}

struct Counting {
    rar: RepeatingRar,
    read: AtomicU64,
}

impl ArchiveByteSource for Counting {
    fn size(&self) -> u64 {
        self.rar.size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.rar.read_at(offset, buf)?;
        self.read.fetch_add(n as u64, Ordering::SeqCst);
        Ok(n)
    }
}

/// The numbers in `DETAILS.md` § "Decoding". Ignored: it unpacks several GiB. Run it in release:
///
/// `cargo test --release -p cmdr-archive --lib rar4_peak_memory -- --ignored --nocapture`, which has no time limit
#[test]
#[ignore = "a hand-run measurement over gigabytes of data; run in release"]
#[expect(
    clippy::print_stdout,
    reason = "a hand-run measurement: its printed lines are the result"
)]
fn rar4_peak_memory() {
    let data = letters(8 * 1024 * 1024);
    let limit = (RAR3_PPMD_MEMORY_LIMIT >> 20) as u32;
    for packed in [50, 300, 1000].map(|mebibytes| mebibytes * MIB) {
        let lz = || lz_literals(&data, packed);
        let ppmd = || ppmd_blocks(&data, limit, packed);
        for (what, members) in [
            ("LZ", vec![lz()]),
            ("LZ, second of a solid group", vec![lz(), lz()]),
            ("PPMd", vec![ppmd()]),
            ("PPMd, second of a solid group", vec![ppmd(), ppmd()]),
        ] {
            let start = cmdr_fs::rt::now();
            let (read, used) = read_last(&members, members.len() > 1);
            println!(
                "{what}: {} MiB packed, {} MiB read, peak {:.1} MiB, {:.1} s",
                members[0].packed_len() / MIB,
                read.expect("reads") / MIB,
                used.peak as f64 / MIB as f64,
                cmdr_fs::rt::since(start).as_secs_f64()
            );
        }
    }
}

//! What reading a file in a 7z takes: the dictionary the archive names, up to a
//! limit past which the file is refused before any of it is allocated. Over a
//! small limit, since the real one is a gigabyte. `DETAILS.md` § "Resource caps".

use std::collections::HashMap;
use std::sync::Arc;

use cmdr_fs::rt::Runtime;
use cmdr_fs::testing::alloc_count::{HeapUse, heap_during};
use sevenz_rust2::encoder_options::{Lzma2Options, LzmaOptions, PpmdOptions};
use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderConfiguration};

use super::extract::{SubtreeExtractReader, SubtreeMember};
use super::sevenz::{CONTENT_MEMORY_LIMIT_KIB, SevenZStore, lzma2_dictionary};
use super::{ArchiveByteSource, ArchiveError, ArchiveFormat, ArchiveIndex, BytesSource};

const MIB: usize = 1024 * 1024;
/// The limit these reads get, room for the decoder's own buffers included as in the real one.
const LIMIT_KIB: usize = 2 * 1024 + 256;
/// What a read holds beside its dictionary: the chunks on their way through the channel, the
/// decoder's tables, and the runtime.
const BESIDE_THE_DICTIONARY: usize = 3 * MIB;

fn lzma2(dictionary: usize) -> EncoderConfiguration {
    let mut options = Lzma2Options::from_level(1);
    options.set_dictionary_size(dictionary as u32);
    options.into()
}

fn lzma(dictionary: usize) -> EncoderConfiguration {
    let mut options = LzmaOptions::from_level(1);
    options.set_dictionary_size(dictionary as u32);
    options.into()
}

fn ppmd(model: usize) -> EncoderConfiguration {
    PpmdOptions::from_order_memory_size(4, model as u32).into()
}

/// A 7z of files named `0`, `1`, and so on, each of these bytes in a block of its own.
fn seven_z(methods: Vec<EncoderConfiguration>, sizes: &[usize]) -> Arc<dyn ArchiveByteSource> {
    let mut writer = ArchiveWriter::new(std::io::Cursor::new(Vec::new())).expect("7z writer");
    writer.set_content_methods(methods);
    for (index, size) in sizes.iter().enumerate() {
        let data = vec![b'a'; *size];
        writer
            .push_archive_entry(ArchiveEntry::new_file(&index.to_string()), Some(&data[..]))
            .expect("push");
    }
    let bytes = writer.finish().expect("finish").into_inner();
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(bytes));
    ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::SevenZ, None).expect("its files list, whatever they need");
    source
}

fn store(files: usize) -> SevenZStore {
    let members = (0..files).map(|index| (index.to_string().into(), index)).collect();
    SevenZStore::new((), members).with_content_limit(LIMIT_KIB)
}

/// Reads file `index` by itself: how many bytes came out, and the memory it took.
fn read(source: &Arc<dyn ArchiveByteSource>, index: usize) -> (Result<usize, ArchiveError>, HeapUse) {
    heap_during(|| {
        on_a_runtime(async {
            let reader =
                store(index + 1).open_read(&index.to_string(), 0, Arc::clone(source), None, &Runtime::current());
            let mut reader = reader.expect("a known file");
            let mut read = 0;
            while let Some(chunk) = reader.next_chunk().await {
                read += chunk?.len();
            }
            Ok(read)
        })
    })
}

/// Reads file `index`, of `size` bytes, the way a copy of a folder does.
fn read_in_one_pass(source: &Arc<dyn ArchiveByteSource>, index: usize, size: usize) -> Result<usize, ArchiveError> {
    on_a_runtime(async {
        let (mut reader, tx) = SubtreeExtractReader::channel();
        let member = SubtreeMember {
            inner_path: index.to_string(),
            size: size as u64,
            modified: None,
            mode: None,
            xattrs: Vec::new(),
        };
        let wanted = HashMap::from([(index.to_string(), member)]);
        store(index + 1).spawn_subtree_extract(Arc::clone(source), wanted, None, tx, &Runtime::current());
        let mut read = 0;
        while reader.next_member().await?.is_some() {
            while let Some(chunk) = reader.next_chunk().await? {
                read += chunk.len();
            }
        }
        Ok(read)
    })
}

fn on_a_runtime<T>(work: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .max_blocking_threads(1)
        .build()
        .expect("a runtime")
        .block_on(work)
}

#[test]
fn a_dictionary_within_the_limit_reads_and_takes_no_more_than_itself() {
    // Three times as much data as the dictionary, so holding on to the output would show.
    const SIZE: usize = 6 * MIB;
    for methods in [vec![lzma2(2 * MIB)], vec![lzma(2 * MIB)], vec![ppmd(2 * MIB)]] {
        let source = seven_z(methods, &[SIZE]);
        let (bytes, used) = read(&source, 0);
        assert_eq!(bytes.expect("reads"), SIZE);
        assert!(used.peak < (2 * MIB + BESIDE_THE_DICTIONARY) as i64, "{used:?}");
        assert_eq!(read_in_one_pass(&source, 0, SIZE).expect("reads"), SIZE);
    }
}

#[test]
fn a_dictionary_past_the_limit_is_refused_before_the_memory_is_spent() {
    for methods in [vec![lzma2(4 * MIB)], vec![lzma(4 * MIB)], vec![ppmd(4 * MIB)]] {
        let source = seven_z(methods, &[4 * MIB]);
        let (bytes, used) = read(&source, 0);
        assert!(matches!(bytes, Err(ArchiveError::TooLarge(_))), "{bytes:?}");
        assert!(used.peak < BESIDE_THE_DICTIONARY as i64, "{used:?}");
        let copied = read_in_one_pass(&source, 0, 4 * MIB);
        assert!(matches!(copied, Err(ArchiveError::TooLarge(_))), "{copied:?}");
    }
}

/// The crate holds each dictionary to the limit by itself. A block's decoders run together, so
/// here two that fit are one too many.
#[test]
fn the_dictionaries_of_one_block_count_together() {
    let source = seven_z(vec![ppmd(2 * MIB), ppmd(2 * MIB)], &[MIB]);
    let (bytes, used) = read(&source, 0);
    assert!(matches!(bytes, Err(ArchiveError::TooLarge(_))), "{bytes:?}");
    assert!(used.peak < BESIDE_THE_DICTIONARY as i64, "{used:?}");
}

/// A window grows with the output, so an archive packed with extreme settings costs a small file
/// nothing. And what a later file needs is no reason to refuse an earlier one.
#[test]
fn a_small_file_opens_whatever_dictionary_its_archive_was_packed_with() {
    let source = seven_z(vec![lzma2(64 * MIB)], &[MIB, 4 * MIB]);
    let (bytes, used) = read(&source, 0);
    assert_eq!(bytes.expect("reads"), MIB);
    assert!(used.peak < (MIB + BESIDE_THE_DICTIONARY) as i64, "{used:?}");
    let (bytes, _) = read(&source, 1);
    assert!(matches!(bytes, Err(ArchiveError::TooLarge(_))), "{bytes:?}");
}

/// The real number: a 1 GiB dictionary opens, with the two 1 MiB ones 7-Zip puts beside it for
/// programs, and the next size 7-Zip offers doesn't.
#[test]
fn the_real_limit_opens_a_one_gibibyte_dictionary_and_refuses_the_next_size() {
    let limit = CONTENT_MEMORY_LIMIT_KIB as u64 * 1024;
    let (one_gib, next) = (lzma2_dictionary(36), lzma2_dictionary(37));
    assert_eq!((one_gib, next), (1 << 30, 3 << 29));
    assert!(one_gib + 2 * MIB as u64 <= limit && next > limit);
    assert_eq!([0, 1, 40].map(lzma2_dictionary), [4096, 6144, 1 << 32]);
    assert_eq!(lzma2_dictionary(41), 0, "not a size: the crate refuses it");
}

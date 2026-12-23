//! Sparse files in a tar read with their holes back, whichever tool and format
//! wrote them and whichever route asks, and one whose map doesn't add up fails
//! instead of reading wrong bytes.

use std::io::Read;
use std::sync::Arc;

use cmdr_fs::rt::Runtime;

use super::super::tar_fixtures::{CODECS, Member, Opened, file, link, open, pax_records, tar_of};
use super::super::{ArchiveError, TarCodec};
use super::{MAX_SEGMENTS, SegmentBudget, SparseHeaders, SparseMap, pax_pairs, unpacked};
use crate::read::tar_pax::PaxRecords;

const BLOCK: usize = 4096;

/// Tars of one folder of sparse files, made on Linux (ext4), 2026-12-23: GNU tar
/// 1.35 with `-S --sort=name`, as `--format=gnu` and as `--format=posix` with
/// `--sparse-version` 0.0, 0.1, and 1.0, and bsdtar 3.7.2 with `--format=pax`, which
/// writes 1.0 without being asked. Each gzipped.
fn written_by_tools() -> [(&'static str, &'static [u8]); 5] {
    [
        ("gnu", include_bytes!("../../test-fixtures/tar-sparse/gnu.tar.gz")),
        (
            "pax 0.0",
            include_bytes!("../../test-fixtures/tar-sparse/pax-0.0.tar.gz"),
        ),
        (
            "pax 0.1",
            include_bytes!("../../test-fixtures/tar-sparse/pax-0.1.tar.gz"),
        ),
        (
            "pax 1.0",
            include_bytes!("../../test-fixtures/tar-sparse/pax-1.0.tar.gz"),
        ),
        ("bsdtar", include_bytes!("../../test-fixtures/tar-sparse/bsdtar.tar.gz")),
    ]
}

/// A file of `size` zeros with `pieces` written into it.
fn sparse(size: usize, pieces: &[(usize, Vec<u8>)]) -> Vec<u8> {
    let mut bytes = vec![0u8; size];
    for (at, piece) in pieces {
        bytes[*at..at + piece.len()].copy_from_slice(piece);
    }
    bytes
}

/// `text` in a block of `fill`, at its start or its end.
fn block(text: &str, fill: char, at_end: bool) -> Vec<u8> {
    let rest = fill.to_string().repeat(BLOCK - text.len());
    if at_end { rest + text } else { text.to_string() + &rest }.into_bytes()
}

/// What the tools were given, by path.
fn originals() -> Vec<(String, Vec<u8>)> {
    let ends = sparse(
        5 * BLOCK,
        &[(0, block("start", '.', false)), (4 * BLOCK, block("end", '.', true))],
    );
    // More pieces than one header holds, and than two do.
    let many: Vec<(usize, Vec<u8>)> = (0..30)
        .map(|nth| (nth * 2 * BLOCK, block(&format!("piece {nth}"), '-', false)))
        .collect();
    vec![
        ("d/ends".into(), ends.clone()),
        ("d/link".into(), ends),
        (
            "d/tail-hole".into(),
            sparse(3 * BLOCK + 7, &[(0, b"only the start".to_vec())]),
        ),
        ("d/hole".into(), sparse(2 * BLOCK, &[])),
        ("d/many".into(), sparse(61 * BLOCK, &many)),
        (
            "d/short-end".into(),
            sparse(2 * BLOCK + 5, &[(2 * BLOCK, b"12345".to_vec())]),
        ),
        (
            format!("d/{}.bin", "long-".repeat(25)),
            sparse(3 * BLOCK, &[(BLOCK, block("long name", '.', false))]),
        ),
        ("d/plain".into(), b"plain".to_vec()),
    ]
}

#[tokio::test]
async fn sparse_files_real_tools_wrote_read_with_their_holes_back() {
    let mut originals = originals();
    originals.sort();
    for (tool, gz) in written_by_tools() {
        let mut tar = Vec::new();
        flate2::read::GzDecoder::new(gz).read_to_end(&mut tar).expect("gunzip");
        for codec in CODECS {
            let archive = open(codec, &tar);
            let mut listed: Vec<String> = archive
                .index
                .list("d")
                .expect("d")
                .into_iter()
                .map(|node| node.path)
                .collect();
            listed.sort();
            let names: Vec<&String> = originals.iter().map(|(path, _)| path).collect();
            assert_eq!(listed.iter().collect::<Vec<_>>(), names, "{tool} {codec:?}");
            for (path, contents) in &originals {
                let read = archive.read(path).await.expect("reads");
                assert!(read == *contents, "{tool} {codec:?} {path}");
            }
        }
        let mut extracted = open(TarCodec::Gzip, &tar).extract(&["d"]).await;
        extracted.sort();
        assert!(extracted == originals, "{tool}");
    }
}

/// A member whose pax records spell a map, over `data` as it's stored.
fn by_map(name: &str, size: u64, map: &str, data: &[u8]) -> Member {
    let count = map.split(',').count() / 2;
    file(name, data).records(&[
        ("GNU.sparse.size", size.to_string().as_bytes()),
        ("GNU.sparse.numblocks", count.to_string().as_bytes()),
        ("GNU.sparse.name", name.as_bytes()),
        ("GNU.sparse.map", map.as_bytes()),
    ])
}

/// Wherever the numbers don't add up, no contents at all: a guess would be wrong
/// bytes without a word.
#[tokio::test]
async fn a_map_that_does_not_add_up_fails_its_file_and_no_other() {
    let data = [b'x'; 1024];
    let bad = [
        ("past the end", 1000, "0,512,1024,512"),
        ("ends early", 5000, "0,512,1024,512"),
        ("out of order", 1536, "1024,512,0,512"),
        ("overlapping", 1024, "0,1024,512,512"),
        ("less than stored", 2048, "0,512,2048,0"),
        ("more than stored", 4096, "0,512,1024,3072"),
        ("inside a block", 2048, "0,500,1024,524,2048,0"),
        ("past what a file can have", 1 << 63, "0,1024,9223372036854775808,0"),
        ("running over", 100, "0,1024,18446744073709551615,2"),
        ("an odd one", 1536, "0,512,1024"),
        ("no number", 1536, "0,512,x,512"),
        ("empty", 1536, ""),
    ];
    for (what, size, map) in bad {
        let tar = tar_of(&[
            by_map("bad", size, map, &data),
            link("to-bad", "bad"),
            file("next", "next"),
        ]);
        for codec in CODECS {
            let archive = open(codec, &tar);
            archive.assert_unreadable("bad");
            archive.assert_unreadable("to-bad");
            assert_eq!(archive.read("next").await.as_deref(), Ok(b"next".as_slice()), "{what}");
        }
    }
    let good = tar_of(&[by_map("good", 1536, "0,512,1024,512", &data)]);
    let read = open(TarCodec::Plain, &good).read("good").await.expect("reads");
    assert!(read == sparse(1536, &[(0, vec![b'x'; 512]), (1024, vec![b'x'; 512])]));
}

#[tokio::test]
async fn a_map_a_record_is_missing_from_or_a_version_nobody_knows_fails_the_file() {
    for records in [
        // No size, no map, a count that's wrong, an offset without its length, and versions.
        vec![("GNU.sparse.map", "0,8")],
        vec![("GNU.sparse.size", "8")],
        vec![
            ("GNU.sparse.size", "8"),
            ("GNU.sparse.numblocks", "2"),
            ("GNU.sparse.map", "0,8"),
        ],
        vec![
            ("GNU.sparse.size", "8"),
            ("GNU.sparse.numbytes", "8"),
            ("GNU.sparse.offset", "0"),
        ],
        vec![
            ("GNU.sparse.size", "8"),
            ("GNU.sparse.offset", "0"),
            ("GNU.sparse.offset", "0"),
        ],
        vec![
            ("GNU.sparse.realsize", "8"),
            ("GNU.sparse.major", "2"),
            ("GNU.sparse.minor", "0"),
        ],
        vec![("GNU.sparse.realsize", "8"), ("GNU.sparse.major", "1")],
        vec![
            ("GNU.sparse.realsize", "8"),
            ("GNU.sparse.major", "1"),
            ("GNU.sparse.minor", "1"),
        ],
    ] {
        let records: Vec<(&str, &[u8])> = records.iter().map(|(key, value)| (*key, value.as_bytes())).collect();
        let tar = tar_of(&[file("bad", "contents").records(&records), file("next", "next")]);
        for codec in CODECS {
            let archive = open(codec, &tar);
            archive.assert_unreadable("bad");
            assert_eq!(archive.read("next").await.as_deref(), Ok(b"next".as_slice()));
        }
    }
}

/// star's and Solaris's spellings, which nothing here reads: known for what they are,
/// ❌ never read as they're stored.
#[tokio::test]
async fn a_sparse_file_in_a_spelling_nobody_reads_here_fails() {
    let tar = tar_of(&[
        file("sun", "contents").records(&[("SUN.holesdata", b" 0 512 4096 ")]),
        file("star", "contents").records(&[("SCHILY.realsize", b"4096")]),
        file("whole", "contents").records(&[("SCHILY.realsize", b"8")]),
    ]);
    for codec in CODECS {
        let archive = open(codec, &tar);
        archive.assert_unreadable("sun");
        archive.assert_unreadable("star");
        assert_eq!(archive.read("whole").await.as_deref(), Ok(b"contents".as_slice()));
    }
}

/// Version 1.0, whose map comes with the data.
fn with_data(name: &str, size: &str, data: impl AsRef<[u8]>) -> Member {
    file(name, data).records(&[
        ("GNU.sparse.major", b"1"),
        ("GNU.sparse.minor", b"0"),
        ("GNU.sparse.name", name.as_bytes()),
        ("GNU.sparse.realsize", size.as_bytes()),
    ])
}

#[tokio::test]
async fn a_damaged_map_with_the_data_fails_the_file() {
    let padded = |map: &str, data: &[u8]| {
        let mut bytes = map.as_bytes().to_vec();
        bytes.resize(512, 0);
        bytes.extend_from_slice(data);
        bytes
    };
    let bad = [
        padded("x\n", b""),
        padded("1\n0\n", b"12345678"),
        padded("1\n0\n8", b"12345678"),
        padded("-1\n", b"12345678"),
        padded("1\n0\n100000000000000000000000\n", b"12345678"),
        // Cut off inside the map: its first block isn't whole.
        b"1\n0\n8\n".to_vec(),
        Vec::new(),
    ];
    for data in bad {
        let tar = tar_of(&[with_data("bad", "8", &data), file("next", "next")]);
        for codec in CODECS {
            let archive = open(codec, &tar);
            archive.assert_unreadable("bad");
            assert_eq!(archive.read("next").await.as_deref(), Ok(b"next".as_slice()));
        }
    }
    let good = tar_of(&[with_data("good", "20", padded("2\n0\n0\n12\n8\n", b"12345678"))]);
    let read = open(TarCodec::Gzip, &good).read("good").await.expect("reads");
    assert_eq!(read, sparse(20, &[(12, b"12345678".to_vec())]));
}

/// A map that claims more pieces than an archive may have is refused by the claim.
#[test]
fn a_claimed_number_of_pieces_costs_no_memory() {
    let mut data = format!("{}\n", MAX_SEGMENTS + 1).into_bytes();
    data.resize(512, 0);
    let records = PaxRecords::new(pax_records(&[
        ("GNU.sparse.major", b"1"),
        ("GNU.sparse.minor", b"0"),
        ("GNU.sparse.realsize", b"8"),
    ]));
    let headers = SparseHeaders::in_pax(&records, 512).expect("sparse");
    let map = headers.read_map(512, &mut data.as_slice(), &mut SegmentBudget::for_archive());
    assert!(matches!(map, Err(ArchiveError::TooLarge(_))));
}

/// A map that lists more pieces than that, empty ones included, is refused before they
/// pile up: a `.tar.gz` of 50 KB held 10 million, and over a gigabyte of memory.
#[test]
fn a_listed_number_of_pieces_stops_at_the_limit() {
    let map = [b"0,0,".repeat(MAX_SEGMENTS + 100), b"0,0".to_vec()].concat();
    let records = PaxRecords::new(pax_records(&[("GNU.sparse.size", b"0"), ("GNU.sparse.map", &map)]));
    let pairs = pax_pairs(&records).expect("numbers");
    assert_eq!(pairs.len(), MAX_SEGMENTS + 1);
    let headers = SparseHeaders::in_pax(&records, 0).expect("sparse");
    let map = headers.read_map(0, &mut std::io::empty(), &mut SegmentBudget::for_archive());
    assert!(matches!(map, Err(ArchiveError::TooLarge(_))));
}

#[test]
fn the_pieces_of_all_an_archives_files_count_together() {
    let mut budget = SegmentBudget(3);
    let mut read = |map: &[u8]| {
        let records = PaxRecords::new(pax_records(&[("GNU.sparse.size", b"1024"), ("GNU.sparse.map", map)]));
        let headers = SparseHeaders::in_pax(&records, 1024).expect("sparse");
        headers.read_map(1024, &mut std::io::empty(), &mut budget)
    };
    assert!(matches!(read(b"0,512,512,512"), Ok(Some(_))));
    assert!(matches!(read(b"0,512,512,512"), Err(ArchiveError::TooLarge(_))));
    assert!(matches!(read(b"0,1024"), Ok(Some(_))));
}

/// GNU tar's own map in a header and `blocks` more, every piece empty: a few KB of
/// `.tar.gz` holds hundreds of thousands. The `tar` crate drops each off the front of
/// a list, so an archive of 5 MB kept a listing busy for minutes.
#[tokio::test]
async fn a_map_of_a_hundred_thousand_empty_pieces_reads_at_once() {
    const BLOCKS: usize = 5000;
    let mut ends = (1u64..).map(|nth| nth * 2);
    let mut fill = |slots: &mut [::tar::GnuSparseHeader]| {
        for slot in slots {
            slot.set_offset(ends.next().expect("endless"));
            slot.set_length(0);
        }
    };
    let mut header = ::tar::Header::new_gnu();
    header.set_path("empties").expect("a short name");
    header.set_entry_type(::tar::EntryType::GNUSparse);
    header.set_size(0);
    header.set_mode(0o644);
    let gnu = header.as_gnu_mut().expect("a GNU header");
    fill(&mut gnu.sparse);
    gnu.isextended = [1];
    let mut more = Vec::new();
    for nth in 1..=BLOCKS {
        let mut block = ::tar::GnuExtSparseHeader::new();
        fill(&mut block.sparse);
        block.isextended = [u8::from(nth < BLOCKS)];
        more.extend_from_slice(block.as_bytes());
    }
    let size = 2 * (4 + 21 * BLOCKS as u64);
    let gnu = header.as_gnu_mut().expect("a GNU header");
    gnu.realsize.copy_from_slice(format!("{size:011o}\0").as_bytes());
    header.set_cksum();
    let mut tar = header.as_bytes().to_vec();
    tar.extend(more);
    tar.extend(tar_of(&[file("next", "next")]));

    for codec in CODECS {
        let archive = open(codec, &tar);
        let read = archive.read("empties").await.expect("reads");
        assert!(read.len() as u64 == size && read.iter().all(|byte| *byte == 0));
        assert_eq!(archive.read("next").await.as_deref(), Ok(b"next".as_slice()));
    }
}

/// Stored bytes that run out are never made up with zeros.
#[test]
fn stored_bytes_that_end_early_are_an_error() {
    let map = Arc::new(SparseMap::new(&[(0, 512), (1024, 512)], 1536, 0, 1024).expect("adds up"));
    let mut read = Vec::new();
    let err = unpacked([1u8; 700].as_slice(), Some(Arc::clone(&map))).read_to_end(&mut read);
    assert_eq!(err.expect_err("cut off").kind(), std::io::ErrorKind::UnexpectedEof);
    let with_map = Arc::new(SparseMap::new(&[(0, 8)], 8, 512, 520).expect("adds up"));
    let err = unpacked([1u8; 100].as_slice(), Some(with_map)).read_to_end(&mut Vec::new());
    assert_eq!(err.expect_err("cut off").kind(), std::io::ErrorKind::UnexpectedEof);
}

/// A petabyte of nothing in a tar of a few KB: its size is what the space check and
/// the limits see, it starts to read at once, and letting go of it costs no walk
/// through its holes.
#[tokio::test]
async fn a_huge_hole_counts_in_full_and_costs_nothing_to_pass_over() {
    const PETABYTE: u64 = 1 << 50;
    let map = format!("0,512,{PETABYTE},0");
    let tar = tar_of(&[
        by_map("d/huge", PETABYTE, &map, &[b'x'; 512]),
        link("d/link", "d/huge"),
        file("d/z", "last"),
    ]);
    for codec in CODECS {
        let Opened { index, source } = open(codec, &tar);
        let node = index.get("d/link").expect("listed");
        assert_eq!(node.size, Some(PETABYTE));
        assert_eq!(node.compressed_size, Some(512), "what a bomb is told by");
        let mut reader = index
            .open_read("d/link", Arc::clone(&source), None, &Runtime::current())
            .expect("opens");
        let first = reader.next_chunk().await.expect("a chunk").expect("reads");
        assert!(first.starts_with(&[b'x'; 512]));
        if codec == TarCodec::Plain {
            continue;
        }
        let mut extract = index.open_subtree_extract("d", source, None, &Runtime::current());
        let mut names = Vec::new();
        while let Some(member) = extract.next_member().await.expect("a member") {
            names.push(member.inner_path);
        }
        names.sort();
        assert_eq!(names, ["d/huge", "d/link", "d/z"]);
    }
}

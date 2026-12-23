//! What the names in an archive cost in memory: an entry with an over-long path is
//! left out before the tree copies it, in every format that can hold one, and a
//! tar's metadata records are read through a limit. Measured with a counting
//! allocator, over archives small enough that even unguarded code stays far below
//! 200 MB. `DETAILS.md` § "Resource caps".

use std::io::{Read, Write};
use std::sync::Arc;

use cmdr_fs::testing::alloc_count::{CountingAllocator, HeapUse, heap_during};
use tar::EntryType;

use super::raw::MAX_TREE_NODES;
use super::{ArchiveError, ArchiveFormat, ArchiveIndex, BytesSource, TarCodec, sevenz};
use crate::test_fixtures::{build_solid_7z, build_stored_rar, build_zip, stored};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

const MIB: i64 = 1024 * 1024;
const TAR_GZ: ArchiveFormat = ArchiveFormat::Tar(TarCodec::Gzip);

/// A path of `len` bytes, nested `folders` deep under the folder `top`.
fn long_path(len: usize, folders: usize) -> String {
    let part = len / folders;
    let mut path = String::from("top");
    for _ in 1..folders {
        path.push('/');
        path.push_str(&"n".repeat(part - 1));
    }
    path.push_str(&"n".repeat(len - path.len()));
    path
}

fn measure(bytes: Vec<u8>, format: ArchiveFormat) -> (Result<ArchiveIndex, ArchiveError>, HeapUse) {
    let source = Arc::new(BytesSource::new(bytes));
    let (index, used) = heap_during(|| ArchiveIndex::parse(Arc::clone(&source) as _, format, None));
    // The archive's own bytes outlive the measurement, so freeing them doesn't count.
    drop(source);
    (index, used)
}

fn root_names(index: &ArchiveIndex) -> Vec<String> {
    index
        .list("")
        .expect("the root lists")
        .into_iter()
        .map(|node| node.name)
        .collect()
}

fn header(kind: EntryType, size: u64) -> ::tar::Header {
    let mut header = ::tar::Header::new_gnu();
    header.set_path("safe.txt").expect("a short name");
    header.set_entry_type(kind);
    header.set_mode(0o644);
    header.set_size(size);
    header.set_cksum();
    header
}

/// A `.tar.gz` of each record in turn, then the file `safe.txt`.
fn tar_gz(records: Vec<(EntryType, u64, Box<dyn Read>)>) -> Vec<u8> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut builder = ::tar::Builder::new(gz);
    for (kind, size, data) in records {
        builder.append(&header(kind, size), data).expect("append a record");
    }
    builder
        .append(&header(EntryType::Regular, 2), &b"ok"[..])
        .expect("append the file");
    let mut gz = builder.into_inner().expect("finish the tar");
    gz.flush().expect("flush");
    gz.finish().expect("finish the gzip")
}

fn record(kind: EntryType, data: Vec<u8>) -> (EntryType, u64, Box<dyn Read>) {
    (kind, data.len() as u64, Box::new(std::io::Cursor::new(data)))
}

fn file() -> (EntryType, u64, Box<dyn Read>) {
    record(EntryType::Regular, b"long".to_vec())
}

fn pax_path(path: &str) -> Vec<u8> {
    let body = format!(" path={path}\n");
    let mut len = body.len() + 1;
    while format!("{len}{body}").len() != len {
        len += 1;
    }
    format!("{len}{body}").into_bytes()
}

/// Past the per-entry cap, in each place a format can record a name that long.
#[test]
fn an_entry_with_an_over_long_path_is_left_out_and_the_rest_lists() {
    let path = long_path(100_000, 250);
    let gnu = [path.as_bytes(), b"\0"].concat();
    let archives = [
        (tar_gz(vec![record(EntryType::GNULongName, gnu), file()]), TAR_GZ),
        (
            tar_gz(vec![record(EntryType::XHeader, pax_path(&path)), file()]),
            TAR_GZ,
        ),
        (
            build_solid_7z(&[(&path, b"long"), ("safe.txt", b"ok")]),
            ArchiveFormat::SevenZ,
        ),
        (
            build_stored_rar(&[(&path, b"long"), ("safe.txt", b"ok")]),
            ArchiveFormat::Rar,
        ),
    ];
    let measured = archives.map(|(bytes, format)| (measure(bytes, format), format));
    for ((index, used), format) in measured {
        let index = index.expect("the archive still opens");
        assert_eq!(root_names(&index), ["safe.txt"], "{format:?}");
        assert_eq!(index.quarantined().len(), 1, "{format:?}");
        assert!(used.held < MIB, "{format:?} holds {used:?}");
    }
}

/// One name far past the cap leaves nothing of its size behind.
#[test]
fn an_over_long_name_is_not_kept_for_diagnostics() {
    let name = "n".repeat(8 * 1024 * 1024);
    let (index, used) = measure(
        tar_gz(vec![record(EntryType::GNULongName, name.into_bytes()), file()]),
        TAR_GZ,
    );
    assert_eq!(root_names(&index.expect("opens")), ["safe.txt"]);
    assert!(used.held < MIB, "{used:?}");
}

/// The longest path under the cap opens, and costs about one copy per folder.
#[test]
fn a_long_path_under_the_cap_lists_and_is_stored_once_per_folder() {
    let path = long_path(60_000, 250);
    let gnu = [path.as_bytes(), b"\0"].concat();
    let one_copy_each = (path.len() * 250 / 2) as i64;
    let archives = [
        (tar_gz(vec![record(EntryType::GNULongName, gnu), file()]), TAR_GZ),
        (
            build_zip(&[stored(path.clone(), "long"), stored("safe.txt", "ok")]),
            ArchiveFormat::Zip,
        ),
    ];
    for (bytes, format) in archives {
        let (index, used) = measure(bytes, format);
        let index = index.expect("opens");
        assert!(index.exists(&path), "{format:?}");
        assert!(
            used.held < one_copy_each * 3 / 2,
            "{format:?} holds {used:?}, one copy each is {one_copy_each}"
        );
    }
}

/// A member's metadata is read whole by the tar parser, so past the limit the
/// archive is refused before it's all in memory.
#[test]
fn a_tar_metadata_record_past_the_limit_is_refused_mid_read() {
    const SIZE: u64 = 50 * 1024 * 1024;
    for kind in [EntryType::GNULongName, EntryType::GNULongLink, EntryType::XHeader] {
        let bytes = tar_gz(vec![(kind, SIZE, Box::new(std::io::repeat(b'n').take(SIZE))), file()]);
        let (index, used) = measure(bytes, TAR_GZ);
        assert!(matches!(index, Err(ArchiveError::TooLarge(_))), "{kind:?}: {index:?}");
        assert!(used.peak < 100 * MIB, "{kind:?}: {used:?}");
    }
}

/// A global pax header is read for its size record alone, and only as far as an
/// honest one goes.
#[test]
fn a_global_pax_record_is_skipped_without_holding_it() {
    const SIZE: u64 = 40 * 1024 * 1024;
    let bytes = tar_gz(vec![(
        EntryType::XGlobalHeader,
        SIZE,
        Box::new(std::io::repeat(b'n').take(SIZE)),
    )]);
    let (index, used) = measure(bytes, TAR_GZ);
    assert_eq!(root_names(&index.expect("opens")), ["safe.txt"]);
    assert!(used.peak < 2 * MIB, "{used:?}");
}

/// The limit counts what describes a member, never its data, so a member bigger
/// than it lists, and so does the one after: plain, with its size in a pax
/// record, and sparse, whose header gives its unpacked size apart from its stored.
#[test]
fn a_member_bigger_than_the_metadata_limit_lists_with_its_neighbors() {
    const STORED: u64 = 60 * 1024 * 1024;
    let data = || Box::new(std::io::repeat(0).take(STORED));

    let plain = tar_gz(vec![(EntryType::Regular, STORED, data())]);

    let mut sparse = header(EntryType::GNUSparse, STORED);
    sparse.set_path("sparse.bin").expect("a short name");
    let gnu = sparse.as_gnu_mut().expect("a GNU header");
    // A hole as long as the data, then the data.
    gnu.sparse[0]
        .offset
        .copy_from_slice(format!("{STORED:011o}\0").as_bytes());
    gnu.sparse[0]
        .numbytes
        .copy_from_slice(format!("{STORED:011o}\0").as_bytes());
    gnu.realsize
        .copy_from_slice(format!("{:011o}\0", 2 * STORED).as_bytes());
    sparse.set_cksum();
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut builder = ::tar::Builder::new(gz);
    builder.append(&sparse, data()).expect("append the sparse file");
    builder
        .append(&header(EntryType::Regular, 2), &b"ok"[..])
        .expect("append the file");
    let sparse = builder
        .into_inner()
        .expect("finish the tar")
        .finish()
        .expect("finish the gzip");

    let mut by_pax = header(EntryType::Regular, 0);
    by_pax.set_path("big.bin").expect("a short name");
    by_pax.set_cksum();
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut builder = ::tar::Builder::new(gz);
    builder
        .append_pax_extensions([("size", STORED.to_string().as_bytes())])
        .expect("append the size record");
    builder.append(&by_pax, data()).expect("append the big file");
    builder
        .append(&header(EntryType::Regular, 2), &b"ok"[..])
        .expect("append the file");
    let by_pax = builder
        .into_inner()
        .expect("finish the tar")
        .finish()
        .expect("finish the gzip");

    for (bytes, expected) in [
        (plain, vec!["safe.txt"]),
        (sparse, vec!["safe.txt", "sparse.bin"]),
        (by_pax, vec!["big.bin", "safe.txt"]),
    ] {
        let (index, used) = measure(bytes, TAR_GZ);
        assert_eq!(root_names(&index.expect("opens")), expected);
        assert!(used.peak < 2 * MIB, "{used:?}");
    }
}

/// One pax record for each name, its value `len` bytes.
fn pax_xattrs(names: impl Iterator<Item = String>, len: usize) -> Vec<u8> {
    let mut records = Vec::new();
    for name in names {
        let body = [
            format!(" SCHILY.xattr.{name}=").as_bytes(),
            &vec![b'v'; len][..],
            b"\n".as_slice(),
        ]
        .concat();
        let mut whole = body.len() + 1;
        while whole.to_string().len() + body.len() != whole {
            whole += 1;
        }
        records.extend_from_slice(whole.to_string().as_bytes());
        records.extend_from_slice(&body);
    }
    records
}

/// `count` files `f000`, `f001`, …, each after the member `before` makes for it.
fn tar_gz_of_files(count: usize, before: impl Fn(&str) -> (EntryType, String, Vec<u8>)) -> Vec<u8> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut builder = ::tar::Builder::new(gz);
    let mut append = |kind: EntryType, name: &str, data: &[u8]| {
        let mut header = header(kind, data.len() as u64);
        header.set_path(name).expect("a short name");
        header.set_cksum();
        builder.append(&header, data).expect("append");
    };
    for index in 0..count {
        let name = format!("f{index:03}");
        let (kind, member, data) = before(&name);
        append(kind, &member, &data);
        append(EntryType::Regular, &name, b"ok");
    }
    builder
        .into_inner()
        .expect("finish the tar")
        .finish()
        .expect("finish the gzip")
}

/// Xattrs come off each member as the scan passes it, so what they add up to is
/// limited there and then: past the limit the files still list, without theirs.
/// Both carriers, a pax record and a `._` sidecar.
#[test]
fn xattrs_past_the_total_are_dropped_while_the_tar_is_read() {
    const FILES: usize = 26;
    const EACH: usize = 2 * 1024 * 1024;
    let by_pax = tar_gz_of_files(FILES, |_| {
        let record = pax_xattrs(std::iter::once("user.big".to_string()), EACH);
        (EntryType::XHeader, "record".to_string(), record)
    });
    let by_sidecar = tar_gz_of_files(FILES, |name| {
        let sidecar = crate::apple_double::build(&[cmdr_fs::metadata::Xattr {
            name: "user.big".into(),
            value: vec![b'v'; EACH],
        }]);
        (EntryType::Regular, format!("._{name}"), sidecar)
    });
    for bytes in [by_pax, by_sidecar] {
        let (index, used) = measure(bytes, TAR_GZ);
        let index = index.expect("opens");
        assert_eq!(root_names(&index).len(), FILES, "every file lists, no sidecar does");
        assert!(index.has_carried_xattrs("f000"), "the first xattrs are kept");
        assert!(!index.has_carried_xattrs("f025"), "the last ones are past the limit");
        // The 32 MiB held, plus one member's worth on its way through.
        assert!(used.peak < 45 * MIB, "{used:?}");
    }
}

/// Merging an item's xattrs never compares every name with every other.
#[test]
fn one_item_with_a_great_many_xattrs_lists_promptly() {
    let names = (0..100_000).map(|index| format!("{index:06}"));
    let records = pax_xattrs(names, 0);
    let (index, _) = measure(tar_gz(vec![record(EntryType::XHeader, records), file()]), TAR_GZ);
    assert!(index.expect("opens").has_carried_xattrs("safe.txt"));
}

/// A 7z of `count` files, each with a 120-byte path.
fn seven_z_of_files(count: usize) -> Arc<BytesSource> {
    let folder = "some-folder/nested-package/";
    let paths: Vec<String> = (0..count)
        .map(|index| format!("{}{index:012}", folder.repeat(4)))
        .collect();
    assert_eq!(paths[0].len(), 120);
    let files: Vec<(&str, &[u8])> = paths.iter().map(|path| (path.as_str(), &b"x"[..])).collect();
    Arc::new(BytesSource::new(build_solid_7z(&files)))
}

/// The header's limit leaves room for as many files as an archive may have, so
/// an ordinary 7z is never refused for its header first. At a two-hundredth of
/// both, since the real thing would take a gigabyte.
#[test]
fn a_7z_header_with_as_many_files_as_the_tree_takes_is_within_its_limit() {
    let source = seven_z_of_files(MAX_TREE_NODES / 200);
    let parsed = sevenz::parse_within(source, None, sevenz::HEADER_MEMORY_LIMIT_KIB / 200);
    assert!(parsed.is_ok(), "{:?}", parsed.err());
}

/// Past the limit the archive is refused before its files are laid out. The
/// header and the dictionary it decodes with each stay within the limit.
#[test]
fn a_7z_header_past_its_limit_is_refused_before_the_memory_is_spent() {
    const LIMIT_KIB: usize = 3 * 1024;
    let source = seven_z_of_files(10_000);
    let (parsed, used) = heap_during(|| sevenz::parse_within(Arc::clone(&source) as _, None, LIMIT_KIB));
    assert!(matches!(parsed, Err(ArchiveError::TooLarge(_))), "{:?}", parsed.err());
    assert!(used.peak < 2 * LIMIT_KIB as i64 * 1024, "{used:?}");
}

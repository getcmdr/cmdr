//! [`ArchiveIndex::stream_positions`] against what each sequential format's
//! one-pass producer really yields: sorting files by position must give the
//! producer's own order, or a copy that asks for files in that order would ask
//! for one the decode already went by and re-decode its prefix.

use std::io::Write;
use std::sync::Arc;

use cmdr_fs::rt::Runtime;

use super::{ArchiveByteSource, ArchiveFormat, ArchiveIndex, BytesSource, TarCodec};
use crate::test_fixtures::{CabFixtureFile, CabFixtureFolder, CabFixtureMethod, CabFixtureOptions, cab_archive};

/// Files whose archive order runs against their name order.
const FILES: &[(&str, &[u8])] = &[
    ("z.txt", b"zulu"),
    ("docs/m.txt", b"mike"),
    ("b.txt", b"bravo"),
    ("a.txt", b"alpha"),
];

fn targz(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut builder = ::tar::Builder::new(Vec::new());
    for (name, data) in files {
        let mut header = ::tar::Header::new_ustar();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, name, *data).expect("append");
    }
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&builder.into_inner().expect("tar")).expect("gzip");
    gz.finish().expect("gzip")
}

fn solid_7z(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = sevenz_rust2::ArchiveWriter::new(std::io::Cursor::new(Vec::new())).expect("7z writer");
    let entries = files
        .iter()
        .map(|(name, _)| sevenz_rust2::ArchiveEntry::new_file(name))
        .collect();
    let readers: Vec<sevenz_rust2::SourceReader<&[u8]>> = files.iter().map(|(_, data)| (*data).into()).collect();
    writer.push_archive_entries(entries, readers).expect("push solid");
    writer.finish().expect("finish 7z").into_inner()
}

/// Two folders, so the folder outranks the offset: `b` and `a` sit at low
/// offsets of the SECOND folder.
fn two_folder_cab() -> Vec<u8> {
    cab_archive(
        &[
            CabFixtureFolder {
                method: CabFixtureMethod::Stored,
                files: vec![
                    CabFixtureFile::new("z.txt", b"zulu"),
                    CabFixtureFile::new("docs\\m.txt", b"mike"),
                ],
            },
            CabFixtureFolder {
                method: CabFixtureMethod::Stored,
                files: vec![
                    CabFixtureFile::new("b.txt", b"bravo"),
                    CabFixtureFile::new("a.txt", b"alpha"),
                ],
            },
        ],
        &CabFixtureOptions::default(),
    )
}

/// `names` sorted by their stream position, and the order the one-pass
/// producer yields them in.
async fn sorted_and_yielded(bytes: Vec<u8>, format: ArchiveFormat, names: &[&str]) -> (Vec<String>, Vec<String>) {
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(bytes));
    let index = ArchiveIndex::parse(Arc::clone(&source), format, None).expect("parse");
    let given: Vec<&str> = names.iter().rev().copied().collect();
    let mut sorted: Vec<_> = index.stream_positions(&given).into_iter().zip(given).collect();
    assert!(sorted.iter().all(|(position, _)| position.is_some()), "{sorted:?}");
    sorted.sort();
    let mut reader = index.open_members_extract(names, source, None, &Runtime::current());
    let mut yielded = Vec::new();
    while let Some(member) = reader.next_member().await.expect("next member") {
        yielded.push(member.inner_path);
    }
    (sorted.into_iter().map(|(_, name)| name.to_owned()).collect(), yielded)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_sequential_format_yields_in_stream_position_order() {
    let names: Vec<&str> = FILES.iter().map(|(name, _)| *name).collect();
    let solid_rar = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/test-fixtures/rar/cmdr5_solid.rar"
    ))
    .expect("the RAR fixture");
    let cases: [(&str, Vec<u8>, ArchiveFormat, Vec<&str>); 5] = [
        (
            "tar.gz",
            targz(FILES),
            ArchiveFormat::Tar(TarCodec::Gzip),
            names.clone(),
        ),
        ("solid 7z", solid_7z(FILES), ArchiveFormat::SevenZ, names.clone()),
        ("two-folder cab", two_folder_cab(), ArchiveFormat::Cab, names.clone()),
        (
            "solid RAR",
            solid_rar,
            ArchiveFormat::Rar,
            vec!["story.txt", "docs/guide.txt", "docs/extra.txt"],
        ),
        (
            "package",
            include_bytes!("pkg/fixtures/product.pkg").to_vec(),
            ArchiveFormat::Pkg,
            // Parts of the package, of one payload, and of another one.
            vec![
                "Distribution",
                "tiny.pkg/PackageInfo",
                "tiny-pbzx.pkg/Payload/usr/local/bin/tool",
                "tiny-pbzx.pkg/Payload/Applications/Tiny.app/Contents/data.bin",
                "tiny.pkg/Payload/empty.bin",
            ],
        ),
    ];
    for (label, bytes, format, wanted) in cases {
        let (sorted, yielded) = sorted_and_yielded(bytes, format, &wanted).await;
        assert_eq!(sorted, yielded, "{label}");
    }
}

/// A random-access format has no one-pass producer, so no position.
#[test]
fn a_zip_has_no_stream_position() {
    let zip = crate::test_fixtures::build_zip(&[crate::test_fixtures::stored("a.txt", b"alpha")]);
    let index = ArchiveIndex::parse(Arc::new(BytesSource::new(zip)), ArchiveFormat::Zip, None).expect("parse");
    assert_eq!(index.stream_positions(&["a.txt"]), [None]);
}

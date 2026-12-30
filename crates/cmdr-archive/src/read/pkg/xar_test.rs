//! The outer level of a package: ones `pkgbuild` and `productbuild` made (macOS 27.0.1), and
//! hostile ones.

use std::sync::Arc;

use cmdr_fs::rt::Runtime;

use super::test_packages::{Package, hex, with_document, zlib};
use crate::{
    ArchiveByteSource, ArchiveError, ArchiveFormat, ArchiveIndex, BytesSource, LinkPointsAt, QuarantineReason,
};

/// Two packages in one, each under its own folder.
const PRODUCT: &[u8] = include_bytes!("fixtures/product.pkg");

fn source(package: &[u8]) -> Arc<dyn ArchiveByteSource> {
    Arc::new(BytesSource::new(package.to_vec()))
}

fn opened(package: &[u8]) -> ArchiveIndex {
    ArchiveIndex::parse(source(package), ArchiveFormat::Pkg, None).expect("opens")
}

fn refusal(package: &[u8]) -> ArchiveError {
    ArchiveIndex::parse(source(package), ArchiveFormat::Pkg, None).expect_err("refused")
}

fn names(index: &ArchiveIndex, folder: &str) -> Vec<String> {
    let listed = index.list(folder).expect("a folder");
    listed.into_iter().map(|node| node.name).collect()
}

async fn read(package: &[u8], index: &ArchiveIndex, path: &str) -> Result<Vec<u8>, ArchiveError> {
    let mut reader = index.open_read(path, source(package), None, &Runtime::current())?;
    let mut bytes = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        bytes.extend(chunk?);
    }
    Ok(bytes)
}

#[tokio::test]
async fn a_package_lists_its_parts_and_they_read() {
    let index = opened(PRODUCT);
    assert_eq!(names(&index, ""), ["tiny-pbzx.pkg", "tiny.pkg", "Distribution"]);
    assert!(names(&index, "tiny.pkg").contains(&"PackageInfo".to_string()));
    let node = index.get("Distribution").expect("there");
    assert_eq!(node.size, Some(1214));
    let text = read(PRODUCT, &index, "Distribution").await.expect("reads");
    assert_eq!(text.len(), 1214);
    assert!(text.starts_with(b"<?xml"));
    // Its list says 1970.
    assert_eq!(index.get("tiny.pkg").expect("there").modified, None);
    // What the package has of its own on the outer files doesn't stand in for theirs.
    let info = index.get("tiny.pkg/Bom").expect("there");
    assert_eq!((info.mode, info.modified.is_some()), (Some(0o644), true));
}

#[test]
fn a_name_is_read_with_its_entities_and_nothing_else_named() {
    let package = Package::new()
        .raw(
            "<file><ea><name>not.this</name><offset>7</offset></ea><name>a &amp; b&#33;</name>\
             <name>later</name><type>file</type></file>",
        )
        .build();
    assert_eq!(names(&opened(&package), ""), ["a & b!"]);
}

#[test]
fn a_name_that_leads_elsewhere_never_gets_into_the_tree() {
    let package = Package::new()
        .raw("<file><name>../../evil</name><type>file</type></file>")
        .raw("<file><name>..</name><type>directory</type><file><name>in</name><type>file</type></file></file>")
        .raw("<file><name>/etc/passwd</name><type>file</type></file>")
        .build();
    let index = opened(&package);
    // An absolute one stays inside, as in every archive.
    assert_eq!(names(&index, ""), ["etc"]);
    let refused: Vec<_> = index.quarantined().iter().map(|(_, reason)| *reason).collect();
    assert_eq!(refused, [QuarantineReason::ParentTraversal; 3]);
}

#[tokio::test]
async fn a_link_is_text_alone() {
    let package = Package::new()
        .raw("<file><name>l</name><type>symlink</type><link type=\"file\">../../outside</link></file>")
        .raw("<file><name>pipe</name><type>fifo</type></file>")
        .build();
    let index = opened(&package);
    assert_eq!(names(&index, ""), ["l"]);
    let target = index
        .link_target("l", source(&package), None, &Runtime::current())
        .await;
    assert_eq!(target, Ok(Some(LinkPointsAt::Target("../../outside".into()))));
    assert!(matches!(
        read(&package, &index, "l").await,
        Err(ArchiveError::IsALink(_))
    ));
}

#[tokio::test]
async fn a_name_held_twice_is_its_later_file() {
    let package = Package::new().file("a", b"first").file("a", b"second").build();
    let index = opened(&package);
    assert_eq!(names(&index, ""), ["a"]);
    assert_eq!(read(&package, &index, "a").await.expect("reads"), b"second");
}

/// Each says something about its content that isn't so.
#[tokio::test]
async fn a_file_that_lies_about_its_content_ends_in_an_error() {
    let content = b"hello world";
    let sum = hex(&<sha2::Sha256 as sha2::Digest>::digest(content));
    let packed = zlib(content);
    let file = |len: usize, size: u64, encoding: &str, sum: &str| {
        let mut package = Package::new().raw(&format!(
            "<file><name>f</name><type>file</type><data><offset>20</offset><length>{len}</length>\
             <size>{size}</size><encoding style=\"{encoding}\"/>\
             <extracted-checksum style=\"sha256\">{sum}</extracted-checksum></data></file>"
        ));
        package.heap.extend_from_slice(&packed);
        package.build()
    };
    let len = packed.len();
    let gzip = "application/x-gzip";
    let honest = file(len, 11, gzip, &sum);
    assert_eq!(read(&honest, &opened(&honest), "f").await.expect("reads"), content);
    for (what, package) in [
        ("too short", file(len, 12, gzip, &sum)),
        ("too long", file(len, 10, gzip, &sum)),
        ("the longest there is", file(len, u64::MAX, gzip, &sum)),
        (
            "another checksum",
            file(len, 11, gzip, &sum.replace(&sum[..2], "zz")[..].replace("zz", "00")),
        ),
        ("cut off", file(len - 6, 11, gzip, &sum)),
        ("not packed at all", file(len, 11, "application/octet-stream", &sum)),
        (
            "past the file's end",
            file(usize::MAX, 500, "application/octet-stream", &sum),
        ),
    ] {
        let answer = read(&package, &opened(&package), "f").await;
        assert!(matches!(answer, Err(ArchiveError::Corrupt(_))), "{what}: {answer:?}");
    }
    let unknown = file(len, 11, "application/x-new", &sum);
    let answer = read(&unknown, &opened(&unknown), "f").await;
    assert!(matches!(answer, Err(ArchiveError::Unsupported(_))), "{answer:?}");
}

/// A few hundred bytes that unpack to 11 MB of zeros, with a size that says 5.
#[tokio::test]
async fn a_file_that_unpacks_without_end_stops_at_its_size() {
    let mut package = Package::new();
    let packed = zlib(&vec![0; 11_000_000]);
    package = package.raw(&format!(
        "<file><name>f</name><data><offset>20</offset><length>{}</length><size>5</size>\
         <encoding style=\"application/x-gzip\"/></data></file>",
        packed.len()
    ));
    package.heap.extend(packed);
    let package = package.build();
    let index = opened(&package);
    let mut reader = index
        .open_read("f", source(&package), None, &Runtime::current())
        .expect("opens");
    let mut read = 0;
    let error = loop {
        match reader.next_chunk().await.expect("an answer") {
            Ok(chunk) => read += chunk.len(),
            Err(error) => break error,
        }
    };
    assert_eq!(read, 5);
    assert!(matches!(error, ArchiveError::Corrupt(_)), "{error:?}");
}

#[test]
fn a_list_that_isnt_one_is_refused() {
    let list = b"<xar><toc></toc></xar>";
    let whole = with_document(list, list.len() as u64, b"");
    assert_eq!(names(&opened(&whole), ""), Vec::<String>::new());
    let mut newer = whole.clone();
    newer[7] = 2;
    assert!(matches!(refusal(&newer), ArchiveError::Unsupported(_)));
    assert_eq!(refusal(b"PK\x03\x04 and more"), ArchiveError::NotAnArchive);
    assert_eq!(refusal(b""), ArchiveError::NotAnArchive);

    let bomb = b"<!DOCTYPE x [<!ENTITY a \"aaaa\"><!ENTITY b \"&a;&a;\">]><xar><toc>&b;</toc></xar>";
    for (what, package) in [
        ("its header alone", whole[..20].to_vec()),
        ("cut off in its list", whole[..whole.len() - 4].to_vec()),
        ("longer than it says", with_document(list, 5, b"")),
        ("shorter than it says", with_document(list, 500, b"")),
        ("never closed", with_document(b"<xar><toc>", 10, b"")),
        ("closed twice", with_document(b"<xar></xar></toc>", 17, b"")),
        ("not text", with_document(b"\xff\xfe", 2, b"")),
        ("entities of its own", with_document(bomb, bomb.len() as u64, b"")),
        ("a file without a name", Package::new().raw("<file/>").build()),
        (
            "an odd number",
            Package::new()
                .raw("<file><name>a</name><data><size>-1</size></data></file>")
                .build(),
        ),
    ] {
        let refusal = refusal(&package);
        assert!(matches!(refusal, ArchiveError::Corrupt(_)), "{what}: {refusal:?}");
    }
}

#[test]
fn a_list_past_the_limits_is_refused() {
    let list = b"<xar/>";
    let too_large = |refusal: ArchiveError| matches!(refusal, ArchiveError::TooLarge(_));
    assert!(too_large(refusal(&with_document(list, 1 << 40, b""))));
    let deep = "<a>".repeat(100_000);
    assert!(too_large(refusal(&Package::new().raw(&deep).build())));

    // Each folder is in the one before, so the paths grow by the square.
    let mut packed_len_lies = with_document(list, list.len() as u64, b"");
    packed_len_lies[8..16].copy_from_slice(&u64::MAX.to_be_bytes());
    assert!(too_large(refusal(&packed_len_lies)));
}

//! The files inside a package's payloads: ones `pkgbuild` packed (macOS 27.0.1) in each of its
//! ways, and hostile ones.

use std::io::Write as _;
use std::sync::Arc;

use cmdr_fs::rt::Runtime;

use super::super::index::{EntryStore, build_index};
use super::super::sidecars::SidecarLayout;
use super::test_packages::{Cpio, Package, gzip, pbzx};
use super::{PkgStore, parse_in_pieces_of};
use crate::{
    ArchiveByteSource, ArchiveError, ArchiveFormat, ArchiveIndex, BytesSource, LinkPointsAt, QuarantineReason,
};

const GZIP: &[u8] = include_bytes!("fixtures/tiny.pkg");
const PBZX: &[u8] = include_bytes!("fixtures/tiny-pbzx.pkg");
const LARGE: &[u8] = include_bytes!("fixtures/tiny-large.pkg");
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

/// A package whose `Payload` is `bytes`.
fn holding(bytes: &[u8]) -> Vec<u8> {
    Package::new().file("Payload", bytes).build()
}

fn xz(bytes: &[u8]) -> Vec<u8> {
    let mut writer =
        lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::with_preset(6)).expect("a preset is valid");
    writer.write_all(bytes).expect("packs");
    writer.finish().expect("packs")
}

/// Every path under `folder`, folders with a `/`.
fn tree(index: &ArchiveIndex, folder: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let mut pending = vec![folder.to_string()];
    while let Some(folder) = pending.pop() {
        for node in index.list(&folder).expect("a folder") {
            if node.is_dir {
                paths.push(format!("{}/", node.path));
                pending.push(node.path);
            } else {
                paths.push(node.path);
            }
        }
    }
    paths.sort();
    paths
}

async fn read(package: &[u8], index: &ArchiveIndex, path: &str) -> Result<Vec<u8>, ArchiveError> {
    let mut reader = index.open_read(path, source(package), None, &Runtime::current())?;
    let mut bytes = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        bytes.extend(chunk?);
    }
    Ok(bytes)
}

/// What a one-pass extract of all of `index` gives, in its order.
async fn extracted(package: &[u8], index: &ArchiveIndex) -> Result<Vec<(String, Vec<u8>)>, ArchiveError> {
    let mut reader = index.open_members_extract(&[""], source(package), None, &Runtime::current());
    let mut files = Vec::new();
    while let Some(member) = reader.next_member().await? {
        let mut bytes = Vec::new();
        while let Some(chunk) = reader.next_chunk().await? {
            bytes.extend(chunk);
        }
        files.push((member.inner_path, bytes));
    }
    Ok(files)
}

#[tokio::test]
async fn a_payload_is_a_folder_of_its_files_however_its_packed() {
    let data: Vec<u8> = (0..40_000_u64).map(|at| (at * at / 8 % 256) as u8).collect();
    for (package, payload) in [
        (GZIP, "Payload"),
        (PBZX, "Payload"),
        (LARGE, "LargeSegmentedPayload"),
        (PRODUCT, "tiny.pkg/Payload"),
        (PRODUCT, "tiny-pbzx.pkg/Payload"),
    ] {
        let index = opened(package);
        let at = |path: &str| format!("{payload}/{path}");
        assert_eq!(
            tree(&index, payload),
            [
                "Applications/",
                "Applications/Tiny.app/",
                "Applications/Tiny.app/Contents/",
                "Applications/Tiny.app/Contents/data.bin",
                "Applications/Tiny.app/Contents/\u{dc}ber.txt",
                "empty.bin",
                "usr/",
                "usr/local/",
                "usr/local/bin/",
                "usr/local/bin/escape",
                "usr/local/bin/link",
                "usr/local/bin/tool",
                "usr/local/bin/tool2",
            ]
            .map(at)
        );
        let tool = index.get(&at("usr/local/bin/tool")).expect("there");
        assert_eq!((tool.size, tool.mode), (Some(6), Some(0o755)));
        assert!(tool.modified.is_some());
        for (path, content) in [
            ("usr/local/bin/tool", &b"hello\n"[..]),
            ("usr/local/bin/tool2", b"hello\n"),
            ("empty.bin", b""),
            ("Applications/Tiny.app/Contents/\u{dc}ber.txt", b"x\n"),
            ("Applications/Tiny.app/Contents/data.bin", &data),
        ] {
            let bytes = read(package, &index, &at(path)).await.expect("reads");
            assert!(bytes == content, "{payload}/{path}: {} B", bytes.len());
        }
        // Its extended attributes come from the `._tool` beside it, which doesn't show.
        let xattrs = index
            .item_xattrs(&at("usr/local/bin/tool"), source(package), None, &Runtime::current())
            .await;
        assert!(
            xattrs
                .iter()
                .any(|xattr| xattr.name == "com.example.note" && xattr.value == b"kept"),
            "{xattrs:?}"
        );
        // A link that leads out of the package is text, like any other archive's.
        let target = index
            .link_target(&at("usr/local/bin/escape"), source(package), None, &Runtime::current())
            .await;
        assert_eq!(target, Ok(Some(LinkPointsAt::Target("../../outside".into()))));
    }
}

#[tokio::test]
async fn one_pass_gives_every_file_the_bytes_a_read_gives_it() {
    for package in [GZIP, PBZX, LARGE, PRODUCT] {
        let index = opened(package);
        let files = extracted(package, &index).await.expect("extracts");
        let listed = tree(&index, "").into_iter().filter(|path| !path.ends_with('/'));
        let links = listed
            .clone()
            .filter(|path| path.ends_with("link") || path.ends_with("escape"))
            .count();
        assert_eq!(files.len(), listed.count() - links, "{files:?}");
        for (path, bytes) in &files {
            assert!(&read(package, &index, path).await.expect("reads") == bytes, "{path}");
        }
        let names: Vec<&str> = files.iter().map(|(path, _)| path.as_str()).collect();
        let mut positions = index.stream_positions(&names);
        assert!(positions.iter().all(Option::is_some));
        let given = positions.clone();
        positions.sort();
        assert_eq!(given, positions, "the order it promised");
    }
}

/// The consumer passes a file over, as a copy does on a conflict it skips.
#[tokio::test]
async fn a_file_passed_over_leaves_the_next_one_whole() {
    let big = vec![7; 2_000_000];
    let list = Cpio::new()
        .file("./a", &big)
        .file("./b", b"after")
        .file("./c", &big)
        .done();
    let package = Package::new().file("first", &big).file("Payload", &gzip(&list)).build();
    let index = opened(&package);
    let mut reader = index.open_members_extract(&[""], source(&package), None, &Runtime::current());
    let mut seen = Vec::new();
    while let Some(member) = reader.next_member().await.expect("goes on") {
        if member.inner_path == "Payload/b" {
            assert_eq!(reader.next_chunk().await, Ok(Some(b"after".to_vec())));
        }
        seen.push(member.inner_path);
    }
    assert_eq!(seen, ["first", "Payload/a", "Payload/b", "Payload/c"]);
}

#[test]
fn a_name_that_leads_out_of_the_payload_never_gets_into_the_tree() {
    let list = Cpio::new()
        .file("../../evil", b"x")
        .file("./a/../../../evil", b"x")
        .file("/etc/passwd", b"x")
        .file("ok\\..\\..\\evil", b"x")
        .item(b"./pipe", 0o010_644, b"")
        .item(b"./disk", 0o060_644, b"")
        .done();
    let index = opened(&holding(&gzip(&list)));
    // An absolute one stays inside, as in every archive.
    assert_eq!(tree(&index, ""), ["Payload/", "Payload/etc/", "Payload/etc/passwd"]);
    let refused: Vec<_> = index.quarantined().iter().map(|(_, reason)| *reason).collect();
    assert_eq!(refused, [QuarantineReason::ParentTraversal; 3]);
}

#[tokio::test]
async fn a_link_with_a_target_nobody_can_use_has_none() {
    let long = "x".repeat(100_000);
    let list = Cpio::new()
        .item(b"./long", 0o120_755, long.as_bytes())
        .item(b"./empty", 0o120_755, b"")
        .item(b"./loop", 0o120_755, b"loop")
        .file("./after", b"still here")
        .done();
    let package = holding(&gzip(&list));
    let index = opened(&package);
    for (path, target) in [
        ("Payload/long", LinkPointsAt::Unreadable),
        ("Payload/empty", LinkPointsAt::Unreadable),
        ("Payload/loop", LinkPointsAt::Target("loop".into())),
    ] {
        let answer = index
            .link_target(path, source(&package), None, &Runtime::current())
            .await;
        assert_eq!(answer, Ok(Some(target)), "{path}");
    }
    assert_eq!(
        read(&package, &index, "Payload/after").await.expect("reads"),
        b"still here"
    );
}

/// A set-user-ID bit is the installer's to give.
#[test]
fn a_file_comes_without_the_bits_that_give_rights() {
    let list = Cpio::new().item(b"./tool", 0o104_755, b"x").done();
    let index = opened(&holding(&list));
    assert_eq!(index.get("Payload/tool").expect("there").mode, Some(0o755));
}

#[test]
fn a_payload_packed_in_an_unknown_way_stays_a_file() {
    for bytes in [&b"070701 the newer kind"[..], &gzip(b"a text"), b"", b"AA01", b"07"] {
        let package = Package::new()
            .file("Payload", bytes)
            .file("Notes", &gzip(&Cpio::new().done()))
            .build();
        assert_eq!(tree(&opened(&package), ""), ["Notes", "Payload"], "{bytes:?}");
    }
}

#[test]
fn a_damaged_payload_is_refused() {
    let list = Cpio::new().file("./a", &[b'a'; 5_000]).done();
    let packed = gzip(&list);
    let mut flipped = packed.clone();
    let sum_at = flipped.len() - 6;
    flipped[sum_at] ^= 1;
    let chunk = xz(&list);
    let whole = list.len() as u64;
    let short = |claimed: u64| Cpio::new().claiming(b"./a", 0o100_644, claimed, b"abc");
    let mut garbled = Cpio::new().file("./a", b"abc").0;
    garbled.extend_from_slice(&[b'9'; 200]);
    let mut endless_name = Cpio::new().file("./a", b"abc").0;
    let end = endless_name.len() - 4;
    endless_name[end] = b'x';
    for (what, payload) in [
        ("cut off", packed[..packed.len() / 2].to_vec()),
        ("its checksum is wrong", flipped),
        ("a list without an end", gzip(&Cpio::new().file("./a", b"abc").0)),
        ("a file longer than the payload", gzip(&short(0o77_777_777_777).0)),
        ("a list that turns into something else", garbled),
        ("a name without an end", endless_name),
        ("a pbzx chunk longer than it says", pbzx(&[(whole - 1, &chunk)])),
        ("a pbzx chunk shorter than it says", pbzx(&[(whole + 1, &chunk)])),
        ("a stored pbzx chunk of another length", pbzx(&[(whole + 1, &list)])),
        (
            "a pbzx chunk that isn't xz inside",
            pbzx(&[(whole, &chunk[..chunk.len() / 2])]),
        ),
        ("a pbzx stream cut off", {
            let stream = pbzx(&[(whole, &chunk)]);
            stream[..stream.len() - 9].to_vec()
        }),
        ("pbzx sizes cut off", [pbzx(&[(whole, &chunk)]), vec![0; 5]].concat()),
    ] {
        let refusal = refusal(&holding(&payload));
        assert!(matches!(refusal, ArchiveError::Corrupt(_)), "{what}: {refusal:?}");
    }
}

#[test]
fn pbzx_chunks_join_into_one_list() {
    let list = Cpio::new().file("./a", &[b'a'; 5_000]).done();
    let (first, rest) = list.split_at(3_000);
    // `xz` gained nothing on the second, so it's stored as it is.
    let payload = pbzx(&[(first.len() as u64, &xz(first)), (0, b""), (rest.len() as u64, rest)]);
    assert_eq!(tree(&opened(&holding(&payload)), ""), ["Payload/", "Payload/a"]);
}

/// A chunk is held in memory whole, so what it says it takes has a limit.
#[test]
fn a_huge_pbzx_chunk_is_refused_before_its_read() {
    let mut stored = pbzx(&[(5, b"")]);
    let at = stored.len() - 8;
    stored[at..].copy_from_slice(&(1_u64 << 40).to_be_bytes());
    for payload in [stored, pbzx(&[(u64::MAX, b"070707")])] {
        let refusal = refusal(&holding(&payload));
        assert!(matches!(refusal, ArchiveError::TooLarge(_)), "{refusal:?}");
    }
}

/// A few hundred bytes that each name the same payload would have it unpacked once for each.
#[test]
fn payloads_that_share_their_bytes_are_refused() {
    let packed = gzip(&Cpio::new().file("./a", &vec![0; 1_000_000]).done());
    let mut package = Package::new();
    for at in 0..50 {
        package = package.raw(&format!(
            "<file><name>{at}</name><type>directory</type><file><name>Payload</name><data><offset>20</offset>\
             <length>{len}</length><size>{len}</size></data></file></file>",
            len = packed.len(),
        ));
    }
    package.heap.extend(packed);
    let refusal = refusal(&package.build());
    assert!(matches!(refusal, ArchiveError::Corrupt(_)), "{refusal:?}");
}

/// `pkgbuild --large-payload` cuts a file into pieces of 1 GiB, each with a header of its own.
#[tokio::test]
async fn a_big_file_in_pieces_is_one_file() {
    let content: Vec<u8> = (0..=255).cycle().take(1_000).collect();
    let in_pieces = |mut list: Cpio, name: &str, content: &[u8]| {
        for piece in content.chunks(300) {
            list = list.file(name, piece);
        }
        list
    };
    let list = in_pieces(Cpio::new().file("./small", b"first"), "./big", &content);
    // Exactly two pieces, then exactly one.
    let list = in_pieces(list, "./even", &content[..600]);
    let list = in_pieces(list, "./one", &content[..300]).file("./last", b"end").done();
    for (name, is_joined) in [("LargeSegmentedPayload", true), ("Payload", false)] {
        let package = Package::new().file(name, &gzip(&list)).build();
        let (entries, contents) = parse_in_pieces_of(&source(&package), 300).expect("opens");
        let index = build_index(entries, SidecarLayout::Siblings)
            .expect("a tree")
            .into_index(|members| EntryStore::Pkg(PkgStore::new(contents, members)));
        if !is_joined {
            // The later of a name held twice, as in a tar.
            let big = read(&package, &index, "Payload/big").await.expect("reads");
            assert_eq!(big, content[900..]);
            continue;
        }
        let want = [
            ("small", &b"first"[..]),
            ("big", &content),
            ("even", &content[..600]),
            ("one", &content[..300]),
            ("last", b"end"),
        ]
        .map(|(path, bytes)| (format!("{name}/{path}"), bytes.to_vec()));
        assert_eq!(extracted(&package, &index).await.expect("extracts"), want);
        for (path, bytes) in &want {
            assert_eq!(index.get(path).expect("there").size, Some(bytes.len() as u64));
            assert_eq!(&read(&package, &index, path).await.expect("reads"), bytes, "{path}");
        }
    }
}

/// An old package's names may be in the code page of the machine it was made on.
#[test]
fn a_name_that_isnt_utf_8_is_decoded() {
    let list = Cpio::new().item(b"./caf\xe9.txt", 0o100_644, b"x").done();
    let index = opened(&holding(&gzip(&list)));
    assert_eq!(tree(&index, ""), ["Payload/", "Payload/caf\u{e9}.txt"]);
}

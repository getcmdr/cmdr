//! A tar's member names that aren't UTF-8 (a tarball made on a Latin-1 or a
//! Shift_JIS system): they decode, so each keeps its own row and its own bytes,
//! and they never change how the archive's UTF-8 names read (#1897). Every case
//! runs on a plain tar (random access) and a `.tar.gz` (one forward stream).

use std::io::Write;
use std::sync::Arc;

use cmdr_fs::metadata::Xattr;
use cmdr_fs::rt::Runtime;
use tar::EntryType;

use super::{ArchiveByteSource, ArchiveFormat, ArchiveIndex, BytesSource, TarCodec};
use crate::apple_double;

const CODECS: [TarCodec; 2] = [TarCodec::Plain, TarCodec::Gzip];

/// Where a member's name is written.
#[derive(Clone, Copy)]
enum NameIn {
    /// The header's own 100-byte field.
    Header,
    /// A GNU long-name record in front of the header.
    GnuLongName,
    /// A pax `path` record in front of the header.
    PaxPath,
}

struct Member<'a> {
    name: &'a [u8],
    kind: EntryType,
    data: &'a [u8],
    name_in: NameIn,
}

fn file<'a>(name: &'a [u8], data: &'a [u8]) -> Member<'a> {
    Member {
        name,
        kind: EntryType::Regular,
        data,
        name_in: NameIn::Header,
    }
}

fn header(name: &[u8], kind: EntryType, size: usize) -> ::tar::Header {
    let mut header = ::tar::Header::new_ustar();
    // The raw field: the `tar` crate's own setters want a `Path`, and drop a
    // file name's trailing slash.
    header.as_old_mut().name[..name.len()].copy_from_slice(name);
    header.set_entry_type(kind);
    header.set_mode(0o644);
    header.set_size(size as u64);
    header.set_cksum();
    header
}

fn tar_of(codec: TarCodec, members: &[Member]) -> Vec<u8> {
    let mut builder = ::tar::Builder::new(Vec::new());
    for member in members {
        let field: &[u8] = match member.name_in {
            NameIn::Header => member.name,
            NameIn::GnuLongName => {
                let record = [member.name, b"\0"].concat();
                builder
                    .append(
                        &header(b"././@LongLink", EntryType::GNULongName, record.len()),
                        record.as_slice(),
                    )
                    .expect("append the long name");
                b"cut-short"
            }
            NameIn::PaxPath => {
                builder
                    .append_pax_extensions([("path", member.name)])
                    .expect("append the pax record");
                b"cut-short"
            }
        };
        builder
            .append(&header(field, member.kind, member.data.len()), member.data)
            .expect("append the member");
    }
    let plain = builder.into_inner().expect("finish the tar");
    match codec {
        TarCodec::Plain => plain,
        TarCodec::Gzip => {
            let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
            gz.write_all(&plain).expect("gzip");
            gz.finish().expect("gzip")
        }
        other => unreachable!("no case builds a {other:?} tar"),
    }
}

fn parse(codec: TarCodec, members: &[Member]) -> (ArchiveIndex, Arc<dyn ArchiveByteSource>) {
    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(tar_of(codec, members)));
    let index = ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::Tar(codec), None).expect("parse the tar");
    (index, source)
}

fn listed(index: &ArchiveIndex, dir: &str) -> Vec<String> {
    let mut names: Vec<String> = index
        .list(dir)
        .expect("the folder lists")
        .into_iter()
        .map(|node| node.name)
        .collect();
    names.sort();
    names
}

async fn read(index: &ArchiveIndex, source: &Arc<dyn ArchiveByteSource>, inner: &str) -> Vec<u8> {
    let mut reader = index
        .open_read(inner, Arc::clone(source), None, &Runtime::current())
        .expect("the member opens");
    let mut bytes = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        bytes.extend_from_slice(&chunk.expect("a chunk"));
    }
    bytes
}

/// Every file the one-pass extract of `root` delivers, in order, with its bytes.
async fn extracted(index: &ArchiveIndex, source: Arc<dyn ArchiveByteSource>, root: &str) -> Vec<(String, Vec<u8>)> {
    let mut extract = index.open_subtree_extract(root, source, None, &Runtime::current());
    let mut got = Vec::new();
    while let Some(member) = extract.next_member().await.expect("a member") {
        let mut bytes = Vec::new();
        while let Some(chunk) = extract.next_chunk().await.expect("a chunk") {
            bytes.extend_from_slice(&chunk);
        }
        got.push((member.inner_path, bytes));
    }
    got
}

#[tokio::test]
async fn two_latin1_names_list_apart_and_each_reads_its_own_bytes() {
    for codec in CODECS {
        let (index, source) = parse(codec, &[file(b"a\xE9", b"acute"), file(b"a\xE8", b"grave!")]);

        assert_eq!(listed(&index, ""), ["a\u{e8}", "a\u{e9}"], "{codec:?}");
        assert_eq!(read(&index, &source, "a\u{e9}").await, b"acute", "{codec:?}");
        assert_eq!(read(&index, &source, "a\u{e8}").await, b"grave!", "{codec:?}");
    }
}

#[tokio::test]
async fn the_one_pass_extract_hands_each_latin1_member_its_own_bytes() {
    let (index, source) = parse(
        TarCodec::Gzip,
        &[file(b"d\xE9/a\xE9", b"acute"), file(b"d\xE9/a\xE8", b"grave!")],
    );

    assert_eq!(
        extracted(&index, source, "d\u{e9}").await,
        [
            ("d\u{e9}/a\u{e9}".to_string(), b"acute".to_vec()),
            ("d\u{e9}/a\u{e8}".to_string(), b"grave!".to_vec()),
        ]
    );
}

/// One bad name must not turn the good ones into mojibake.
#[tokio::test]
async fn utf8_names_stay_as_they_are_next_to_a_latin1_one() {
    for codec in CODECS {
        let (index, source) = parse(
            codec,
            &[
                file("na\u{ef}ve.txt".as_bytes(), b"utf-8"),
                file(b"caf\xE9.txt", b"latin-1"),
                file("\u{8868}.txt".as_bytes(), b"kanji"),
                file(b"plain.txt", b"ascii"),
            ],
        );

        assert_eq!(
            listed(&index, ""),
            ["caf\u{e9}.txt", "na\u{ef}ve.txt", "plain.txt", "\u{8868}.txt"],
            "{codec:?}"
        );
        assert_eq!(read(&index, &source, "na\u{ef}ve.txt").await, b"utf-8", "{codec:?}");
        assert_eq!(read(&index, &source, "caf\u{e9}.txt").await, b"latin-1", "{codec:?}");
        assert_eq!(read(&index, &source, "\u{8868}.txt").await, b"kanji", "{codec:?}");
    }
}

/// Two files whose names decode alike: neither may vanish, from the listing or
/// from an extract.
#[tokio::test]
async fn a_latin1_name_that_decodes_to_a_utf8_one_keeps_a_row_of_its_own() {
    let members = [
        file(b"d/caf\xE9.txt", b"latin-1"),
        file("d/caf\u{e9}.txt".as_bytes(), b"utf-8"),
    ];
    for codec in CODECS {
        let (index, source) = parse(codec, &members);

        assert_eq!(listed(&index, "d"), ["caf\u{e9} (1).txt", "caf\u{e9}.txt"], "{codec:?}");
        assert_eq!(read(&index, &source, "d/caf\u{e9}.txt").await, b"utf-8", "{codec:?}");
        assert_eq!(
            read(&index, &source, "d/caf\u{e9} (1).txt").await,
            b"latin-1",
            "{codec:?}"
        );
    }
    let (index, source) = parse(TarCodec::Gzip, &members);
    assert_eq!(
        extracted(&index, source, "d").await,
        [
            ("d/caf\u{e9} (1).txt".to_string(), b"latin-1".to_vec()),
            ("d/caf\u{e9}.txt".to_string(), b"utf-8".to_vec()),
        ]
    );
}

/// A folder says so by its type or by its trailing slash alone (a pre-POSIX tar).
#[tokio::test]
async fn a_folder_with_a_latin1_name_lists_its_children() {
    for codec in CODECS {
        for kind in [EntryType::Directory, EntryType::Regular] {
            let folder = Member {
                kind,
                ..file(b"d\xE9/", b"")
            };
            let (index, source) = parse(codec, &[folder, file(b"d\xE9/inner.txt", b"inside")]);

            assert_eq!(listed(&index, ""), ["d\u{e9}"], "{codec:?} {kind:?}");
            assert!(index.is_directory("d\u{e9}").expect("it exists"), "{codec:?} {kind:?}");
            assert_eq!(listed(&index, "d\u{e9}"), ["inner.txt"], "{codec:?} {kind:?}");
            assert_eq!(read(&index, &source, "d\u{e9}/inner.txt").await, b"inside", "{codec:?}");
        }
        // With no children to imply it, the folder's own entry is all there is.
        let (index, _) = parse(codec, &[file(b"empty\xE9/", b"")]);
        assert!(index.is_directory("empty\u{e9}").expect("it exists"), "{codec:?}");
    }
}

/// An accented byte and the letter after it are often valid Shift_JIS, so each of
/// these alone in a tar would read as kanji, or as a character no font has, and
/// lose the letter. The first four are the names in GNU's own aspell
/// dictionaries (`aspell-es-0.50-2.tar.bz2` and its siblings).
#[tokio::test]
async fn a_latin1_name_alone_in_a_tar_never_reads_as_japanese() {
    for codec in CODECS {
        for (name, shown) in [
            (b"espa\xF1ol.alias".as_slice(), "espa\u{f1}ol.alias"),
            (b"\xEDslenska.alias", "\u{ed}slenska.alias"),
            (b"bokm\xE5l.alias", "bokm\u{e5}l.alias"),
            (b"portugu\xEAs.alias", "portugu\u{ea}s.alias"),
            (b"\xDCbersicht.pdf", "\u{dc}bersicht.pdf"),
            (b"Hyv\xE4\xE4.txt", "Hyv\u{e4}\u{e4}.txt"),
        ] {
            let (index, source) = parse(codec, &[file(name, b"mine")]);

            assert_eq!(listed(&index, ""), [shown], "{codec:?}");
            assert_eq!(read(&index, &source, shown).await, b"mine", "{codec:?}");
        }
    }
}

/// One name only Shift_JIS explains settles it for the others, half-width
/// katakana (`ﾃｽﾄ`, all bytes Latin-1 has letters for) included.
#[test]
fn one_plainly_japanese_name_makes_the_whole_tar_shift_jis() {
    for codec in CODECS {
        let (index, _) = parse(codec, &[file(b"\xC3\xBD\xC4.txt", b""), file(b"\x93\xFA.txt", b"")]);

        assert_eq!(
            listed(&index, ""),
            ["\u{65e5}.txt", "\u{ff83}\u{ff7d}\u{ff84}.txt"],
            "{codec:?}"
        );
    }
}

/// `表` is `95 5C`, so its second byte is a `\`: a name split before decoding
/// would grow a folder.
#[tokio::test]
async fn shift_jis_names_read_as_shift_jis_and_are_never_cut_at_a_trail_byte() {
    for codec in CODECS {
        let (index, source) = parse(codec, &[file(b"\x95\x5C.txt", b"table"), file(b"\x93\xFA.txt", b"day")]);

        assert_eq!(listed(&index, ""), ["\u{65e5}.txt", "\u{8868}.txt"], "{codec:?}");
        assert_eq!(read(&index, &source, "\u{8868}.txt").await, b"table", "{codec:?}");
    }
}

#[tokio::test]
async fn a_latin1_name_in_a_long_name_record_decodes_too() {
    let long = [[b'x'; 150].as_slice(), b"\xE9e"].concat();
    let shown = format!("{}\u{e9}e", "x".repeat(150));
    for codec in CODECS {
        for name_in in [NameIn::GnuLongName, NameIn::PaxPath] {
            let member = Member {
                name_in,
                ..file(&long, b"long")
            };
            let (index, source) = parse(codec, &[member]);

            assert_eq!(listed(&index, ""), [shown.as_str()], "{codec:?}");
            assert_eq!(read(&index, &source, &shown).await, b"long", "{codec:?}");
        }
    }
}

#[tokio::test]
async fn a_latin1_sidecar_pairs_with_its_latin1_item() {
    let tag = Xattr {
        name: "com.example.tag".into(),
        value: b"red".to_vec(),
    };
    let sidecar = apple_double::build(std::slice::from_ref(&tag));
    for codec in CODECS {
        let (index, source) = parse(
            codec,
            &[file(b"d\xE9/._a\xE9", &sidecar), file(b"d\xE9/a\xE9", b"item")],
        );

        assert_eq!(
            listed(&index, "d\u{e9}"),
            ["a\u{e9}"],
            "the sidecar is hidden: {codec:?}"
        );
        let xattrs = index
            .item_xattrs("d\u{e9}/a\u{e9}", source, None, &Runtime::current())
            .await;
        assert_eq!(xattrs, std::slice::from_ref(&tag), "{codec:?}");
    }
}

/// Decoding comes before the sanitizer, so a traversal stays refused.
#[test]
fn a_latin1_traversal_name_is_quarantined() {
    for codec in CODECS {
        let (index, _) = parse(codec, &[file(b"../\xE9vil.txt", b"pwned"), file(b"ok\xE9", b"ok")]);

        assert_eq!(listed(&index, ""), ["ok\u{e9}"], "{codec:?}");
        assert_eq!(index.quarantined().len(), 1, "{codec:?}");
    }
}

/// Past 8 GiB a file's size doesn't fit the header, so a pax tar puts it in a
/// record and leaves 0 (GNU tar 1.35) or a cut-off number (bsdtar 3.7.2) there.
#[tokio::test]
async fn a_size_in_a_pax_record_is_the_size() {
    let mut builder = ::tar::Builder::new(Vec::new());
    builder
        .append_pax_extensions([("size", b"8".as_slice())])
        .expect("append the pax record");
    let mut tar = builder.get_ref().clone();
    tar.extend_from_slice(header(b"big", EntryType::Regular, 0).as_bytes());
    tar.extend_from_slice(b"contents");
    tar.resize(tar.len().next_multiple_of(512) + 1024, 0);

    let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(tar));
    let index =
        ArchiveIndex::parse(Arc::clone(&source), ArchiveFormat::Tar(TarCodec::Plain), None).expect("parse the tar");
    assert_eq!(index.get("big").expect("listed").size, Some(8));
    assert_eq!(read(&index, &source, "big").await, b"contents");
}

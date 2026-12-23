//! Links: what each format says of where one points, that none ever has bytes, and what
//! a target nobody can use comes to. The archives are `test_fixtures::links_archive`'s
//! and, for what tools write, real ones.

use super::super::format::format_for_name;
use super::super::source::BytesSource;
use super::super::tar_fixtures::{self, FILE, SYMLINK, link, member, tar_of};
use super::super::{ArchiveFormat, TarCodec};
use super::*;
use crate::test_fixtures::{LinkItem, LinksFormat, lha_fixture, links_archive};

struct Opened {
    index: ArchiveIndex,
    source: Arc<dyn ArchiveByteSource>,
}

impl Opened {
    fn new(format: ArchiveFormat, bytes: Vec<u8>) -> Self {
        let source: Arc<dyn ArchiveByteSource> = Arc::new(BytesSource::new(bytes));
        let index = ArchiveIndex::parse(Arc::clone(&source), format, None).expect("parses");
        Self { index, source }
    }

    async fn target(&self, path: &str) -> Option<LinkPointsAt> {
        self.index
            .link_target(path, Arc::clone(&self.source), None, &Runtime::current())
            .await
            .unwrap_or_else(|e| panic!("{path}: {e}"))
    }
}

fn open(format: LinksFormat, items: &[LinkItem<'_>]) -> Opened {
    let read_as = format_for_name(format.file_name()).expect("a known name");
    Opened::new(read_as, links_archive(format, items))
}

fn at(target: &str) -> Option<LinkPointsAt> {
    Some(LinkPointsAt::Target(Arc::from(target)))
}

#[tokio::test]
async fn every_format_says_where_a_link_points_exactly_as_stored() {
    let targets = [
        "file.txt",
        "../../outside",
        "/etc/hosts",
        "Versions/Current/Framework",
        "a//b/./c/",
        "with\nnewline",
        "caf\u{e9} \u{65e5}\u{672c}",
        "back\\slash",
    ];
    for format in LinksFormat::ALL {
        let names: Vec<String> = (0..targets.len()).map(|n| format!("d/link{n}")).collect();
        let mut items = vec![LinkItem::Dir("d"), LinkItem::File("d/file.txt", b"contents")];
        items.extend(
            names
                .iter()
                .zip(targets)
                .map(|(name, target)| LinkItem::Link(name, target.as_bytes())),
        );
        let archive = open(format, &items);
        for (name, target) in names.iter().zip(targets) {
            // LHa for UNIX reads a `\` as a separator.
            let target = match format {
                LinksFormat::Lha => target.replace('\\', "/"),
                _ => target.to_owned(),
            };
            let node = archive.index.get(name).expect("listed");
            assert!(node.is_symlink && !node.is_dir, "{format:?} {name}");
            assert_eq!(archive.target(name).await, at(&target), "{format:?} {target:?}");
        }
        assert_eq!(
            archive.target("d/file.txt").await,
            None,
            "{format:?}: a file is no link"
        );
        assert_eq!(archive.target("d").await, None, "{format:?}: nor is a folder");
    }
}

/// The stand-in this format's links used to come out as: an empty file, or one holding
/// the target. Alone and in a one-pass extract, whether it's asked for or lies in a
/// folder that is.
#[tokio::test]
async fn a_link_never_has_bytes_to_read() {
    for format in LinksFormat::ALL {
        let archive = open(
            format,
            &[LinkItem::Link("d/link", b"../x"), LinkItem::File("d/file", b"contents")],
        );
        let opened = archive
            .index
            .open_read("d/link", Arc::clone(&archive.source), None, &Runtime::current());
        assert!(
            matches!(opened, Err(ArchiveError::IsALink(ref path)) if path == "d/link"),
            "{format:?}: {opened:?}"
        );
        if !matches!(format, LinksFormat::TarGz | LinksFormat::SevenZ | LinksFormat::Rar) {
            continue;
        }
        for roots in [&["d"][..], &["d/link", "d/file"][..]] {
            let mut extract =
                archive
                    .index
                    .open_members_extract(roots, Arc::clone(&archive.source), None, &Runtime::current());
            let member = extract.next_member().await.expect("reads").expect("the file");
            assert_eq!(member.inner_path, "d/file", "{format:?} {roots:?}");
            assert_eq!(extract.next_member().await, Ok(None), "{format:?} {roots:?}");
        }
    }
}

#[tokio::test]
async fn a_target_nobody_can_use_is_unreadable() {
    let too_long = "x/".repeat(MAX_LINK_TARGET_BYTES / 2 + 1);
    let longest = "y".repeat(MAX_LINK_TARGET_BYTES);
    for format in LinksFormat::ALL {
        let mut items = vec![
            LinkItem::Link("empty", b""),
            LinkItem::Link("nul", b"safe\0/../evil"),
            LinkItem::Link("latin1", b"caf\xe9"),
            LinkItem::Link("good", b"file"),
        ];
        // A level 0 LZH header holds 255 bytes.
        let holds_long_ones = format != LinksFormat::Lha;
        if holds_long_ones {
            items.push(LinkItem::Link("too-long", too_long.as_bytes()));
            items.push(LinkItem::Link("longest", longest.as_bytes()));
        }
        let archive = open(format, &items);
        for name in ["empty", "nul"] {
            // A tar's header field ends at its NUL, as any reader takes it.
            if format == LinksFormat::Tar || format == LinksFormat::TarGz {
                continue;
            }
            assert_eq!(
                archive.target(name).await,
                Some(LinkPointsAt::Unreadable),
                "{format:?} {name}"
            );
        }
        if format != LinksFormat::Lha {
            assert_eq!(
                archive.target("latin1").await,
                Some(LinkPointsAt::Unreadable),
                "{format:?}: no name tells its encoding"
            );
        }
        if holds_long_ones {
            assert_eq!(
                archive.target("too-long").await,
                Some(LinkPointsAt::Unreadable),
                "{format:?}"
            );
            assert_eq!(archive.target("longest").await, at(&longest), "{format:?}");
        }
        assert_eq!(archive.target("good").await, at("file"), "{format:?}: the rest is fine");
    }
}

/// The later of two entries under one name is the one that counts, for its target too:
/// a link replaced by a file is a file, and the other way round.
#[tokio::test]
async fn of_two_entries_under_one_name_the_later_one_says_what_it_is() {
    // The zip and 7z writers refuse or merge repeated names.
    for format in [LinksFormat::Tar, LinksFormat::TarGz, LinksFormat::Rar, LinksFormat::Lha] {
        let archive = open(
            format,
            &[
                LinkItem::Link("twice", b"first"),
                LinkItem::Link("twice", b"second"),
                LinkItem::Link("then-a-file", b"elsewhere"),
                LinkItem::File("then-a-file", b"contents"),
                LinkItem::File("then-a-link", b"contents"),
                LinkItem::Link("then-a-link", b"target"),
            ],
        );
        assert_eq!(archive.target("twice").await, at("second"), "{format:?}");
        assert_eq!(archive.target("then-a-file").await, None, "{format:?}");
        assert_eq!(archive.target("then-a-link").await, at("target"), "{format:?}");
    }
}

/// Nothing lies behind a link: what an archive puts there is dropped with the tree's
/// usual rule, whichever comes first.
#[tokio::test]
async fn a_file_behind_a_link_of_the_same_archive_is_no_entry() {
    for format in LinksFormat::ALL {
        let link_first = open(
            format,
            &[LinkItem::Link("x", b"/tmp"), LinkItem::File("x/file", b"evil")],
        );
        assert!(link_first.index.get("x").expect("the link").is_symlink, "{format:?}");
        assert!(!link_first.index.exists("x/file"), "{format:?}");
        let folder_first = open(
            format,
            &[LinkItem::File("x/file", b"fine"), LinkItem::Link("x", b"/tmp")],
        );
        assert!(folder_first.index.get("x").expect("the folder").is_dir, "{format:?}");
        assert_eq!(folder_first.target("x").await, None, "{format:?}");
    }
}

/// A claimed size is a claim: a few compressed bytes can hold gigabytes, so a target is
/// read no further than a link can be long.
#[tokio::test]
async fn a_zip_link_that_unpacks_to_more_than_it_claims_reads_a_target_and_no_more() {
    let huge = vec![b'a'; 8 * 1024 * 1024];
    let mut bytes = links_archive(LinksFormat::Zip, &[LinkItem::Link("bomb", &huge)]);
    for (signature, size_at) in [(b"PK\x01\x02", 24), (b"PK\x03\x04", 22)] {
        let record = bytes.windows(4).position(|w| w == signature).expect("the record");
        bytes[record + size_at..record + size_at + 4].copy_from_slice(&7u32.to_le_bytes());
    }
    let archive = Opened::new(ArchiveFormat::Zip, bytes);
    let read = archive
        .index
        .link_target("bomb", Arc::clone(&archive.source), None, &Runtime::current())
        .await;
    assert!(
        matches!(read, Err(_) | Ok(Some(LinkPointsAt::Unreadable))),
        "never a target cut to size: {read:?}"
    );
}

/// A 7z's targets sit in one solid block, so reading each alone would decode the block
/// once per link.
#[tokio::test]
async fn a_7z_reads_all_its_targets_in_one_decode() {
    let names: Vec<String> = (0..50).map(|n| format!("link{n:02}")).collect();
    let mut items = vec![LinkItem::File("big", &[7; 200_000])];
    items.extend(names.iter().map(|name| LinkItem::Link(name, name.as_bytes())));
    let archive = open(LinksFormat::SevenZ, &items);
    for name in &names {
        assert_eq!(archive.target(name).await, at(name));
        assert_eq!(
            archive.index.targets_in_data().get().map(HashMap::len),
            Some(names.len()),
            "the first one read them all"
        );
    }
}

/// p7zip stores a link as its target with a Unix mode; a file kept online by a cloud
/// drive wears Windows' reparse-point attribute and is a file all the same.
#[tokio::test]
async fn a_7z_entry_is_a_link_by_its_unix_mode_alone() {
    let mut writer = sevenz_rust2::ArchiveWriter::new(std::io::Cursor::new(Vec::new())).expect("writer");
    let mut entry = sevenz_rust2::ArchiveEntry::new_file("online.txt");
    entry.has_windows_attributes = true;
    entry.windows_attributes = 0x400 | 0x20;
    writer
        .push_archive_entry(entry, Some(b"its contents".as_slice()))
        .expect("push");
    let bytes = writer.finish().expect("finish").into_inner();
    let archive = Opened::new(ArchiveFormat::SevenZ, bytes);
    assert_eq!(archive.target("online.txt").await, None);
}

/// What the tools really write, not only our builder. All three hold `file.txt`,
/// `sub/relative` to `../file.txt`, and `absolute` to `/nowhere/else`, made on Linux
/// (Ubuntu 24.04, 2026-12-23): `7z a -snl p7zip.7z .` and `7z a -snl -tzip p7zip.zip .`
/// (7-Zip 23.01), and `zip -qry -X info-zip.zip .` (Info-ZIP 3.0).
#[tokio::test]
async fn links_written_by_the_tools_point_where_they_did() {
    let written: [(&str, ArchiveFormat, &[u8]); 3] = [
        (
            "p7zip.7z",
            ArchiveFormat::SevenZ,
            include_bytes!("../../test-fixtures/links/p7zip.7z"),
        ),
        (
            "p7zip.zip",
            ArchiveFormat::Zip,
            include_bytes!("../../test-fixtures/links/p7zip.zip"),
        ),
        (
            "info-zip.zip",
            ArchiveFormat::Zip,
            include_bytes!("../../test-fixtures/links/info-zip.zip"),
        ),
    ];
    for (name, format, bytes) in written {
        let archive = Opened::new(format, bytes.to_vec());
        assert_eq!(archive.target("sub/relative").await, at("../file.txt"), "{name}");
        assert_eq!(archive.target("absolute").await, at("/nowhere/else"), "{name}");
        assert_eq!(archive.target("file.txt").await, None, "{name}");
    }
}

// ---- tar ------------------------------------------------------------------

async fn tar_target(tar: &[u8], path: &str) -> Vec<Option<LinkPointsAt>> {
    let mut answers = Vec::new();
    for codec in tar_fixtures::CODECS {
        let archive = tar_fixtures::open(codec, tar);
        let target = archive
            .index
            .link_target(path, Arc::clone(&archive.source), None, &Runtime::current())
            .await;
        answers.push(target.expect("a tar's targets are in its headers"));
    }
    answers
}

#[tokio::test]
async fn a_tars_hard_link_to_a_link_points_where_it_does() {
    let tar = tar_of(&[
        member(FILE, "t", "", "contents"),
        member(SYMLINK, "s", "../t", ""),
        link("l", "s"),
        link("m", "l"),
        // The name means the link that was there, whatever takes it later.
        member(SYMLINK, "s", "replaced", ""),
    ]);
    for path in ["l", "m"] {
        assert_eq!(tar_target(&tar, path).await, [at("../t"), at("../t")], "{path}");
    }
    assert_eq!(tar_target(&tar, "s").await, [at("replaced"), at("replaced")]);
}

/// ❗ The header's own field is cut off at 100 bytes, so a damaged record in front of a
/// link may have held its real target.
#[tokio::test]
async fn a_tars_link_behind_a_damaged_record_is_unreadable() {
    let tar = tar_of(&[member(SYMLINK, "s", "cut-off", "").raw_records("99 linkpath=lost")]);
    let unreadable = Some(LinkPointsAt::Unreadable);
    assert_eq!(tar_target(&tar, "s").await, [unreadable.clone(), unreadable]);
}

#[tokio::test]
async fn a_tars_pax_record_wins_over_the_header() {
    let tar = tar_of(&[member(SYMLINK, "s", "cut-off", "").records(&[("linkpath", b"the whole target")])]);
    assert_eq!(
        tar_target(&tar, "s").await,
        [at("the whole target"), at("the whole target")]
    );
}

/// The file it points at is listed under its decoded name, so a target left in the old
/// bytes would lead nowhere.
#[tokio::test]
async fn a_tars_target_in_an_old_encoding_reads_like_its_names() {
    let tar = tar_of(&[
        member(FILE, b"caf\xe9.txt", "", "contents"),
        member(SYMLINK, "s", b"caf\xe9.txt", ""),
    ]);
    assert!(tar_fixtures::open(TarCodec::Plain, &tar).index.exists("caf\u{e9}.txt"));
    assert_eq!(tar_target(&tar, "s").await, [at("caf\u{e9}.txt"), at("caf\u{e9}.txt")]);
}

/// `é.txt` in Latin-1 and in UTF-8 are two files, and one is numbered. A target in the
/// old bytes may mean either, so it's no guess.
#[tokio::test]
async fn a_tars_target_is_unreadable_when_names_were_numbered_apart() {
    let tar = tar_of(&[
        member(FILE, "\u{e9}.txt", "", "utf-8"),
        member(FILE, b"\xe9.txt", "", "latin-1"),
        member(SYMLINK, "s", b"\xe9.txt", ""),
        member(SYMLINK, "u", "\u{e9}.txt", ""),
    ]);
    let unreadable = Some(LinkPointsAt::Unreadable);
    assert_eq!(tar_target(&tar, "s").await, [unreadable.clone(), unreadable]);
    assert_eq!(
        tar_target(&tar, "u").await,
        [at("\u{e9}.txt"), at("\u{e9}.txt")],
        "text all along"
    );
}

// ---- LZH ------------------------------------------------------------------

/// LHa for UNIX splits `dir2/symlink1|../dir/x` at its last separator, target and all, so
/// the two halves have to meet again without a doubled one.
#[tokio::test]
async fn real_lzh_links_point_where_lha_wrote_them() {
    for name in ["header0", "header1", "header2", "lh6", "lh7", "withjunk"] {
        let archive = Opened::new(ArchiveFormat::Lha, lha_fixture(name).to_vec());
        assert_eq!(archive.target("dir2/symlink1").await, at("../file1"), "{name}");
        assert_eq!(archive.target("dir2/symlink2").await, at("../file2"), "{name}");
    }
    let archive = Opened::new(ArchiveFormat::Lha, lha_fixture("symlink_missing_target").to_vec());
    assert_eq!(archive.target("bad_symlink").await, Some(LinkPointsAt::Unreadable));
}

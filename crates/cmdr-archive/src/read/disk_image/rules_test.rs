//! The six rules of `docs/notes/disk-image-proof-2026-12.md`: what the library answers and
//! macOS doesn't. The sixth, damage that goes unnoticed, is `check_test.rs`.

use std::sync::Arc;

use atlas_fs_core::fs::{NodeKind, Owner, Timestamp};
use cmdr_fs::rt::Runtime;
use cmdr_fs::volume::DiskImageFault;

use super::super::link_target::LinkTarget;
use super::super::raw::{RawEntry, TreeLimits};
use super::images::{APFS_LZFSE, FakeItem, FakeVolume, HFS_BZIP2, image_of, item, near, paths, walked};
use super::{VolumeKind, facts, parse};
use crate::apple_double::{FINDER_INFO_XATTR, RESOURCE_FORK_XATTR};
use crate::{ArchiveError, ArchiveFormat, ArchiveIndex};

/// The one item of a volume of `kind`, as an entry.
fn entry_of(kind: VolumeKind, item: FakeItem) -> RawEntry {
    let image = image_of(vec![("Fake", kind, FakeVolume::of(vec![("item", item)]))]);
    let mut walked = walked(&image, TreeLimits::READER).expect("walks");
    walked.entries.pop().expect("one entry").0
}

fn xattrs_of(kind: VolumeKind, item: FakeItem) -> Result<Vec<(String, Vec<u8>)>, ArchiveError> {
    let node = item.metadata.node;
    let image = image_of(vec![("Fake", kind, FakeVolume::of(vec![("item", item)]))]);
    let _bound = image.bytes.bind(near(&[]), Arc::new(|| true));
    let held = facts::xattrs(&image.bytes, image.volumes[0].files.as_ref(), kind, node)?;
    Ok(held
        .into_iter()
        .map(|xattr| (xattr.name.to_string_lossy().into_owned(), xattr.value))
        .collect())
}

/// Rule 1. `codesign` refuses an app whose Finder info has the private fields in it.
#[test]
fn finder_info_loses_its_private_fields() {
    let mut info = [7; 32];
    let shown = facts::shown_finder_info(info, false).expect("something is left");
    assert_eq!(shown[..16], [7; 16]);
    assert_eq!(shown[16..24], [0; 8]);
    assert_eq!(shown[24..28], [7; 4]);
    assert_eq!(shown[28..], [0; 4]);
    assert_eq!(facts::shown_finder_info(info, true).expect("some")[..8], [0; 8]);

    info = [0; 32];
    info[20] = 1;
    assert_eq!(facts::shown_finder_info(info, false), None, "only private fields");

    let mut file = item(2, NodeKind::File);
    file.metadata.finder_info = Some(info);
    assert_eq!(xattrs_of(VolumeKind::HfsPlus, file.clone()), Ok(vec![]));
    file.metadata.finder_info = Some([7; 32]);
    let held = xattrs_of(VolumeKind::HfsPlus, file).expect("reads");
    assert_eq!(held, [(FINDER_INFO_XATTR.to_string(), shown.to_vec())]);
}

/// Rule 2. The library reads an APFS date before 1970 as the year 2262.
#[test]
fn an_apfs_date_before_1970_is_no_date() {
    let mut file = item(2, NodeKind::File);
    file.metadata.modified = Some(Timestamp::from_unix_nanos(i64::MAX));
    assert_eq!(entry_of(VolumeKind::Apfs, file.clone()).modified, None);
    file.metadata.modified = Some(Timestamp::from_unix(1_700_000_000, 5));
    assert_eq!(entry_of(VolumeKind::Apfs, file).modified, Some(1_700_000_000));
}

/// Rule 3, on real volumes. HFS+ holds `é` in two parts and Terminal's `:` as a `/`.
#[test]
fn names_come_as_macos_lists_them() {
    let names = |image: &[u8]| {
        let index = ArchiveIndex::parse(
            near(image),
            ArchiveFormat::DiskImage(cmdr_fs::archive_format::DiskImageKind::Dmg),
            None,
        )
        .expect("opens");
        let mut names: Vec<String> = index
            .list("")
            .expect("the root")
            .into_iter()
            .map(|node| node.name)
            .filter(|name| !name.starts_with('.'))
            .collect();
        names.sort_unstable();
        names
    };
    assert_eq!(
        names(HFS_BZIP2),
        ["Folder", "a\\b:c.txt", "escape", "e\u{301}.txt", "hello.txt", "link"]
    );
    let apfs = names(APFS_LZFSE);
    assert!(apfs.contains(&"a\\b:c.txt".to_string()), "{apfs:?}");
    assert!(
        apfs.iter().any(|name| name == "\u{e9}.txt" || name == "e\u{301}.txt"),
        "{apfs:?}"
    );
}

/// Rule 4.
#[test]
fn hfs_odds_and_ends_are_as_macos_shows_them() {
    let journal = FakeVolume::of(vec![
        (".journal", item(2, NodeKind::File)),
        (".journal_info_block", item(3, NodeKind::File)),
        (".hidden", item(4, NodeKind::File)),
    ]);
    let image = image_of(vec![("Fake", VolumeKind::HfsPlus, journal)]);
    assert_eq!(paths(&walked(&image, TreeLimits::READER).expect("walks")), [".hidden"]);

    let mut file = item(2, NodeKind::File);
    assert_eq!(entry_of(VolumeKind::HfsPlus, file.clone()).mode, Some(0o755));
    assert_eq!(entry_of(VolumeKind::Apfs, file.clone()).mode, None);
    file.metadata.owner = Some(Owner {
        user: 0,
        group: 0,
        mode: 0o104_755,
    });
    assert_eq!(
        entry_of(VolumeKind::HfsPlus, file.clone()).mode,
        Some(0o755),
        "no setuid out of a stranger's image"
    );
    file.metadata.modified = Some(Timestamp::from_unix(-5, 0));
    assert_eq!(entry_of(VolumeKind::HfsPlus, file.clone()).modified, Some(0));

    file.xattrs = vec![
        ("com.apple.system.Security".to_string(), 1, Some(vec![1])),
        ("com.apple.decmpfs".to_string(), 1, Some(vec![1])),
        ("com.example.note".to_string(), 2, Some(b"hi".to_vec())),
    ];
    file.metadata.resource_size = Some(3);
    file.resource_fork = vec![1, 2, 3];
    assert_eq!(
        xattrs_of(VolumeKind::HfsPlus, file),
        Ok(vec![
            ("com.example.note".to_string(), b"hi".to_vec()),
            (RESOURCE_FORK_XATTR.to_string(), vec![1, 2, 3]),
        ])
    );
}

/// Rule 5: a file packed in a way the library can't unpack is refused.
#[tokio::test]
async fn a_file_packed_an_unknown_way_is_refused() {
    let mut file = item(2, NodeKind::File);
    file.metadata.size = Some(4);
    let error = read(file).await.expect_err("nothing to give");
    assert!(
        matches!(
            &error,
            ArchiveError::DiskImage {
                fault: DiskImageFault::Unsupported,
                ..
            }
        ),
        "{error:?}"
    );
}

/// Rule 6's other half: the library answers no target, and no error, for damage under a link.
#[test]
fn a_link_that_points_nowhere_is_damage() {
    let volume = FakeVolume::of(vec![("link", item(2, NodeKind::Symlink))]);
    let image = image_of(vec![("Fake", VolumeKind::Apfs, volume)]);
    let error = walked(&image, TreeLimits::READER).err().expect("refused");
    assert!(
        matches!(
            &error,
            ArchiveError::DiskImage {
                fault: DiskImageFault::Damaged,
                ..
            }
        ),
        "{error:?}"
    );
    let mut link = item(2, NodeKind::Symlink);
    link.metadata.link_target = Some("bro\u{fffd}ken".to_string());
    assert_eq!(entry_of(VolumeKind::Apfs, link).link, Some(LinkTarget::Unreadable));
}

/// The one file `item` read through the store.
async fn read(item: FakeItem) -> Result<Vec<u8>, ArchiveError> {
    let size = item.metadata.size;
    let image = image_of(vec![("Fake", VolumeKind::Apfs, FakeVolume::of(vec![("item", item)]))]);
    let found = walked(&image, TreeLimits::READER)?;
    let files = found
        .entries
        .into_iter()
        .map(|(entry, member)| (Arc::from(entry.name.as_str()), member))
        .collect();
    let store = super::DiskImageStore::new(image, found.folders, files);
    let mut reader = store.open_read("item", size, near(&[]), &Runtime::current())?;
    let mut all = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        all.extend_from_slice(&chunk?);
    }
    Ok(all)
}

/// A size the volume lists and its file doesn't have, either way round.
#[tokio::test]
async fn a_file_of_another_size_than_listed_is_damage() {
    for (listed, held) in [(5, 4), (4, 5), (0, 1)] {
        let mut file = item(2, NodeKind::File);
        file.metadata.size = Some(listed);
        file.data = Some(vec![1; held]);
        let error = read(file).await.expect_err("refused");
        assert!(
            matches!(
                &error,
                ArchiveError::DiskImage {
                    fault: DiskImageFault::Damaged,
                    ..
                }
            ),
            "{listed} listed, {held} held: {error:?}"
        );
    }
    let mut file = item(2, NodeKind::File);
    file.metadata.size = Some(300_000);
    file.data = Some((0..300_000_u32).map(|n| n as u8).collect());
    assert_eq!(read(file.clone()).await.ok(), file.data);
}

/// An attribute that can't be read whole fails, so no file lands without one it had.
#[test]
fn an_attribute_that_doesnt_read_whole_is_damage() {
    for value in [None, Some(vec![1])] {
        let mut file = item(2, NodeKind::File);
        file.xattrs = vec![("com.example.note".to_string(), 2, value)];
        let error = xattrs_of(VolumeKind::Apfs, file).expect_err("refused");
        assert!(matches!(
            error,
            ArchiveError::DiskImage {
                fault: DiskImageFault::Damaged,
                ..
            }
        ));
    }
}

/// Real volumes list everything they hold, links as text.
#[test]
fn a_real_image_lists_what_was_put_in_it() {
    for (what, image) in super::images::REAL {
        let parsed = parse(near(image), TreeLimits::READER).expect(what);
        let entry = |name: &str| {
            parsed
                .entries
                .iter()
                .map(|(entry, _)| entry)
                .find(|entry| entry.name == name)
                .unwrap_or_else(|| panic!("{what}: {name}"))
        };
        assert_eq!(entry("hello.txt").mode, Some(0o755), "{what}");
        assert!(entry("Folder").is_dir, "{what}");
        assert!(entry("Folder/inner.txt").size.is_some(), "{what}");
        assert_eq!(entry("link").link, Some(LinkTarget::of_text("hello.txt")), "{what}");
        assert_eq!(
            entry("escape").link,
            Some(LinkTarget::of_text("../../outside")),
            "{what}"
        );
    }
}

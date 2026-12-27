//! The tag editor's read and write against real files: the data-safety core of named tags.

use super::*;
use crate::tags::{TAGS_XATTR, encode_tags_plist, parse_tags_plist};
use crate::tags_io::edit_tags;
use cmdr_fs::testing::{TestDir, test_volume_id};
use std::path::Path;

fn tag(name: &str, color: u8) -> TagRef {
    TagRef {
        name: name.to_string(),
        color,
    }
}

/// A test's own temp file, back as the native path it was made from.
fn native(path: &str) -> &Path {
    Path::new(path) // allowed-native-text: the test made this text from a `PathBuf` it owns
}

fn disk() -> Option<&'static VolumeId> {
    static ID: std::sync::LazyLock<VolumeId> = std::sync::LazyLock::new(|| test_volume_id("tag-editor-test-disk"));
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| {
        let volume =
            cmdr_local::LocalPosixVolume::local_folder("Disk", "/", cmdr_fs::volume::host::VolumeHost::detached());
        (from_app().volumes)().register(&ID, std::sync::Arc::new(volume));
    });
    Some(&ID)
}

fn file_with(dir: &TestDir, name: &str, tags: Option<&[TagRef]>) -> String {
    let file = dir.join(name);
    std::fs::write(&file, b"x").unwrap();
    if let Some(tags) = tags {
        xattr::set(&file, TAGS_XATTR, &encode_tags_plist(tags).unwrap()).unwrap();
    }
    file.to_string_lossy().into_owned()
}

fn tags_on(path: &str) -> Vec<TagRef> {
    xattr::get(native(path), TAGS_XATTR)
        .unwrap()
        .map(|bytes| parse_tags_plist(&bytes))
        .unwrap_or_default()
}

#[tokio::test]
async fn the_summary_counts_each_tag_once_per_file_across_spellings() {
    let dir = TestDir::new(&format!("tag_editor_summary_{}", std::process::id()));
    let a = file_with(&dir, "a.txt", Some(&[tag("Red", 6), tag("Project Alpha", 0)]));
    let b = file_with(
        &dir,
        "b.txt",
        Some(&[tag("red", 6), tag("RED", 6), tag("Client review", 4)]),
    );
    let c = file_with(&dir, "c.txt", None);
    let bad = file_with(&dir, "bad.txt", None);
    xattr::set(native(&bad), TAGS_XATTR, b"garbage").unwrap();

    let gone = file_with(&dir, "gone.txt", None);
    std::fs::remove_file(native(&gone)).unwrap();

    let summary = summarize(disk(), vec![a, b, c, bad, gone]).await;
    assert_eq!(summary.item_count, 5);
    assert_eq!(summary.gone, 1, "a file deleted meanwhile isn't one Cmdr can't read");
    assert_eq!(
        summary.unreadable, 1,
        "the undecodable file is counted, not read as untagged"
    );
    assert_eq!(
        summary.tags,
        vec![
            TagOnSelection {
                name: "Red".into(),
                color: 6,
                count: 2
            },
            TagOnSelection {
                name: "Project Alpha".into(),
                color: 0,
                count: 1
            },
            TagOnSelection {
                name: "Client review".into(),
                color: 4,
                count: 1
            },
        ]
    );
}

#[tokio::test]
async fn staged_edits_land_as_one_write_per_file_and_keep_every_other_tag() {
    let dir = TestDir::new(&format!("tag_editor_edit_{}", std::process::id()));
    let a = file_with(&dir, "a.txt", Some(&[tag("Red", 6), tag("Project Alpha", 0)]));
    let b = file_with(&dir, "b.txt", Some(&[tag("project alpha", 3)]));
    let c = file_with(&dir, "c.txt", None);
    let edits = writer_edits(vec![
        TagEditRequest::Add {
            name: "Client review".into(),
            color: 4,
        },
        TagEditRequest::Remove {
            name: "PROJECT ALPHA".into(),
        },
    ])
    .unwrap();

    let mut written = TagWrites::unrecorded();
    let outcome = edit_tags(disk(), vec![a.clone(), b.clone(), c.clone()], &edits, &mut written)
        .await
        .unwrap();
    assert!(outcome.skipped.is_empty());
    assert_eq!(tags_on(&a), vec![tag("Red", 6), tag("Client review", 4)]);
    assert_eq!(tags_on(&b), vec![tag("Client review", 4)]);
    assert_eq!(tags_on(&c), vec![tag("Client review", 4)]);
    assert_eq!(written.changed_count(), 3, "three files, one journal row each");
}

#[tokio::test]
async fn adding_a_tag_a_file_has_in_another_spelling_writes_nothing() {
    let dir = TestDir::new(&format!("tag_editor_noop_{}", std::process::id()));
    let a = file_with(&dir, "a.txt", Some(&[tag("Project Alpha", 0)]));
    let before = xattr::get(native(&a), TAGS_XATTR).unwrap();
    let edits = writer_edits(vec![TagEditRequest::Add {
        name: "project alpha".into(),
        color: 2,
    }])
    .unwrap();

    let mut written = TagWrites::unrecorded();
    edit_tags(disk(), vec![a.clone()], &edits, &mut written).await.unwrap();
    assert_eq!(xattr::get(native(&a), TAGS_XATTR).unwrap(), before, "bytes untouched");
    assert_eq!(written.changed_count(), 0, "nothing to journal");
}

/// #541: a file whose tags can't be decoded is skipped and keeps its bytes.
#[tokio::test]
async fn an_undecodable_file_is_skipped_never_overwritten() {
    let dir = TestDir::new(&format!("tag_editor_skip_{}", std::process::id()));
    let bad = file_with(&dir, "bad.txt", None);
    xattr::set(native(&bad), TAGS_XATTR, b"garbage").unwrap();
    let edits = writer_edits(vec![TagEditRequest::Add {
        name: "Work".into(),
        color: 0,
    }])
    .unwrap();

    let mut written = TagWrites::unrecorded();
    let outcome = edit_tags(disk(), vec![bad.clone()], &edits, &mut written)
        .await
        .unwrap();
    assert_eq!(outcome.skipped.len(), 1);
    assert_eq!(
        xattr::get(native(&bad), TAGS_XATTR).unwrap().as_deref(),
        Some(&b"garbage"[..])
    );
}

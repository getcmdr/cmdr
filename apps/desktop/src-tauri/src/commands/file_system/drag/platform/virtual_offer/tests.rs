//! The offer a virtual drag makes on Windows, with no COM: descriptor paths, the walk against an
//! in-memory phone, the reader, and the outcome fold. Runs on every OS.

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, PathArithmetic as _};

use super::*;
use crate::file_system::volume::InMemoryVolume;

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn text(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

fn app(path: &str) -> AppPathBuf {
    AppPath::from_normalized(path).expect("a canonical app path").to_owned()
}

async fn phone() -> Arc<InMemoryVolume> {
    let volume = InMemoryVolume::new("Phone");
    for dir in ["/DCIM", "/DCIM/Trip", "/DCIM/Trip/Day 1", "/DCIM/Empty"] {
        volume.create_directory(&app(dir)).await.expect("makes a folder");
    }
    for (file, bytes) in [
        ("/DCIM/cover.jpg", b"cover".as_slice()),
        ("/DCIM/Trip/notes.txt", b"notes"),
        ("/DCIM/Trip/Day 1/sunset.jpg", b"sunset bytes"),
    ] {
        volume.create_file(&app(file), bytes).await.expect("makes a file");
    }
    Arc::new(volume)
}

fn resolving(volume: &Arc<InMemoryVolume>) -> Arc<Resolve> {
    let volume = Arc::clone(volume);
    Arc::new(move |_: &AppPath| Some(Arc::clone(&volume) as Arc<dyn Volume>))
}

fn relatives(plan: &OfferPlan) -> Vec<(String, bool)> {
    plan.entries
        .iter()
        .map(|entry| (text(&entry.relative), entry.is_dir))
        .collect()
}

// --- Descriptor paths ---

#[test]
fn a_name_joins_under_its_parent_with_a_backslash() {
    assert_eq!(
        descriptor_path(&[], &units("Trip")).map(|p| text(&p)),
        Some("Trip".into())
    );
    assert_eq!(
        descriptor_path(&units("Trip"), &units("Day 1")).map(|p| text(&p)),
        Some(r"Trip\Day 1".into())
    );
}

/// A server's `a\b` would land as a folder `a` holding `b`; the dots climb out.
#[test]
fn a_name_that_isnt_one_name_is_refused() {
    for bad in ["", ".", "..", r"a\b", "a/b", "a\0b"] {
        assert_eq!(descriptor_path(&units("Trip"), &units(bad)), None, "{bad:?}");
    }
    assert!(
        descriptor_path(&[], &units("..x")).is_some(),
        "dots inside a name are fine"
    );
}

#[test]
fn a_path_past_max_path_is_refused_and_one_just_inside_fits() {
    let parent = units(&"a".repeat(200));
    assert!(
        descriptor_path(&parent, &units(&"b".repeat(58))).is_some(),
        "259 units fit"
    );
    assert_eq!(
        descriptor_path(&parent, &units(&"b".repeat(59))),
        None,
        "260 leave no room for the NUL"
    );
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

/// The layout Explorer reads; the Windows lane also reads it back through the SDK's struct.
#[test]
fn the_descriptor_block_is_a_count_then_packed_descriptors() {
    let file = OfferedEntry {
        relative: units(r"Trip\sunset.jpg"),
        is_dir: false,
        size: Some(0x1_0000_0002),
        modified_unix: Some(1),
        source: app("/DCIM/Trip/sunset.jpg"),
        item: 0,
    };
    let folder = OfferedEntry {
        relative: units("Trip"),
        is_dir: true,
        size: Some(4096),
        modified_unix: None,
        ..file.clone()
    };
    let bytes = file_group_descriptor(&[folder, file]);
    assert_eq!(DESCRIPTOR_BYTES, 592);
    assert_eq!(bytes.len(), 4 + 2 * 592);
    assert_eq!(u32_at(&bytes, 0), 2);

    let folder_at = 4;
    // Attributes and progress UI, no size (a folder's means nothing), no write time.
    assert_eq!(u32_at(&bytes, folder_at), 0x8000_4004);
    assert_eq!(u32_at(&bytes, folder_at + 36), 0x10);
    assert_eq!(u32_at(&bytes, folder_at + 64), 0);
    assert_eq!(u32_at(&bytes, folder_at + 68), 0);

    let file_at = 4 + 592;
    assert_eq!(u32_at(&bytes, file_at), 0x8000_4064);
    assert_eq!(u32_at(&bytes, file_at + 36), 0x80);
    let ticks = u64::from_le_bytes(bytes[file_at + 56..file_at + 64].try_into().expect("eight bytes"));
    assert_eq!(ticks, filetime_ticks(1));
    assert_eq!(u32_at(&bytes, file_at + 64), 1, "the size's high word comes first");
    assert_eq!(u32_at(&bytes, file_at + 68), 2);
    let name: Vec<u16> = bytes[file_at + 72..file_at + 592]
        .chunks(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|&unit| unit != 0)
        .collect();
    assert_eq!(text(&name), r"Trip\sunset.jpg");
}

#[test]
fn unix_seconds_become_filetime_ticks() {
    assert_eq!(filetime_ticks(0), 116_444_736_000_000_000);
    assert_eq!(filetime_ticks(1), 116_444_736_010_000_000);
}

#[test]
fn a_failed_read_names_its_cause_to_explorer() {
    assert_eq!(win32_code_for(&VolumeError::NotFound("x".into())), 2);
    assert_eq!(
        win32_code_for(&VolumeError::DeviceDisconnected("gone".to_string().into())),
        1167
    );
    assert_eq!(win32_code_for(&VolumeError::Cancelled("stop".to_string().into())), 1223);
    assert_eq!(win32_code_for(&VolumeError::NotSupported), 30);
}

// --- The walk ---

/// Explorer rebuilds the tree from the list, so every folder comes before what's in it.
#[tokio::test]
async fn a_folder_flattens_to_relative_paths_parents_first() {
    let volume = phone().await;
    let plan = plan_offer(
        resolving(&volume).as_ref(),
        &[app("/DCIM/Trip"), app("/DCIM/cover.jpg")],
    )
    .await;
    assert!(plan.left_out.is_empty());
    let mut listed = relatives(&plan);
    // Siblings come in listing order; the parent-first rule is what matters.
    let position = |name: &str| listed.iter().position(|(path, _)| path == name).expect(name);
    assert!(position("Trip") < position(r"Trip\Day 1"));
    assert!(position(r"Trip\Day 1") < position(r"Trip\Day 1\sunset.jpg"));
    listed.sort();
    assert_eq!(
        listed,
        vec![
            ("Trip".to_string(), true),
            (r"Trip\Day 1".to_string(), true),
            (r"Trip\Day 1\sunset.jpg".to_string(), false),
            (r"Trip\notes.txt".to_string(), false),
            ("cover.jpg".to_string(), false),
        ]
    );
    let sunset = plan
        .entries
        .iter()
        .find(|entry| text(&entry.relative).ends_with("sunset.jpg"))
        .expect("the nested file");
    assert_eq!(sunset.size, Some(12));
    assert_eq!(sunset.source.wire(), "/DCIM/Trip/Day 1/sunset.jpg");
    assert_eq!(sunset.item, 0);
    let cover = plan.entries.last().expect("the second item");
    assert_eq!(cover.item, 1);
}

#[tokio::test]
async fn an_empty_folder_is_offered_as_a_folder() {
    let volume = phone().await;
    let plan = plan_offer(resolving(&volume).as_ref(), &[app("/DCIM/Empty")]).await;
    assert_eq!(relatives(&plan), vec![("Empty".to_string(), true)]);
}

/// A name a descriptor can't carry leaves its whole item out (named in the toast), ❌ never a
/// folder that quietly lands without it; the other items still go.
#[tokio::test]
async fn an_item_holding_a_backslash_name_is_left_out_whole_and_the_rest_goes() {
    let volume = phone().await;
    volume
        .create_file(&app(r"/DCIM/Trip/a\b.txt"), b"x")
        .await
        .expect("a POSIX server allows a backslash in a name");
    let plan = plan_offer(
        resolving(&volume).as_ref(),
        &[app("/DCIM/Trip"), app("/DCIM/cover.jpg")],
    )
    .await;
    assert_eq!(plan.left_out, vec![0]);
    assert_eq!(relatives(&plan), vec![("cover.jpg".to_string(), false)]);
}

/// A server or a zip spells a plane-16 code point in bytes and a phone in UTF-16 units (#1244).
/// Either way the descriptor carries the text, at the top level and inside a folder.
#[tokio::test]
async fn a_name_the_source_spells_in_the_other_alphabet_is_offered_as_its_text() {
    use cmdr_fs::app_path::AppNameBuf;
    use cmdr_fs::volume::BackendKind;
    let rare = "x\u{10FEFF}";
    for kind in [BackendKind::Archive, BackendKind::Sftp, BackendKind::Mtp] {
        let volume = Arc::new(InMemoryVolume::new("Source").with_backend_kind(kind));
        let name = AppNameBuf::from_native_text(rare, kind.namer()).expect("a plain name");
        let folder = app("/").join(&name).expect("joins");
        volume.create_directory(&folder).await.expect("makes a folder");
        let file = folder.join(&name).expect("joins");
        volume.create_file(&file, b"x").await.expect("makes a file");

        let plan = plan_offer(resolving(&volume).as_ref(), &[folder]).await;

        assert!(plan.left_out.is_empty(), "{kind:?}");
        let expected = vec![(rare.to_string(), true), (format!(r"{rare}\{rare}"), false)];
        assert_eq!(relatives(&plan), expected, "{kind:?}");
    }
}

#[tokio::test]
async fn a_missing_item_or_a_gone_volume_leaves_the_item_out() {
    let volume = phone().await;
    let plan = plan_offer(
        resolving(&volume).as_ref(),
        &[app("/DCIM/never.jpg"), app("/DCIM/cover.jpg")],
    )
    .await;
    assert_eq!(plan.left_out, vec![0]);
    assert_eq!(plan.entries.len(), 1);

    let gone = |_: &AppPath| -> Option<Arc<dyn Volume>> { None };
    let plan = plan_offer(&gone, &[app("/DCIM/cover.jpg")]).await;
    assert_eq!(plan.left_out, vec![0]);
    assert!(plan.entries.is_empty());
}

#[tokio::test]
async fn a_tree_deeper_than_max_path_is_left_out() {
    let volume = phone().await;
    let mut deep = String::from("/DCIM/Deep");
    volume.create_directory(&app(&deep)).await.expect("makes a folder");
    while deep.len() < 300 {
        deep.push_str("/a_folder_name_of_forty_characters_long__");
        volume.create_directory(&app(&deep)).await.expect("makes a folder");
    }
    let plan = plan_offer(resolving(&volume).as_ref(), &[app("/DCIM/Deep")]).await;
    assert_eq!(plan.left_out, vec![0]);
    assert!(plan.entries.is_empty());
}

// --- The reader ---

/// Plain `#[test]`: the reader blocks on the runtime itself, as COM's threads do.
#[test]
fn the_reader_hands_out_the_whole_file_in_full_buffers_then_the_end() {
    let volume = tauri::async_runtime::block_on(phone());
    let mut reader = OfferReader::new(resolving(&volume), app("/DCIM/Trip/Day 1/sunset.jpg"));
    let mut read = Vec::new();
    let mut buf = [0u8; 5];
    loop {
        let count = reader.read(&mut buf).expect("reads");
        read.extend_from_slice(&buf[..count]);
        if count < buf.len() {
            break;
        }
        assert!(!reader.ended() || count == buf.len());
    }
    assert_eq!(read, b"sunset bytes");
    assert!(reader.ended());
    assert_eq!(reader.position(), 12);
    assert_eq!(reader.read(&mut buf).expect("reads at the end"), 0);
}

#[test]
fn a_reader_whose_volume_is_gone_fails_its_first_read() {
    let gone: Arc<Resolve> = Arc::new(|_: &AppPath| -> Option<Arc<dyn Volume>> { None });
    let mut reader = OfferReader::new(gone, app("/DCIM/cover.jpg"));
    let error = reader.read(&mut [0u8; 4]).expect_err("nothing to read from");
    assert!(matches!(error, VolumeError::DeviceDisconnected(_)));
}

// --- Outcomes ---

fn plan_of(entries: &[(usize, bool)], left_out: Vec<usize>) -> OfferPlan {
    OfferPlan {
        entries: entries
            .iter()
            .map(|&(item, is_dir)| OfferedEntry {
                relative: units("x"),
                is_dir,
                size: None,
                modified_unix: None,
                source: app("/x"),
                item,
            })
            .collect(),
        left_out,
        links_left_out: Vec::new(),
    }
}

/// Explorer shows the drop's progress and result itself: Cmdr adds nothing when all went well.
#[test]
fn a_drop_with_no_failure_has_no_toast() {
    let mut outcomes = OfferOutcomes::new(vec!["a.jpg".into()]);
    outcomes.planned(&plan_of(&[(0, false)], vec![]));
    outcomes.read_whole(0, 0);
    assert_eq!(outcomes.summary(), None);
}

#[test]
fn a_failed_read_names_its_item_and_counts_the_items_read_whole() {
    let mut outcomes = OfferOutcomes::new(vec!["Trip".into(), "a.jpg".into(), "b.jpg".into(), "gone.jpg".into()]);
    // Trip: a folder with two files; a.jpg; b.jpg (never read: a cancel); gone.jpg left out.
    outcomes.planned(&plan_of(
        &[(0, true), (0, false), (0, false), (1, false), (2, false)],
        vec![3],
    ));
    outcomes.read_whole(0, 1);
    outcomes.read_whole(0, 2);
    outcomes.read_whole(1, 3);
    outcomes.failed(1);
    assert_eq!(
        outcomes.summary(),
        Some(OfferSummary {
            files_succeeded: 0,
            folders_succeeded: 1,
            failures: vec!["a.jpg".into(), "gone.jpg".into()],
        })
    );
}

/// A descriptor carries files and folders only, and a link has no bytes: offering one would end
/// the drop at its read. The folder goes without it, and the toast names it; a dragged link is
/// left out whole.
#[tokio::test]
async fn an_archives_links_stay_out_of_the_offer_and_are_named() {
    use cmdr_archive::test_fixtures::{LinkItem, LinksFormat, links_archive};
    use cmdr_archive::{ArchiveVolume, format_for_name};

    let dir = tempfile::tempdir().expect("a folder");
    let archive = dir.path().join("links.zip");
    let items = [
        LinkItem::Dir("app"),
        LinkItem::Link("app/current", b"code"),
        LinkItem::File("app/code", b"code"),
        LinkItem::Link("top", b"app"),
    ];
    std::fs::write(&archive, links_archive(LinksFormat::Zip, &items)).expect("the archive");
    let archive = AppPathBuf::from_native(&archive).expect("an app path");
    let volume: Arc<dyn Volume> = Arc::new(ArchiveVolume::new_at(
        Arc::new(InMemoryVolume::new("parent").with_local_fs_access()),
        archive.clone(),
        format_for_name("links.zip").expect("a known name"),
        crate::volume_host::host(),
    ));
    let resolve = move |_: &AppPath| Some(Arc::clone(&volume));
    let inside = |name: &str| {
        archive
            .join(&*cmdr_fs::app_path::AppName::from_listed_text(name).expect("a name"))
            .expect("joins")
    };

    let plan = plan_offer(&resolve, &[inside("app"), inside("top")]).await;

    assert_eq!(
        relatives(&plan),
        vec![("app".to_string(), true), (r"app\code".to_string(), false)]
    );
    assert_eq!(plan.links_left_out, vec!["current".to_string()]);
    assert_eq!(plan.left_out, vec![1]);

    let mut outcomes = OfferOutcomes::new(vec!["app".into(), "top".into()]);
    outcomes.planned(&plan);
    outcomes.read_whole(0, 1);
    let summary = outcomes.summary().expect("something stayed out");
    assert_eq!(summary.failures, vec!["top".to_string(), "current".to_string()]);
    assert_eq!(summary.folders_succeeded, 1);
}

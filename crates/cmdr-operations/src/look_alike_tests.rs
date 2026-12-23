//! The look-alike finder: form-only matches, exact names, and when it lists.

use cmdr_fs::app_path;
use std::path::Path;
use std::sync::Arc;

use super::*;
use crate::create::create_directory_core_on;
use crate::host::testing::PaneListings;
use crate::mutation_error::MutationError;
use crate::testing::TestOperations;
use cmdr_fs::testing::unique_test_id;
use cmdr_fs::volume::{InMemoryVolume, WatchCoverage};
use cmdr_listing::testing::{TestListing, TestListingGuard, WatchCoverageVolume};

const CAFE_NFC: &str = "caf\u{e9}.txt";
const CAFE_NFD: &str = "cafe\u{301}.txt";

fn entry(name: &str) -> FileEntry {
    FileEntry::test_row(name, format!("/dir/{name}"), false, false)
}

#[test]
fn one_entry_spelled_in_another_form_is_the_look_alike() {
    let entries = [entry("caf\u{e9}.txt"), entry("other.txt")];
    match among(&entries, "cafe\u{301}.txt") {
        LookAlike::One(found) => assert_eq!(found.name, "caf\u{e9}.txt"),
        other => panic!("expected the composed entry, got {other:?}"),
    }
}

#[test]
fn an_exact_name_answers_for_itself() {
    let entries = [entry("caf\u{e9}.txt"), entry("cafe\u{301}.txt")];
    assert!(matches!(among(&entries, "cafe\u{301}.txt"), LookAlike::None));
}

#[test]
fn a_name_differing_in_case_is_not_a_look_alike() {
    let entries = [entry("Report.docx")];
    assert!(matches!(among(&entries, "report.docx"), LookAlike::None));
}

#[test]
fn two_look_alikes_and_no_exact_name_is_several() {
    // "élő" three ways: fully composed, fully decomposed, and half of each.
    let entries = [entry("\u{e9}l\u{151}"), entry("e\u{301}lo\u{30b}")];
    assert!(matches!(among(&entries, "\u{e9}lo\u{30b}"), LookAlike::Several));
}

#[tokio::test]
async fn a_byte_exact_volume_lists_to_find_the_look_alike() {
    let volume = InMemoryVolume::new("v");
    volume.create_directory(app_path!("/dir")).await.unwrap();
    volume.create_file(app_path!("/dir/caf\u{e9}.txt"), b"x").await.unwrap();
    match look_alike_in(&volume, app_path!("/dir"), "cafe\u{301}.txt").await {
        Ok(LookAlike::One(found)) => assert_eq!(found.path, "/dir/caf\u{e9}.txt"),
        other => panic!("expected the composed entry, got {other:?}"),
    }
}

#[tokio::test]
async fn a_folder_that_is_not_there_holds_no_look_alike() {
    let volume = InMemoryVolume::new("v");
    assert!(matches!(
        look_alike_in(&volume, app_path!("/nowhere"), "cafe\u{301}.txt").await,
        Ok(LookAlike::None)
    ));
}

/// A registered byte-exact volume whose watch the test pins, holding an empty
/// `/dir`, plus a pane's listing of `/dir` holding `pane_holds`. The volume
/// itself holds nothing, so an answer naming `pane_holds` came from the pane.
async fn share_with_pane_listing(
    panes: &PaneListings,
    tag: &str,
    coverage: WatchCoverage,
    pane_holds: &str,
) -> (String, Arc<WatchCoverageVolume>, TestListingGuard) {
    let id = unique_test_id(&format!("look-alike-{tag}"));
    let volume = Arc::new(WatchCoverageVolume::new(&id, coverage));
    volume
        .create_directory(app_path!("/dir"))
        .await
        .expect("the fixture folder");
    panes.show_volume(&id, Arc::clone(&volume) as Arc<dyn Volume>);
    let listing = TestListing::new()
        .volume(&id)
        .path("/dir")
        .entries(vec![entry(pane_holds)])
        .insert(panes.panes(), tag);
    (id, volume, listing)
}

/// A pane already showing the folder answers the look-alike check, so a new
/// name on a share costs no listing of the folder the person is looking at
/// (ERR-AREUV: seconds per new folder in a 3,340-entry share folder).
#[tokio::test]
async fn a_folder_a_watched_pane_shows_is_answered_from_its_listing() {
    let panes = PaneListings::new();
    let (id, volume, _listing) =
        share_with_pane_listing(&panes, "pane-hit", WatchCoverage::EveryWriter, CAFE_NFC).await;

    let answer = ListedFolders::with_pane_listings(panes.as_ref(), volume.as_ref(), &id)
        .look_alike_in(app_path!("/dir"), CAFE_NFD)
        .await;

    match answer {
        Ok(LookAlike::One(found)) => assert_eq!(found.name, CAFE_NFC),
        other => panic!("expected the pane's composed entry, got {other:?}"),
    }
    assert_eq!(volume.list_calls(), 0, "listed a folder the pane already holds");
}

/// A watch blind to other writers (an OS-mounted share) can miss the very entry
/// another client spelled the other way, so its listing doesn't stand in for a
/// read.
#[tokio::test]
async fn a_pane_listing_only_this_machine_keeps_current_is_read_past() {
    let panes = PaneListings::new();
    let (id, volume, _listing) =
        share_with_pane_listing(&panes, "pane-blind", WatchCoverage::ThisMachineOnly, CAFE_NFC).await;

    let answer = ListedFolders::with_pane_listings(panes.as_ref(), volume.as_ref(), &id)
        .look_alike_in(app_path!("/dir"), CAFE_NFD)
        .await;

    assert!(matches!(answer, Ok(LookAlike::None)), "{answer:?}");
    assert_eq!(volume.list_calls(), 1);
}

/// A caller that didn't name the volume lists, pane or no pane.
#[tokio::test]
async fn without_a_volume_id_the_folder_is_listed() {
    let panes = PaneListings::new();
    let (_id, volume, _listing) =
        share_with_pane_listing(&panes, "pane-unnamed", WatchCoverage::EveryWriter, CAFE_NFC).await;

    let answer = ListedFolders::new(volume.as_ref())
        .look_alike_in(app_path!("/dir"), CAFE_NFD)
        .await;

    assert!(matches!(answer, Ok(LookAlike::None)), "{answer:?}");
    assert_eq!(volume.list_calls(), 1);
}

/// End to end: New folder beside a watched pane refuses the look-alike the pane
/// shows, creates a free name, and never lists the folder.
#[tokio::test]
async fn a_new_folder_beside_a_watched_pane_is_placed_without_a_listing() {
    let panes = PaneListings::new();
    let (id, volume, _listing) =
        share_with_pane_listing(&panes, "pane-create", WatchCoverage::EveryWriter, CAFE_NFC).await;
    // The engine sees the same panes and knows the share by the same id.
    let engine = TestOperations::seeing(&panes);
    engine.volumes().register(&id, Arc::clone(&volume) as Arc<dyn Volume>);

    let refused = create_directory_core_on(
        engine.host(),
        Some(id.clone()),
        &crate::testing::app_path_of(Path::new("/dir")),
        CAFE_NFD,
    )
    .await;
    let created = create_directory_core_on(
        engine.host(),
        Some(id.clone()),
        &crate::testing::app_path_of(Path::new("/dir")),
        "\u{f6}k\u{f6}r",
    )
    .await;

    assert!(
        matches!(refused, Err(MutationError::AlreadyExists { .. })),
        "{refused:?}"
    );
    assert!(created.is_ok(), "{created:?}");
    assert_eq!(volume.list_calls(), 0);
}

// ---- A POSIX volume's `\` is a name character on every host ----
//
// On Windows `Path` split `/dir/sub\x` into `x` inside `/dir/sub`, so a respelled new name
// landed in that other folder and the look-alike check listed it. These hold on every host.

#[test]
fn a_new_name_holding_a_backslash_stays_one_name_in_its_folder() {
    let volume = InMemoryVolume::new("v").with_composed_new_names();
    // Names a POSIX volume holds as ONE name, `\` and all, plus the hostile spellings.
    for path in [
        app_path!("/dir/sub\\b.txt"),
        app_path!("/dir/foo\\.."),
        app_path!("/dir/..\\bar"),
        app_path!("/dir/a:b"),
        app_path!("/dir/trail."),
        app_path!("/dir/trail "),
        app_path!("/dir/C:\\x"),
    ] {
        assert_eq!(
            spelled_new_path(&volume, path),
            *path,
            "{path:?} stays one name in /dir"
        );
    }
    // And it's still respelled as the volume wants new names, in the same folder.
    assert_eq!(
        spelled_new_path(&volume, app_path!("/dir/sub\\cafe\u{301}.txt")),
        *app_path!("/dir/sub\\caf\u{e9}.txt"),
    );
}

#[tokio::test]
async fn a_backslash_name_is_placed_in_its_own_folder() {
    let volume = InMemoryVolume::new("v").with_composed_new_names();
    volume.create_directory(app_path!("/dir")).await.unwrap();
    // A folder `Path`'s Windows split would have landed the name in.
    volume.create_directory(app_path!("/dir/sub")).await.unwrap();
    let path = app_path!("/dir/sub\\cafe\u{301}.txt");
    match ListedFolders::new(&volume).place_new_entry(path, None).await {
        Ok(NewEntry::Free(placed)) => assert_eq!(placed, *app_path!("/dir/sub\\caf\u{e9}.txt")),
        other => panic!("expected a free name in /dir, got {other:?}"),
    }
}

#[tokio::test]
async fn a_backslash_name_is_looked_for_in_its_own_folder() {
    let volume = InMemoryVolume::new("v");
    volume.create_directory(app_path!("/dir")).await.unwrap();
    volume.create_directory(app_path!("/dir/sub")).await.unwrap();
    // `/dir/sub` holds `café.txt` decomposed: no look-alike of `/dir/sub\café.txt`.
    volume
        .create_file(app_path!("/dir/sub/cafe\u{301}.txt"), b"x")
        .await
        .unwrap();
    let asked = app_path!("/dir/sub\\caf\u{e9}.txt");
    assert!(!held_in_another_spelling(&volume, asked).await.unwrap());
    // `/dir` holding `sub\café.txt` decomposed is one.
    volume
        .create_file(app_path!("/dir/sub\\cafe\u{301}.txt"), b"x")
        .await
        .unwrap();
    assert!(held_in_another_spelling(&volume, asked).await.unwrap());
}

#[test]
fn a_look_alike_clash_compares_whole_backslash_names() {
    // The names differ in form only before the `\`, which `Path`'s Windows split cut off.
    assert!(is_look_alike_clash(
        Path::new("/src/caf\u{e9}\\a.txt"),
        Path::new("/dst/cafe\u{301}\\a.txt"),
    ));
    assert!(!is_look_alike_clash(
        Path::new("/src/x\\a.txt"),
        Path::new("/dst/y\\a.txt")
    ));
}

/// A new name goes back in the alphabet of the volume it's on, ❌ never the host's: a share
/// spells a literal escape-range character in UTF-16 units and a server in bytes, whatever
/// this computer's own disk does (#1244).
#[test]
fn a_new_name_keeps_the_volumes_own_alphabet() {
    use cmdr_fs::volume::BackendKind;
    for kind in [BackendKind::Smb, BackendKind::Sftp] {
        let volume = InMemoryVolume::new("v")
            .with_backend_kind(kind)
            .with_composed_new_names();
        let named = |text: &str| {
            let name = AppNameBuf::from_native_text(text, kind.namer()).expect("a plain name");
            app_path!("/dir").join(&name).expect("joins")
        };
        assert_eq!(
            spelled_new_path(&volume, &named("cafe\u{301}\u{10FEE9}")),
            named("caf\u{e9}\u{10FEE9}"),
            "{kind:?}"
        );
    }
}

/// A name holding a literal escape-range character is asked about in the spelling the folder
/// lists it by (#1244), so its composed twin is there for a new file, a rename, and the dialog,
/// ❌ never free: read by its decoded text, it matched no row.
#[tokio::test]
async fn a_look_alike_is_found_beside_an_escaped_character() {
    use cmdr_fs::volume::BackendKind;
    for kind in [BackendKind::Smb, BackendKind::Sftp] {
        let volume = InMemoryVolume::new("v").with_backend_kind(kind);
        let named = |text: &str| {
            let name = AppNameBuf::from_native_text(text, kind.namer()).expect("a plain name");
            app_path!("/dir").join(&name).expect("joins")
        };
        volume.create_directory(app_path!("/dir")).await.expect("the folder");
        let held = named("caf\u{e9}\u{10FEE9}");
        volume.create_file(&held, b"theirs").await.expect("the twin");
        let asked = named("cafe\u{301}\u{10FEE9}");

        assert!(
            held_in_another_spelling(&volume, &asked).await.expect("lists"),
            "{kind:?}"
        );
        match ListedFolders::new(&volume)
            .place_new_entry(&asked, None)
            .await
            .expect("lists")
        {
            NewEntry::Taken(entry) => assert_eq!(entry.path, held, "{kind:?}"),
            other => panic!("{kind:?}: {other:?}"),
        }
        let other = named("cafe\u{301}\u{10FEE8}");
        assert!(!held_in_another_spelling(&volume, &other).await.expect("lists"));
    }
}

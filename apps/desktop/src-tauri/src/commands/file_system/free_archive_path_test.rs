//! `free_archive_path`: the name the Compress dialog suggests when its first one is taken.

use std::sync::Arc;

use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::testing::{TestDir, app_path_of_native};
use cmdr_local::LocalVolume;

use super::free_archive_path;
use crate::file_system::volume::manager::get_volume_manager;
use crate::file_system::volume::{InMemoryVolume, Volume};

/// What the dialog gets for `/share/<asked>` on a server whose `/share` holds `names`.
async fn suggested(names: &[&str], asked: &str) -> Option<String> {
    let id = format!("free-archive-path-{}", uuid::Uuid::new_v4());
    let volume = InMemoryVolume::new("Share");
    volume.create_directory(app_path!("/share")).await.unwrap();
    for name in names {
        let path = format!("/share/{name}");
        let path = AppPath::from_normalized(&path).expect("canonical");
        volume.create_file(path, b"x").await.unwrap();
    }
    get_volume_manager().register(
        &cmdr_fs::testing::test_volume_id(&id),
        Arc::new(volume) as Arc<dyn Volume>,
    );
    let answer = free_archive_path(Some(id.clone()), format!("/share/{asked}")).await;
    get_volume_manager().unregister(&id);
    answer
}

#[tokio::test]
async fn a_free_name_is_kept() {
    assert_eq!(suggested(&["w.7z"], "w.zip").await.as_deref(), Some("/share/w.zip"));
}

#[tokio::test]
async fn a_taken_name_gets_the_first_free_number() {
    assert_eq!(
        suggested(&["w.zip"], "w.zip").await.as_deref(),
        Some("/share/w (1).zip")
    );
    assert_eq!(
        suggested(&["w.zip", "w (1).zip", "w (3).zip"], "w.zip")
            .await
            .as_deref(),
        Some("/share/w (2).zip")
    );
    assert_eq!(
        suggested(&["photos (1).zip"], "photos (1).zip").await.as_deref(),
        Some("/share/photos (2).zip"),
        "a folder already numbered goes on from there"
    );
}

/// The archive would land on the look-alike, so that name is as taken as the exact one.
#[tokio::test]
async fn a_name_held_in_another_spelling_is_taken() {
    assert_eq!(
        suggested(&["cafe\u{301}.zip"], "caf\u{e9}.zip").await.as_deref(),
        Some("/share/caf\u{e9} (1).zip")
    );
}

#[tokio::test]
async fn a_folder_that_is_not_there_yet_has_every_name_free() {
    assert_eq!(suggested(&[], "new/w.zip").await.as_deref(), Some("/share/new/w.zip"));
}

/// "Couldn't tell" is ❌ never "free", and ❌ never "taken" either: the dialog keeps its name.
#[tokio::test]
async fn nothing_is_suggested_when_the_volume_cannot_say() {
    let id = format!("free-archive-path-{}", uuid::Uuid::new_v4());
    let volume = InMemoryVolume::new("Share");
    get_volume_manager().register(
        &cmdr_fs::testing::test_volume_id(&id),
        Arc::new(volume) as Arc<dyn Volume>,
    );
    let answer = free_archive_path(Some(id.clone()), "sftp://another.test/w.zip".to_string()).await;
    get_volume_manager().unregister(&id);
    assert_eq!(answer, None);
}

#[tokio::test]
async fn it_gives_up_on_a_folder_full_of_numbers() {
    let names: Vec<String> = std::iter::once("w.zip".to_string())
        .chain((1..=100).map(|n| format!("w ({n}).zip")))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    assert_eq!(suggested(&names, "w.zip").await, None);
}

/// On a mounted share, an archive no lookup finds takes the name: the compress would refuse it.
#[tokio::test]
async fn a_name_listed_for_an_archive_no_lookup_finds_is_taken() {
    get_volume_manager().register_if_absent(
        &cmdr_fs::testing::test_volume_id("root"),
        Arc::new(LocalVolume::local_folder(
            "Test root",
            cmdr_fs::mount_layout::boot_volume_root(),
            crate::volume_host::host(),
        )),
    );
    let dir = TestDir::on_system_drive("free_archive_path_unreached");
    std::fs::write(dir.join("other"), b"x").expect("a file");
    let _played = cmdr_fs::testing::PlayedTwin::of(&dir, "other", "cafe\u{301}.zip");
    let folder = app_path_of_native(&dir);
    let at = |name: &str| format!("{}/{name}", folder.wire());
    let root = || Some("root".to_string());
    for asked in ["caf\u{e9}", "cafe\u{301}"] {
        let name = at(&format!("{asked}.zip"));
        let taken = super::destination_exists(root(), name.clone()).await;
        assert!(taken.data && !taken.timed_out, "{asked}");
        assert!(
            !super::path_exists(root(), name.clone()).await.data,
            "nothing opens under it"
        );
        assert_eq!(
            free_archive_path(root(), name).await,
            Some(at(&format!("{asked} (1).zip")))
        );
    }
}

/// On this computer's own disk, a folder called `w.zip` takes the name as well.
#[tokio::test]
async fn a_local_folder_with_that_name_counts_too() {
    get_volume_manager().register_if_absent(
        &cmdr_fs::testing::test_volume_id("root"),
        Arc::new(LocalVolume::local_folder(
            "Test root",
            cmdr_fs::mount_layout::boot_volume_root(),
            crate::volume_host::host(),
        )),
    );
    let dir = TestDir::on_system_drive("free_archive_path");
    std::fs::create_dir(dir.join("w.zip")).expect("mkdir");
    let folder = app_path_of_native(&dir);
    let at = |name: &str| format!("{}/{name}", folder.wire());
    assert_eq!(
        free_archive_path(Some("root".to_string()), at("w.zip")).await,
        Some(at("w (1).zip"))
    );
}

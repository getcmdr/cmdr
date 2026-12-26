//! What looking at an archive before an extract answers.

use std::sync::Arc;

use cmdr_archive::test_fixtures::{
    LinkItem, LinksFormat, build_encrypted_7z, build_solid_7z, build_stored_rar, build_tar_gz, build_zip, gzipped,
    links_archive, stored,
};
use cmdr_archive::{ArchiveVolume, format_for_name};
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, RoutedKind, Volume};

use super::test_support::Scene;
use crate::testing::TestOperations;
use crate::types::ArchiveExamination;

fn ready(folder: &str, has_own_folder: bool, files: u64, bytes: Option<u64>, left_out: u64) -> ArchiveExamination {
    ArchiveExamination::Ready {
        folder: folder.to_string(),
        has_own_folder,
        files,
        bytes,
        left_out,
    }
}

#[tokio::test]
async fn an_archive_says_which_folder_it_lands_in_and_how_much() {
    let several: &[(&str, &[u8])] = &[("a.txt", b"aa"), ("sub/deep/b.txt", b"bbb")];
    let folder: &[(&str, &[u8])] = &[("Trip/a.txt", b"aa"), ("Trip/b.txt", b"bbb")];
    let scene = Scene::new();
    for (name, bytes, answer) in [
        (
            "photos.tar.gz",
            build_tar_gz(several),
            ready("photos", false, 2, Some(5), 0),
        ),
        ("photos.7z", build_solid_7z(folder), ready("Trip", true, 2, Some(5), 0)),
        (
            "photos.part1.rar",
            build_stored_rar(folder),
            ready("Trip", true, 2, Some(5), 0),
        ),
    ] {
        scene.archive(name, &bytes);
        assert_eq!(scene.examine(name).await, answer, "{name}");
    }
}

/// A lone compressed file doesn't say how big it unpacks, and no total is made up for it.
#[tokio::test]
async fn a_size_the_archive_doesnt_know_is_no_size() {
    let scene = Scene::new();
    scene.archive("notes.txt.gz", &gzipped(b"hello"));
    let ArchiveExamination::Ready { files, folder, .. } = scene.examine("notes.txt.gz").await else {
        panic!("a lone gz is an archive");
    };
    assert_eq!((files, folder.as_str()), (1, "notes.txt"));
}

/// A link lands with everything else, so it's one of the files, and one beside the archive's only
/// folder needs a folder around both.
#[tokio::test]
async fn a_top_level_link_is_one_of_the_files() {
    let scene = Scene::new();
    let items = [
        LinkItem::Dir("Trip"),
        LinkItem::File("Trip/a.txt", b"aa"),
        LinkItem::Link("latest", b"Trip"),
    ];
    scene.archive("photos.tar.gz", &links_archive(LinksFormat::TarGz, &items));
    assert_eq!(
        scene.examine("photos.tar.gz").await,
        ready("photos", false, 2, Some(2), 0)
    );
}

/// What an extract leaves is counted apart, ❌ never among the files that land.
#[tokio::test]
async fn names_no_folder_takes_are_left_out_of_the_count() {
    let scene = Scene::new();
    let bytes = build_zip(&[stored("../escaped.txt", "out"), stored("Trip/a.txt", "aa")]);
    scene.archive("photos.zip", &bytes);
    assert_eq!(scene.examine("photos.zip").await, ready("Trip", true, 1, Some(2), 1));
}

#[tokio::test]
async fn an_archive_with_nothing_to_extract_says_why() {
    let scene = Scene::new();
    let files: &[(&str, &[u8])] = &[("a.txt", b"a")];
    scene.archive("empty.zip", &build_zip(&[]));
    scene.archive("locked.7z", &build_encrypted_7z(files, "test-password", true));
    scene.archive("damaged.zip", b"not a zip at all");
    std::fs::write(scene.dir.join("notes.txt"), "hello").expect("a file");
    for (name, answer) in [
        ("empty.zip", ArchiveExamination::Empty),
        ("locked.7z", ArchiveExamination::Locked),
        ("damaged.zip", ArchiveExamination::Unreadable),
        ("notes.txt", ArchiveExamination::NotAnArchive),
    ] {
        assert_eq!(scene.examine(name).await, answer, "{name}");
    }
    let gone = scene
        .engine
        .examine_archive(&test_volume_id("no-such-drive"), scene.path("empty.zi"))
        .await;
    assert_eq!(gone, ArchiveExamination::Unknown);
}

/// ❗ A compressed tar on a server isn't fetched to say how many files it holds; a zip there,
/// whose list is at its end, is asked.
#[tokio::test]
async fn a_compressed_tar_on_a_server_isnt_read() {
    let engine = TestOperations::new();
    let server: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("Server"));
    engine
        .volumes()
        .register(&test_volume_id("server"), Arc::clone(&server));
    let files: &[(&str, &[u8])] = &[("a.txt", b"aa")];
    for (path, bytes, answer) in [
        ("/photos.tar.gz", build_tar_gz(files), ArchiveExamination::Unknown),
        (
            "/photos.zip",
            build_zip(&[stored("a.txt", "aa")]),
            ready("photos", false, 1, Some(2), 0),
        ),
    ] {
        let at: AppPathBuf = crate::testing::app_path_buf(path);
        server.create_file(&at, &bytes).await.expect("seed");
        let format = format_for_name(path).expect("a known name");
        let archive = ArchiveVolume::new_at(Arc::clone(&server), at.clone(), format, VolumeHost::detached());
        engine.volumes().route(&at, RoutedKind::Archive, Arc::new(archive));
        assert_eq!(
            engine.examine_archive(&test_volume_id("server"), at).await,
            answer,
            "{path}"
        );
    }
}

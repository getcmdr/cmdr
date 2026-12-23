//! Which original each sidecar print belongs to, and what a server's silence means.

use cmdr_archive::mutator::sidecar_holds;
use cmdr_archive::test_fixtures::apple_double_sidecar;
use cmdr_fs::app_path;
use cmdr_fs::volume::InMemoryVolume;

use super::*;
use crate::testing::TestOperations;

const TAGS: &str = "com.apple.metadata:_kMDItemUserTags";

fn print(value: &[u8]) -> AttributesPrint {
    sidecar_holds(&apple_double_sidecar(&[(TAGS, value)])).expect("tags are worth keeping")
}

/// A server's `/docs`, pulled to a scratch folder where the zip edit read it: a print noted there
/// answers for the original it came from, at any depth, and for no other.
#[tokio::test]
async fn a_print_noted_at_the_pulled_copy_answers_for_the_original_on_the_server() {
    let server = InMemoryVolume::new("Testnas");
    server.create_directory(app_path!("/docs")).await.expect("mkdir");
    server.create_directory(app_path!("/docs/sub")).await.expect("mkdir");
    for (path, tags) in [
        ("/docs/sub/same.txt", b"red".as_slice()),
        ("/docs/sub/retagged.txt", b"blue"),
        ("/docs/sub/not in the zip.txt", b"red"),
        ("/docs/plain.txt", b""),
        ("/picked.txt", b"red"),
    ] {
        let path = AppPathBuf::parse(path, app_path::PathFlavor::Posix).expect("a plain path");
        server.create_file(&path, b"same").await.expect("seed");
        if !tags.is_empty() {
            server.write_xattr(&path, TAGS, tags).await.expect("tag it");
        }
    }
    server
        .write_xattr(app_path!("/docs/sub"), TAGS, b"red")
        .await
        .expect("tag it");
    let scratch = Path::new("scratch");
    let at = |names: &[&str]| {
        names.iter().fold(scratch.to_path_buf(), |path, name| {
            crate::unique_name::sibling_in(&path, name)
        })
    };
    let engine = TestOperations::new();
    let state = engine.new_operation_state(Duration::ZERO);
    let prints: HashMap<PathBuf, AttributesPrint> = [
        at(&["docs", "sub", "same.txt"]),
        at(&["docs", "sub", "retagged.txt"]),
        at(&["docs", "sub"]),
        at(&["picked.txt"]),
    ]
    .map(|path| (path, print(b"red")))
    .into_iter()
    .collect();
    let held = HeldByArchive::new(
        &state,
        &prints,
        [("/docs", "docs", true), ("/picked.txt", "picked.txt", false)]
            .into_iter()
            .map(|(original, name, is_folder)| PackedSource {
                original: AppPathBuf::parse(original, app_path::PathFlavor::Posix).expect("a plain path"),
                read_at: at(&[name]),
                is_folder,
            }),
    );

    for (path, goes) in [
        (app_path!("/docs/sub/same.txt"), true),
        (app_path!("/docs/sub/retagged.txt"), false),
        (app_path!("/docs/sub/not in the zip.txt"), false),
        (app_path!("/docs/plain.txt"), true),
        (app_path!("/picked.txt"), true),
        // Gone meanwhile: nothing left to lose, and its delete says so.
        (app_path!("/docs/gone.txt"), true),
    ] {
        let answer = held.holds_file(&server, path, std::iter::empty()).await;
        assert_eq!(answer.expect("the server answers"), goes, "{path:?}");
    }
    assert!(
        held.holds_folder(&server, app_path!("/docs/sub"))
            .await
            .expect("answers")
    );
    server
        .write_xattr(app_path!("/docs"), TAGS, b"red")
        .await
        .expect("tag it");
    assert!(!held.holds_folder(&server, app_path!("/docs")).await.expect("answers"));
}

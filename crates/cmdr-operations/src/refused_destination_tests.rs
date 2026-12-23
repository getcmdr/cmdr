//! A copy or move INTO a new folder the destination would hold under another name is refused
//! before anything is made, on every engine; one that's really there takes its files.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{TestDir, wait_until_async};
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::types::Initiator;

use super::{is_its_own_folder, refuse_unholdable_destination, refused_folder_on};
use crate::event_sinks::CollectorEventSink;
use crate::fat_on_linux_test_support::{FatOnLinux, fat_on_linux};
use crate::name_rules::{DestinationNames, in_a_windows_class};
use crate::testing::TestOperations;
use crate::transfer::volume::{
    copy_volumes_with_progress, move_volumes_with_progress, move_within_same_volume_with_progress,
};
use crate::types::{ConflictResolution, VolumeCopyConfig, WriteOperationError};

fn app(path: &str) -> AppPathBuf {
    AppPath::from_normalized(path).expect("a canonical path").to_owned()
}

fn on_a_stick() -> DestinationNames {
    let names = DestinationNames::default();
    names.resolve(fat_on_linux);
    names
}

fn in_memory(name: &str) -> InMemoryVolume {
    InMemoryVolume::new(name).with_space_info(10_000_000, 10_000_000)
}

/// Copies or moves `/a.txt` into `dest` on a stick holding `/dir`; answers the engine's refusal
/// and the names then on the stick and in its `dir`.
async fn transfer_into(dest: &str, moving: bool) -> (Result<(), WriteOperationError>, Vec<String>, bool) {
    let source = Arc::new(in_memory("Source"));
    source
        .create_file(&app("/a.txt"), b"incoming")
        .await
        .expect("a source file");
    let stick: Arc<dyn Volume> = Arc::new(FatOnLinux::over(in_memory("Stick")));
    stick.create_directory(&app("/dir")).await.expect("the user's folder");
    let state = Arc::new(TestOperations::new().new_operation_state(Duration::from_millis(50)));
    let events = Arc::new(CollectorEventSink::new());
    let (sources, dest, config) = (vec![app("/a.txt")], app(dest), VolumeCopyConfig::default());
    let from = Arc::clone(&source) as Arc<dyn Volume>;
    let result = if moving {
        move_volumes_with_progress(events, "op", &state, from, &sources, Arc::clone(&stick), &dest, &config).await
    } else {
        copy_volumes_with_progress(events, "op", &state, from, &sources, Arc::clone(&stick), &dest, &config).await
    };
    let mut held = Vec::new();
    for folder in ["/", "/dir"] {
        let rows = stick.list_directory(&app(folder), None).await.expect("listed");
        held.extend(rows.iter().map(|row| row.path.wire().into_owned()));
    }
    (result.map_err(|f| f.error), held, source.exists(&app("/a.txt")).await)
}

#[tokio::test]
async fn a_typed_folder_ending_in_a_period_is_refused_before_anything_is_made() {
    for moving in [false, true] {
        for (dest, refused) in [
            ("/dir.", "/dir."),
            ("/dir./sub", "/dir."),
            ("/new./sub", "/new."),
            ("/dir/sub.", "/dir/sub."),
        ] {
            let (result, held, source_stays) = transfer_into(dest, moving).await;
            assert!(
                matches!(&result, Err(WriteOperationError::InvalidName { path, .. }) if path == refused),
                "{dest}, moving={moving}: {result:?}"
            );
            assert_eq!(held, ["/dir"], "{dest}, moving={moving}");
            assert!(source_stays, "{dest}, moving={moving}");
        }
    }
}

#[tokio::test]
async fn a_folder_the_stick_can_hold_takes_its_files() {
    for moving in [false, true] {
        let (result, held, source_stays) = transfer_into("/dir/v1.0", moving).await;
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(held, ["/dir", "/dir/v1.0"]);
        assert_eq!(source_stays, !moving);
    }
}

/// The local engines' gate, on the scratch disk under a stick's rules: a folder that isn't there
/// is refused, whichever level of the path it is.
#[test]
fn a_local_destination_that_would_be_renamed_is_refused() {
    let dir = TestDir::new("refused-destination");
    for (dest, refused) in [
        ("dir.", "dir."),
        ("dir./sub", "dir."),
        ("a:b/sub", "a:b"),
        ("sub ", "sub "),
    ] {
        let result = refuse_unholdable_destination(&on_a_stick(), &dir.join(dest));
        let expected = crate::wire_paths::engine_text(&dir.join(refused));
        assert!(
            matches!(&result, Err(WriteOperationError::InvalidName { path, .. }) if *path == expected),
            "{dest}: {result:?}"
        );
    }
    assert_eq!(std::fs::read_dir(&*dir).unwrap().count(), 0, "nothing was made"); // allowed-dir-read: a scratch folder
}

/// NTFS on Linux holds `dir.` beside `dir`, and a folder above the mount can have any name: one
/// that's really there takes the files, on both engines' gates.
#[tokio::test]
async fn a_folder_really_there_under_its_own_name_is_no_refusal() {
    let dir = TestDir::new("own-destination");
    std::fs::create_dir_all(dir.join("dir./sub")).unwrap();
    std::fs::create_dir(dir.join("dir")).unwrap();
    std::fs::create_dir(dir.join("only.")).unwrap();
    let engine = TestOperations::new();
    let disk = crate::host::testing::scratch_disk_root();
    for dest in ["dir.", "dir./sub", "dir./sub/new", "only."] {
        let dest = dir.join(dest);
        assert!(refuse_unholdable_destination(&on_a_stick(), &dest).is_ok(), "{dest:?}");
        let state = engine.new_operation_state(Duration::from_millis(50));
        let (names, app_dest) = (on_a_stick(), crate::testing::app_path_of(&dest));
        let on_volume = refused_folder_on(&names, state.scope().host(), &disk, &app_dest).await;
        assert_eq!(on_volume, None, "{dest:?}");
    }
    // The first level that isn't there is the refused one.
    let refusal = refuse_unholdable_destination(&on_a_stick(), &dir.join("dir./sub/new./x"));
    assert!(
        matches!(&refusal, Err(WriteOperationError::InvalidName { path, .. }) if path.ends_with("new.")),
        "{refusal:?}"
    );
}

/// The driver answering for the stripped name: one node under two names.
#[test]
fn a_name_that_opens_its_stripped_name_is_not_its_own() {
    let dir = TestDir::new("aliased-destination");
    std::fs::write(dir.join("dir"), b"").unwrap();
    std::fs::hard_link(dir.join("dir"), dir.join("dir.")).unwrap();
    assert!(!is_its_own_folder(&dir.join("dir.")));
    assert!(!is_its_own_folder(&dir.join("missing.")));
}

/// Most destinations never ask the disk for its rules.
#[test]
fn an_ordinary_path_asks_nothing() {
    for name in ["Photos", "v1.0", ".hidden", "München", "a b"] {
        assert!(!in_a_windows_class(name), "{name}");
    }
    let names = DestinationNames::default();
    refuse_unholdable_destination(&names, Path::new("/home/user/v1.0/new")).unwrap();
    names.resolve(fat_on_linux);
    assert!(names.refuses("dir.".as_ref()), "the rules were still unresolved");
}

/// A move that stays on the stick makes its folder through a third door.
#[tokio::test]
async fn a_move_within_the_stick_into_such_a_folder_is_refused_too() {
    let stick: Arc<dyn Volume> = Arc::new(FatOnLinux::over(in_memory("Stick")));
    stick.create_directory(&app("/dir")).await.expect("the user's folder");
    stick.create_file(&app("/a.txt"), b"mine").await.expect("a file");
    let state = Arc::new(TestOperations::new().new_operation_state(Duration::from_millis(50)));
    let events = Arc::new(CollectorEventSink::new());

    let result = move_within_same_volume_with_progress(
        events,
        "op",
        &state,
        Arc::clone(&stick),
        &[app("/a.txt")],
        &app("/dir./sub"),
        &VolumeCopyConfig::default(),
    )
    .await;

    assert!(
        matches!(&result, Err(WriteOperationError::InvalidName { path, .. }) if path == "/dir."),
        "{result:?}"
    );
    assert!(stick.exists(&app("/a.txt")).await);
    let held = stick.list_directory(&app("/dir"), None).await.expect("listed");
    assert!(held.is_empty(), "{held:?}");
}

/// A compress into a typed `dir.` would put its archive into `dir`.
#[tokio::test]
async fn a_compress_into_such_a_folder_is_refused_before_anything_is_written() {
    let source = Arc::new(in_memory("Source"));
    source
        .create_file(&app("/a.txt"), b"packed")
        .await
        .expect("a source file");
    let stick: Arc<dyn Volume> = Arc::new(FatOnLinux::over(in_memory("Stick")));
    stick.create_directory(&app("/dir")).await.expect("the user's folder");
    let engine = TestOperations::new();
    engine.volumes().register("stick", Arc::clone(&stick));
    let events = Arc::new(CollectorEventSink::new());

    engine
        .compress_start(
            Arc::clone(&events) as _,
            source,
            vec!["/a.txt".into()],
            "/dir./packed.zip".into(),
            "stick".into(),
            ConflictResolution::Overwrite,
            0,
            None,
            None,
            Initiator::User,
        )
        .await
        .expect("the compress starts");
    wait_until_async(Duration::from_secs(10), "the compress to settle", || {
        !events.settled.lock_ignore_poison().is_empty()
    })
    .await;

    let errors = events.errors.lock_ignore_poison().clone();
    assert!(
        matches!(&errors[..], [e] if matches!(&e.error, WriteOperationError::InvalidName { path, .. } if path == "/dir.")),
        "{errors:?}"
    );
    let held = stick.list_directory(&app("/dir"), None).await.expect("listed");
    assert!(held.is_empty(), "{held:?}");
}

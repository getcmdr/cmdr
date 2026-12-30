//! `name_rules_at`: the destination's format decides, by backend or by probing
//! the path the host reaches.

use std::path::Path;
use std::sync::Arc;

use cmdr_fs::testing::{TestDir, test_volume_id};
use cmdr_fs::validation::{HOST_PATH_LIMIT, LengthLimit, NameFormat, NameRules, NameTier};
use cmdr_fs::volume::{BackendKind, InMemoryVolume, Volume, root_volume_id};

use super::{DestinationNames, HeldNames, name_rules_at};
use crate::testing::TestOperations;

fn register(engine: &TestOperations, id: &str, backend: BackendKind) {
    let volume = InMemoryVolume::new(id).with_backend_kind(backend);
    engine
        .volumes()
        .register(&test_volume_id(id), Arc::new(volume) as Arc<dyn Volume>);
}

#[tokio::test]
async fn a_backend_that_serves_its_own_io_answers_by_its_kind() {
    let engine = TestOperations::new();
    for (id, backend, rules) in [
        (
            "share",
            BackendKind::Smb,
            NameRules::smb_share().with_path_limit(Some(LengthLimit::SMB_PATH)),
        ),
        ("phone", BackendKind::Mtp, NameRules::POSIX),
        ("server", BackendKind::Sftp, NameRules::POSIX),
        ("bucket", BackendKind::S3, NameRules::POSIX),
        ("zip", BackendKind::Archive, NameRules::POSIX),
    ] {
        register(&engine, id, backend);
        assert_eq!(
            name_rules_at(engine.host(), &test_volume_id(id), Path::new("/x")).await,
            rules,
            "{backend:?}"
        );
    }
}

#[tokio::test]
async fn an_unregistered_volume_takes_posix_names() {
    let engine = TestOperations::new();
    assert_eq!(
        name_rules_at(engine.host(), &test_volume_id("gone"), Path::new("/x")).await,
        NameRules::POSIX
    );
}

/// #1228: a backend that serves its own I/O isn't held to the host's
/// `PATH_MAX`. Only the path API that reaches a path limits it.
#[tokio::test]
async fn only_the_host_path_api_holds_paths_to_the_host_limit() {
    let engine = TestOperations::new();
    register(&engine, "phone", BackendKind::Mtp);
    assert_eq!(
        name_rules_at(engine.host(), &test_volume_id("phone"), Path::new("/x"))
            .await
            .path_limit,
        None
    );
    engine.register_local_root();
    let dir = TestDir::new("name_rules_path_limit");
    assert_eq!(
        name_rules_at(engine.host(), &root_volume_id(), &dir).await.path_limit,
        Some(HOST_PATH_LIMIT)
    );
}

/// The local disk is probed at the folder: the scratch dir sits on the boot
/// disk (APFS on macOS, ext4 or similar on Linux), which takes POSIX names.
/// An exFAT stick answers `Windows` through the same probe; that half is
/// pinned by `FilesystemKind::name_rules` and the note's hand-run evidence,
/// since tests may not attach a FAT image (`cmdr_fs::testing::disk_images`).
#[tokio::test]
async fn the_local_disk_answers_for_the_folder_it_holds() {
    let engine = TestOperations::new();
    engine.register_local_root();
    let dir = TestDir::new("name_rules_local");
    let rules = name_rules_at(engine.host(), &root_volume_id(), &dir).await;
    // Windows reads the scratch disk's real format (NTFS, `GetVolumeInformationW`).
    let expected = if cfg!(target_os = "windows") {
        NameFormat::Windows
    } else {
        NameFormat::Posix
    };
    assert_eq!(rules.format, expected);
}

/// On a Windows host a local disk is never held to rules weaker than Win32's own
/// refusals, whatever the kind lookup answers: `a:b` would write an NTFS stream,
/// `con` and `dup.` names Explorer can't open, and `x\y` would move into `x`.
#[cfg(target_os = "windows")]
#[tokio::test]
async fn a_windows_local_disk_refuses_what_win32_refuses() {
    use cmdr_fs::validation::validate_filename;
    let engine = TestOperations::new();
    engine.register_local_root();
    let dir = TestDir::new("name_rules_win32");
    for probe in [dir.to_path_buf(), dir.join("missing").join("deeper")] {
        let rules = name_rules_at(engine.host(), cmdr_fs::volume::root_volume_id_ref(), &probe).await;
        for name in ["a:b", "con", "con.txt", "dup.", "dup ", "x\\y", "tab\tname"] {
            assert!(validate_filename(name, rules).is_err(), "{name:?} passed at {probe:?}");
        }
    }
}

/// Only a driver that lands a folder under another name with no error is held to the rules for
/// one: ntfs3 keeps `dir.`, vfat and exfat make it `dir`.
#[test]
fn only_ntfs_answers_for_itself_about_a_refused_folder_name() {
    use cmdr_fs::filesystem_kind::FilesystemKind;

    for raw_type in ["ntfs3", "ntfs-3g", "fuse.ntfs-3g"] {
        assert!(super::answers_for_a_refused_name(FilesystemKind::from_raw_type(
            raw_type
        )));
    }
    for raw_type in ["vfat", "exfat"] {
        let kind = FilesystemKind::from_raw_type(raw_type);
        assert!(!super::answers_for_a_refused_name(kind), "{raw_type}");
    }
}

/// NTFS from Windows, as data: a name a source has lands as it is, one somebody chose for the
/// item (typed in the copy dialog's box) is asked about, and only at the top, where it lands.
#[test]
fn a_chosen_name_is_held_to_the_rules_and_a_sources_own_is_not() {
    let names = DestinationNames::default();
    let ntfs = HeldNames {
        rules: NameRules {
            windows_characters: NameTier::Refuse,
            reserved_names: NameTier::Refuse,
            ..NameRules::windows_format()
        },
        keeps_names_win32_rewrites: true,
        new_names: vec![(0, "chosen.".into()), (0, "nul".into())],
    };
    assert!(names.rules.set(ntfs).is_ok());
    for (relative, refused) in [
        ("notes.", None),
        ("aux.txt", None),
        ("work./sub ", None),
        ("chosen.", Some("chosen.")),
        ("chosen./in.txt", Some("chosen.")),
        ("nul", Some("nul")),
        ("work/chosen.", None),
        ("a?b", Some("a?b")),
    ] {
        assert_eq!(
            names.first_refused(Path::new(relative)),
            refused.map(std::ffi::OsStr::new),
            "{relative:?}"
        );
    }
}

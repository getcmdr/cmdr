//! The Windows write probe against real NTFS: what it allows, what it refuses (a folder
//! whose DACL denies new files, with the backup and restore privileges enabled or not),
//! and what it can't read as either, like a sharing violation. And the read-only attribute as
//! Locked: what a permanent delete and an Overwrite do with it.

use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

use super::{WriteProbe, write_probe};

/// Everyone, whatever Windows' display language calls it.
const EVERYONE: &str = "*S-1-1-0";

fn icacls(path: &Path, args: &[&str]) {
    let status = Command::new("icacls")
        .arg(path)
        .args(args)
        .stdout(Stdio::null())
        .status()
        .expect("run icacls");
    assert!(status.success(), "icacls {} {args:?}", path.display());
}

/// Takes away everyone's right to add a file to `folder`, this process's too.
fn deny_new_files(folder: &Path) {
    icacls(folder, &["/deny", &format!("{EVERYONE}:(WD)")]);
}

fn junction(link: &Path, target: &Path) {
    let made = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .is_ok_and(|out| out.status.success());
    assert!(made, "mklink /J {}", link.display());
}

/// Turns off every privilege this process's token holds, as a normal desktop session has
/// them: GitHub's hosted runner starts with the backup and restore ones enabled, and an
/// open with backup semantics then gets past any DACL. For the process's whole life,
/// which nextest makes one test.
fn drop_privileges() {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{AdjustTokenPrivileges, TOKEN_ADJUST_PRIVILEGES};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the pseudo handle needs no closing; `token` receives a handle closed below.
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES, &raw mut token) };
    assert_ne!(opened, 0, "{}", std::io::Error::last_os_error());
    // SAFETY: `token` is open with the right this asks for; "disable all" reads no other argument.
    let adjusted = unsafe {
        AdjustTokenPrivileges(
            token,
            1,
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    // SAFETY: `token` is ours and nothing uses it after this.
    unsafe { CloseHandle(token) };
    assert_ne!(adjusted, 0, "{}", std::io::Error::last_os_error());
}

/// #1377: with the backup and restore privileges enabled (a service, an elevated CI
/// runner), an open with backup semantics is granted whatever the DACL says, so the probe
/// said Allowed for a folder the copy's own creates then couldn't write.
#[test]
fn a_folder_whose_dacl_denies_new_files_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("denied");
    std::fs::create_dir(&folder).unwrap();
    deny_new_files(&folder);

    let created = std::fs::File::create(folder.join("new.txt"));
    let probe = write_probe(&folder);
    let preflight = crate::validation::validate_destination_writable(&folder);
    let named = crate::validation::refusing_folder(&folder.join("new.txt"));
    icacls(&folder, &["/remove:d", EVERYONE]);
    let after = write_probe(&folder);

    assert_eq!(
        created.err().and_then(|e| e.raw_os_error()),
        Some(5),
        "the write the probe speaks for is refused"
    );
    assert_eq!(probe, WriteProbe::Refused(5), "ERROR_ACCESS_DENIED");
    assert!(
        matches!(
            preflight,
            Err(crate::types::WriteOperationError::PermissionDenied { .. })
        ),
        "{preflight:?}"
    );
    assert_eq!(named, Some(crate::wire_paths::engine_text(&folder)));
    assert_eq!(after, WriteProbe::Allowed, "the refusal was the DACL's");
}

/// The same folder in a normal desktop session, whose token holds the privileges disabled.
#[test]
fn a_denied_folder_is_refused_without_the_privileges_too() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("denied");
    std::fs::create_dir(&folder).unwrap();
    deny_new_files(&folder);
    drop_privileges();

    let denied = write_probe(&folder);
    icacls(&folder, &["/remove:d", EVERYONE]);

    assert_eq!(denied, WriteProbe::Refused(5));
    assert_eq!(write_probe(&folder), WriteProbe::Allowed);
}

/// A drop box: everyone may add a file, and nothing else. Opening the folder itself asks
/// for more than that (`CreateFileW` always adds `SYNCHRONIZE`), so a refused open is no
/// proof a write would be.
#[test]
fn a_folder_that_only_takes_new_files_is_never_refused() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("drop_box");
    std::fs::create_dir(&folder).unwrap();
    // `X`: with its privileges off, this process needs it to reach the new file by path.
    icacls(&folder, &["/inheritance:r", "/grant:r", &format!("{EVERYONE}:(WD,X)")]);
    drop_privileges();

    let probe = write_probe(&folder);
    let created = std::fs::File::create(folder.join("new.txt"));
    icacls(&folder, &["/reset"]);

    assert!(created.is_ok(), "the folder takes a new file: {created:?}");
    assert!(!matches!(probe, WriteProbe::Refused(_)), "{probe:?}");
}

/// A write through a link lands in the target, so the target's DACL answers, ❌ never the
/// link's own.
#[test]
fn a_folder_link_answers_for_its_target() {
    let dir = tempfile::tempdir().unwrap();
    let denied = dir.path().join("denied");
    let open = dir.path().join("open");
    std::fs::create_dir(&denied).unwrap();
    std::fs::create_dir(&open).unwrap();
    let to_denied = dir.path().join("to_denied");
    let to_open = dir.path().join("to_open");
    junction(&to_denied, &denied);
    junction(&to_open, &open);
    deny_new_files(&denied);
    icacls(&to_open, &["/deny", &format!("{EVERYONE}:(WD)"), "/L"]);

    let refused = write_probe(&to_denied);
    let allowed = write_probe(&to_open);
    let created = std::fs::File::create(to_open.join("new.txt"));
    icacls(&denied, &["/remove:d", EVERYONE]);

    assert_eq!(refused, WriteProbe::Refused(5), "to the denied folder: {refused:?}");
    assert!(created.is_ok(), "{created:?}");
    assert_eq!(allowed, WriteProbe::Allowed, "to the open folder: {allowed:?}");
}

/// A filesystem or redirector that doesn't do the probe's open says nothing about a write, so it
/// can't block one; a refusal, a read-only disk, and a path that's gone still do.
#[test]
fn an_open_the_filesystem_doesnt_do_is_no_refusal() {
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED, ERROR_PATH_NOT_FOUND, ERROR_WRITE_PROTECT,
    };
    for code in [ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED] {
        assert!(super::says_nothing(code), "{code}");
    }
    for code in [ERROR_ACCESS_DENIED, ERROR_WRITE_PROTECT, ERROR_PATH_NOT_FOUND] {
        assert!(!super::says_nothing(code), "{code}");
    }
}

/// Explorer marks a customized folder read-only, and NTFS doesn't enforce it.
#[test]
fn a_customized_folder_takes_writes() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("customized");
    std::fs::create_dir(&folder).unwrap();
    set_read_only(&folder, true);
    let probe = write_probe(&folder);
    set_read_only(&folder, false);
    assert_eq!(probe, WriteProbe::Allowed);
}

#[test]
fn a_fresh_folder_and_a_file_in_it_take_writes() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("plain.txt");
    std::fs::write(&file, b"x").unwrap();
    assert_eq!(write_probe(dir.path()), WriteProbe::Allowed);
    assert_eq!(write_probe(&file), WriteProbe::Allowed);
}

#[test]
fn a_read_only_file_is_refused_and_left_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("locked.txt");
    std::fs::write(&file, b"keep me").unwrap();
    let mut permissions = std::fs::metadata(&file).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&file, permissions.clone()).unwrap();

    assert!(
        matches!(write_probe(&file), WriteProbe::Refused(5)),
        "ERROR_ACCESS_DENIED"
    );
    assert_eq!(std::fs::read(&file).unwrap(), b"keep me");

    #[allow(
        clippy::permissions_set_readonly_false,
        reason = "on Windows this only clears the read-only attribute, so the scratch folder can go"
    )]
    permissions.set_readonly(false);
    std::fs::set_permissions(&file, permissions).unwrap();
}

#[test]
fn a_missing_path_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    assert!(matches!(write_probe(&dir.path().join("nope")), WriteProbe::Refused(_)));
}

#[test]
fn a_file_another_handle_holds_unshared_is_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("held.txt");
    std::fs::write(&file, b"x").unwrap();
    let _held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&file)
        .unwrap();
    assert_eq!(write_probe(&file), WriteProbe::Unknown);
}

#[test]
fn a_folder_past_max_path_is_probed_whole() {
    let dir = tempfile::tempdir().unwrap();
    let mut deep = dir.path().to_path_buf();
    while deep.as_os_str().len() < 300 {
        deep.push("a_long_folder_name_for_the_probe");
    }
    std::fs::create_dir_all(&deep).unwrap();
    assert_eq!(write_probe(&deep), WriteProbe::Allowed);
}

fn set_read_only(path: &Path, read_only: bool) {
    let mut permissions = std::fs::metadata(path).unwrap().permissions();
    #[allow(
        clippy::permissions_set_readonly_false,
        reason = "on Windows this only sets or clears the read-only attribute"
    )]
    permissions.set_readonly(read_only);
    std::fs::set_permissions(path, permissions).unwrap();
}

#[test]
fn a_read_only_file_is_locked_and_a_read_only_folder_is_not() {
    use super::{is_locked_item, locked_against_removal};

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("frozen.txt");
    std::fs::write(&file, b"x").unwrap();
    let folder = dir.path().join("customized");
    std::fs::create_dir(&folder).unwrap();
    assert!(!is_locked_item(&file), "a plain file is free");

    set_read_only(&file, true);
    set_read_only(&folder, true);

    assert!(is_locked_item(&file) && locked_against_removal(&file));
    assert!(
        !is_locked_item(&folder),
        "a folder's read-only bit is Explorer's customization marker, not a lock"
    );
    assert!(!locked_against_removal(&dir.path().join("missing")));
    set_read_only(&file, false);
    set_read_only(&folder, false);
}

/// `std::fs::remove_file` deletes a read-only file on Windows, so without the up-front
/// ask a permanent delete would walk straight through the lock.
#[test]
fn a_permanent_delete_refuses_a_read_only_file_as_locked_and_keeps_it() {
    use crate::delete::delete_files_with_progress_inner;
    use crate::event_sinks::CollectorEventSink;
    use crate::testing::TestOperations;
    use crate::types::{WriteOperationConfig, WriteOperationError};

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("frozen.txt");
    std::fs::write(&file, b"keep me").unwrap();
    set_read_only(&file, true);
    let events = CollectorEventSink::new();
    let engine = TestOperations::new();
    let state = std::sync::Arc::new(engine.new_operation_state(std::time::Duration::from_millis(0)));

    let result = delete_files_with_progress_inner(
        &events,
        &cmdr_operation_log::types::OperationId::from_wire("op-delete-read-only"),
        &state,
        std::slice::from_ref(&file),
        &WriteOperationConfig::default(),
    );

    assert!(
        matches!(result, Err(WriteOperationError::FileLocked { .. })),
        "{result:?}"
    );
    assert_eq!(std::fs::read(&file).unwrap(), b"keep me");
    set_read_only(&file, false);
}

/// A drive other than the boot one deletes through the volume walk, whose backend unlinks
/// with `std::fs::remove_file` too: the same up-front ask keeps a read-only file there, so
/// the rule holds on every drive.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_volume_delete_refuses_a_read_only_file_as_locked_and_keeps_it() {
    use crate::delete::delete_volume_files_with_progress_inner;
    use crate::event_sinks::CollectorEventSink;
    use crate::testing::TestOperations;
    use crate::types::{WriteOperationConfig, WriteOperationError};

    let dir = tempfile::tempdir().unwrap();
    let free = dir.path().join("free.txt");
    std::fs::write(&free, b"free").unwrap();
    let file = dir.path().join("frozen.txt");
    std::fs::write(&file, b"keep me").unwrap();
    set_read_only(&file, true);
    let engine = TestOperations::new();
    let state = std::sync::Arc::new(engine.new_operation_state(std::time::Duration::from_millis(0)));
    let volume = super::folder_volume("test", dir.path().to_path_buf(), engine.host().volume_host().clone());
    let result = delete_volume_files_with_progress_inner(
        volume,
        &cmdr_fs::testing::test_volume_id("vol-test"),
        &CollectorEventSink::new(),
        &cmdr_operation_log::types::OperationId::from_wire("op-volume-delete-read-only"),
        &state,
        &[cmdr_fs::app_path::AppPathBuf::from_native(&file).unwrap()],
        &WriteOperationConfig::default(),
    )
    .await;

    assert!(
        matches!(result, Err(WriteOperationError::FileLocked { .. })),
        "{result:?}"
    );
    assert_eq!(std::fs::read(&file).unwrap(), b"keep me");
    assert_eq!(std::fs::read(&free).unwrap(), b"free", "and nothing else was touched");
    set_read_only(&file, false);
}

/// A destination another program holds open can't step aside: the Overwrite refuses as
/// `FileInUse` (the dialog's "close it there" with a Retry), never an unexplained failure.
#[test]
fn an_overwrite_onto_a_file_another_program_holds_open_refuses_as_in_use_and_keeps_it() {
    use crate::host::Announced;
    use crate::overwrite::{PostLanding, Staged, stage_and_land_file};
    use crate::testing::TestOperations;
    use crate::types::WriteOperationError;

    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("open.txt");
    std::fs::write(&dest, b"keep me").unwrap();
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&dest)
        .unwrap();
    let state = std::sync::Arc::new(TestOperations::new().new_operation_state(std::time::Duration::from_millis(0)));

    let result = stage_and_land_file(&state, Announced::assumed(&dest), true, PostLanding::Apply, |temp| {
        std::fs::write(temp, b"new").unwrap();
        Ok(Staged::bytes(3))
    });
    drop(held);

    assert!(
        matches!(result, Err(WriteOperationError::FileInUse { .. })),
        "{:?}",
        result.err()
    );
    assert_eq!(std::fs::read(&dest).unwrap(), b"keep me");
}

/// Another program reads the destination and shares it, as most do: the Overwrite lands, and the
/// reader keeps the old bytes. ❗ Which way it lands isn't asserted: `std`'s rename should replace it
/// in one step, and where Windows refuses that, the aside lands it.
#[test]
fn an_overwrite_onto_a_file_another_program_shares_lands() {
    use crate::host::Announced;
    use crate::overwrite::{PostLanding, Staged, stage_and_land_file};
    use crate::testing::TestOperations;
    use std::io::Read as _;

    const SHARE_ALL: u32 = 0x7;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("shared.txt");
    std::fs::write(&dest, b"old").unwrap();
    let mut held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(SHARE_ALL)
        .open(&dest)
        .unwrap();
    let state = std::sync::Arc::new(TestOperations::new().new_operation_state(std::time::Duration::from_millis(0)));

    stage_and_land_file(&state, Announced::assumed(&dest), true, PostLanding::Apply, |temp| {
        std::fs::write(temp, b"new").unwrap();
        Ok(Staged::bytes(3))
    })
    .expect("a shared file is replaced");

    let mut seen = String::new();
    held.read_to_string(&mut seen).unwrap();
    assert_eq!(seen, "old", "the reader keeps the file it opened");
    drop(held);
    assert_eq!(std::fs::read(&dest).unwrap(), b"new");
}

/// The landing's rename would carry a read-only destination aside and delete it, so an
/// Overwrite refuses it as Locked before writing a byte.
#[test]
fn an_overwrite_refuses_a_read_only_destination_as_locked_and_keeps_it() {
    use crate::host::Announced;
    use crate::overwrite::{PostLanding, Staged, stage_and_land_file};
    use crate::testing::TestOperations;
    use crate::types::WriteOperationError;

    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("frozen.txt");
    std::fs::write(&dest, b"keep me").unwrap();
    set_read_only(&dest, true);
    let state = std::sync::Arc::new(TestOperations::new().new_operation_state(std::time::Duration::from_millis(0)));

    let result = stage_and_land_file(&state, Announced::assumed(&dest), true, PostLanding::Apply, |temp| {
        std::fs::write(temp, b"new").unwrap();
        Ok(Staged::bytes(3))
    });

    assert!(
        matches!(result, Err(WriteOperationError::FileLocked { .. })),
        "{:?}",
        result.err()
    );
    assert_eq!(std::fs::read(&dest).unwrap(), b"keep me");
    let names: Vec<_> = cmdr_fs::dir_read::read_dir(dir.path())
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(names.len(), 1, "no temp or aside left: {names:?}");
    set_read_only(&dest, false);
}

//! Tests for what Quick Look previews (`preview_target`).

use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::testing::{app_path_of_native, app_path_of_wire};

use super::{PreviewTarget, PullTickets, resolve_preview_target_in};
use crate::file_viewer::copy_cache::SharedCopies;
use crate::quick_look::QuickLookOutcome;

/// Registers a real local-FS "root" volume so the archive route finds a parent.
fn ensure_root_volume() {
    use crate::file_system::volume::manager::get_volume_manager;
    use cmdr_local::LocalVolume;
    let scratch = cmdr_fs::testing::scratch_root();
    let fs_root = scratch.ancestors().last().expect("an absolute path has a root");
    get_volume_manager().register_if_absent(
        &cmdr_fs::testing::test_volume_id("root"),
        Arc::new(LocalVolume::local_folder(
            "Test root",
            fs_root,
            crate::volume_host::host(),
        )),
    );
}

fn build_zip(path: &Path, entries: &[(&str, &[u8])]) {
    use zip::write::SimpleFileOptions;
    let mut writer = zip::ZipWriter::new(std::fs::File::create(path).expect("create zip"));
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, content) in entries {
        writer.start_file(*name, opts).expect("start file");
        writer.write_all(content).expect("write entry");
    }
    writer.finish().expect("finish zip");
}

fn entries_in(dir: &Path) -> usize {
    cmdr_fs::dir_read::read_dir(dir).map(|it| it.count()).unwrap_or(0)
}

#[test]
fn a_file_of_its_own_previews_as_itself() {
    ensure_root_volume();
    let src = tempfile::tempdir().expect("src dir");
    let plain = src.path().join("notes.txt");
    std::fs::write(&plain, b"hi").expect("seed");
    let extract = tempfile::tempdir().expect("extract dir");
    let tickets = PullTickets::new();

    let got = resolve_preview_target_in(
        &app_path_of_native(&plain),
        "root",
        extract.path(),
        1_000,
        &tickets.begin(),
        SharedCopies::leaked(),
    );

    assert!(matches!(&got, PreviewTarget::Path(p) if p == &plain), "got {got:?}");
    assert_eq!(entries_in(extract.path()), 0, "nothing copied");
}

#[test]
fn an_entry_inside_a_zip_previews_as_a_temp_copy_that_goes_with_the_preview() {
    ensure_root_volume();
    let src = tempfile::tempdir().expect("src dir");
    let zip = src.path().join("bundle.zip");
    build_zip(&zip, &[("photo.txt", b"hello")]);
    let extract = tempfile::tempdir().expect("extract dir");
    let tickets = PullTickets::new();

    let got = resolve_preview_target_in(
        &app_path_of_native(&zip.join("photo.txt")),
        "root",
        extract.path(),
        1_000,
        &tickets.begin(),
        SharedCopies::leaked(),
    );

    let (shown, copy) = got.into_shown().expect("an entry under the limit shows");
    assert_eq!(
        shown.file_name().and_then(|n| n.to_str()),
        Some("photo.txt"),
        "keeps its name for the panel"
    );
    assert_eq!(std::fs::read(&shown).expect("the copy is on disk"), b"hello");
    drop(copy);
    assert_eq!(entries_in(extract.path()), 1, "kept for going back");
}

#[test]
fn an_entry_over_the_limit_is_refused_with_its_size_before_anything_is_copied() {
    ensure_root_volume();
    let src = tempfile::tempdir().expect("src dir");
    let zip = src.path().join("bundle.zip");
    build_zip(&zip, &[("big.bin", &[0u8; 2_000])]);
    let extract = tempfile::tempdir().expect("extract dir");
    let tickets = PullTickets::new();

    let got = resolve_preview_target_in(
        &app_path_of_native(&zip.join("big.bin")),
        "root",
        extract.path(),
        1_000,
        &tickets.begin(),
        SharedCopies::leaked(),
    );

    assert!(
        matches!(
            got,
            PreviewTarget::Refused(QuickLookOutcome::TooLarge {
                size: 2_000,
                limit: 1_000
            })
        ),
        "got {got:?}"
    );
    assert_eq!(entries_in(extract.path()), 0, "refused before a temp exists");
}

#[test]
fn a_request_a_newer_one_took_over_copies_nothing() {
    ensure_root_volume();
    let src = tempfile::tempdir().expect("src dir");
    let zip = src.path().join("bundle.zip");
    build_zip(&zip, &[("a.txt", b"a")]);
    let extract = tempfile::tempdir().expect("extract dir");
    let tickets = PullTickets::new();
    let stale = tickets.begin();
    let _newer = tickets.begin();

    let got = resolve_preview_target_in(
        &app_path_of_native(&zip.join("a.txt")),
        "root",
        extract.path(),
        1_000,
        &stale,
        SharedCopies::leaked(),
    );

    assert!(
        matches!(got, PreviewTarget::Refused(QuickLookOutcome::Superseded)),
        "got {got:?}"
    );
    assert_eq!(entries_in(extract.path()), 0, "a stale pull leaves no temp");
}

/// Registers a volume whose paths macOS can't open (standing in for a phone over MTP or
/// ADB, or an SFTP, S3, or WebDAV server) under `id`, holding one `name` with `content`,
/// and returns that file's path as the pane hands it over.
fn a_file_on_a_volume_macos_cant_open(id: &str, name: &str, content: &[u8]) -> AppPathBuf {
    use crate::file_system::volume::manager::get_volume_manager;
    use crate::file_system::volume::{InMemoryVolume, Volume as _};
    use cmdr_fs::app_path::AppPath;

    let root = format!("mtp://{id}/1");
    let volume = InMemoryVolume::new("Phone").with_root(&root);
    let path = format!("{root}/{name}");
    tauri::async_runtime::block_on(
        volume.create_file(AppPath::from_normalized(&path).expect("a canonical app path"), content),
    )
    .expect("seed the file");
    assert!(
        !volume.paths_are_os_visible(),
        "the fixture must model a protocol-only volume"
    );
    get_volume_manager().register(&cmdr_fs::testing::test_volume_id(id), Arc::new(volume));
    app_path_of_wire(&path)
}

#[test]
fn a_file_on_a_phone_or_server_previews_as_a_temp_copy_that_goes_with_the_preview() {
    let path = a_file_on_a_volume_macos_cant_open("ql-phone-copy", "photo.txt", b"hello");
    let extract = tempfile::tempdir().expect("extract dir");
    let tickets = PullTickets::new();

    let got = resolve_preview_target_in(
        &path,
        "ql-phone-copy",
        extract.path(),
        1_000,
        &tickets.begin(),
        SharedCopies::leaked(),
    );

    let (shown, copy) = got.into_shown().expect("a file under the limit shows");
    assert_eq!(
        shown.file_name().and_then(|n| n.to_str()),
        Some("photo.txt"),
        "keeps its name for the panel"
    );
    assert_eq!(std::fs::read(&shown).expect("the copy is on disk"), b"hello");
    drop(copy);
    assert_eq!(entries_in(extract.path()), 1, "kept for going back");
}

#[test]
fn a_file_on_a_phone_or_server_over_the_limit_is_refused_with_its_size_before_anything_is_copied() {
    let path = a_file_on_a_volume_macos_cant_open("ql-phone-big", "big.bin", &[0u8; 2_000]);
    let extract = tempfile::tempdir().expect("extract dir");
    let tickets = PullTickets::new();

    let got = resolve_preview_target_in(
        &path,
        "ql-phone-big",
        extract.path(),
        1_000,
        &tickets.begin(),
        SharedCopies::leaked(),
    );

    assert!(
        matches!(
            got,
            PreviewTarget::Refused(QuickLookOutcome::TooLarge {
                size: 2_000,
                limit: 1_000
            })
        ),
        "got {got:?}"
    );
    assert_eq!(entries_in(extract.path()), 0, "refused before a temp exists");
}

#[test]
fn a_pull_from_a_phone_or_server_a_newer_request_took_over_copies_nothing() {
    let path = a_file_on_a_volume_macos_cant_open("ql-phone-stale", "a.txt", b"a");
    let extract = tempfile::tempdir().expect("extract dir");
    let tickets = PullTickets::new();
    let stale = tickets.begin();
    let _newer = tickets.begin();

    let got = resolve_preview_target_in(
        &path,
        "ql-phone-stale",
        extract.path(),
        1_000,
        &stale,
        SharedCopies::leaked(),
    );

    assert!(
        matches!(got, PreviewTarget::Refused(QuickLookOutcome::Superseded)),
        "got {got:?}"
    );
    assert_eq!(entries_in(extract.path()), 0, "a stale pull leaves no temp");
}

#[test]
fn a_new_ticket_stops_the_one_before_and_takes_its_place() {
    let tickets = PullTickets::new();
    let first = tickets.begin();
    assert!(tickets.is_current(&first));
    assert!(!first.cancel.load(std::sync::atomic::Ordering::Relaxed));

    let second = tickets.begin();

    assert!(!tickets.is_current(&first), "the older request no longer shows");
    assert!(
        first.cancel.load(std::sync::atomic::Ordering::Relaxed),
        "its pull is told to stop"
    );
    assert!(tickets.is_current(&second));
    assert!(!second.cancel.load(std::sync::atomic::Ordering::Relaxed));
}

/// A row the panel can't preview shows its own name with its type's generic icon, so the
/// stand-in keeps the row's file name and must never exist (an existing file would preview).
#[test]
fn a_refused_row_stands_in_by_its_name_at_a_path_that_never_exists() {
    for (row, name) in [
        ("/x/videos.zip/huge.mov", "huge.mov"),
        ("mtp://phone-1/DCIM/IMG_0001.jpg", "IMG_0001.jpg"),
    ] {
        let stand_in = super::no_preview_stand_in(row);
        assert_eq!(stand_in.file_name().and_then(|n| n.to_str()), Some(name));
        assert!(!stand_in.exists(), "{} must not exist", stand_in.display());
        assert!(
            !stand_in.parent().is_some_and(Path::exists),
            "nothing creates the stand-ins' folder"
        );
    }
}

/// Previews `path` and lets the panel move off it, answering where its copy was.
fn preview_then_leave(
    path: &AppPathBuf,
    volume_id: &str,
    extract: &Path,
    limit: u64,
    copies: &'static SharedCopies,
) -> std::path::PathBuf {
    let tickets = PullTickets::new();
    let got = resolve_preview_target_in(path, volume_id, extract, limit, &tickets.begin(), copies);
    let (shown, copy) = got.into_shown().expect("shows");
    drop(copy);
    shown
}

#[test]
fn going_back_to_an_entry_inside_a_zip_reuses_its_copy() {
    ensure_root_volume();
    let src = tempfile::tempdir().expect("src dir");
    let zip = src.path().join("bundle.zip");
    build_zip(&zip, &[("photo.txt", b"hello")]);
    let extract = tempfile::tempdir().expect("extract dir");
    let copies = SharedCopies::leaked();
    let entry = app_path_of_native(&zip.join("photo.txt"));

    let first = preview_then_leave(&entry, "root", extract.path(), 1_000, copies);
    let again = preview_then_leave(&entry, "root", extract.path(), 1_000, copies);

    assert_eq!(first, again, "the same copy, no second pull");
    assert_eq!(entries_in(extract.path()), 1);
}

#[test]
fn a_rewritten_archive_is_pulled_again() {
    ensure_root_volume();
    let src = tempfile::tempdir().expect("src dir");
    let zip = src.path().join("bundle.zip");
    build_zip(&zip, &[("photo.txt", b"hello")]);
    let extract = tempfile::tempdir().expect("extract dir");
    let copies = SharedCopies::leaked();
    let entry = app_path_of_native(&zip.join("photo.txt"));
    let first = preview_then_leave(&entry, "root", extract.path(), 1_000, copies);

    // Same entry name and size, new bytes, and the archive's date moves.
    build_zip(&zip, &[("photo.txt", b"HELLO")]);
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    std::fs::File::options()
        .write(true)
        .open(&zip)
        .and_then(|file| file.set_modified(later))
        .expect("move the archive's date");
    let again = preview_then_leave(&entry, "root", extract.path(), 1_000, copies);

    assert_ne!(first, again, "a fresh copy");
    assert_eq!(std::fs::read(&again).expect("on disk"), b"HELLO");
}

#[test]
fn a_kept_copy_still_answers_too_large_once_the_limit_drops_below_it() {
    let path = a_file_on_a_volume_macos_cant_open("ql-phone-limit", "photo.txt", &[7u8; 500]);
    let extract = tempfile::tempdir().expect("extract dir");
    let copies = SharedCopies::leaked();
    preview_then_leave(&path, "ql-phone-limit", extract.path(), 1_000, copies);

    let tickets = PullTickets::new();
    let got = resolve_preview_target_in(&path, "ql-phone-limit", extract.path(), 100, &tickets.begin(), copies);

    assert!(
        matches!(
            got,
            PreviewTarget::Refused(QuickLookOutcome::TooLarge { size: 500, limit: 100 })
        ),
        "got {got:?}"
    );
}

#[test]
fn going_back_to_a_file_on_a_phone_reuses_its_copy_and_a_changed_one_is_pulled_again() {
    use crate::file_system::volume::manager::get_volume_manager;
    use cmdr_fs::app_path::AppPath;

    let path = a_file_on_a_volume_macos_cant_open("ql-phone-reuse", "photo.txt", b"hello");
    let extract = tempfile::tempdir().expect("extract dir");
    let copies = SharedCopies::leaked();

    let first = preview_then_leave(&path, "ql-phone-reuse", extract.path(), 1_000, copies);
    let again = preview_then_leave(&path, "ql-phone-reuse", extract.path(), 1_000, copies);
    assert_eq!(first, again, "the same copy, no second pull");

    let volume = get_volume_manager().get("ql-phone-reuse").expect("registered");
    let wire = path.wire().into_owned();
    let at = AppPath::from_normalized(&wire).expect("a canonical app path");
    tauri::async_runtime::block_on(volume.delete(at)).expect("remove the old one");
    tauri::async_runtime::block_on(volume.create_file(at, b"a longer photo")).expect("write a new one");
    let changed = preview_then_leave(&path, "ql-phone-reuse", extract.path(), 1_000, copies);

    assert_ne!(first, changed, "a fresh copy");
    assert_eq!(std::fs::read(&changed).expect("on disk"), b"a longer photo");
}

#[test]
fn a_request_a_newer_one_took_over_answers_superseded_even_with_a_kept_copy() {
    let path = a_file_on_a_volume_macos_cant_open("ql-phone-kept-stale", "a.txt", b"a");
    let extract = tempfile::tempdir().expect("extract dir");
    let copies = SharedCopies::leaked();
    preview_then_leave(&path, "ql-phone-kept-stale", extract.path(), 1_000, copies);

    let tickets = PullTickets::new();
    let stale = tickets.begin();
    let _newer = tickets.begin();
    let got = resolve_preview_target_in(&path, "ql-phone-kept-stale", extract.path(), 1_000, &stale, copies);

    assert!(
        matches!(got, PreviewTarget::Refused(QuickLookOutcome::Superseded)),
        "got {got:?}"
    );
}

// Quick Look and F3 share the kept copies (`file_viewer/copy_cache.rs`). These go through the
// process-wide cache and the app's one viewer, so each pulls into the extract dir F3 uses.

#[test]
fn f3_opens_the_copy_quick_look_kept_without_pulling() {
    use crate::file_viewer::copy_cache::COPIES;
    let path = a_file_on_a_volume_macos_cant_open("ql-then-f3", "notes.txt", b"from the phone\n");
    let extract = crate::test_support::TestDir::new("ql_then_f3");
    crate::file_viewer::init_materialize_dir(extract.to_path_buf());
    let shown = preview_then_leave(&path, "ql-then-f3", &extract, 1_000, &COPIES);

    let opened = crate::file_viewer::app_viewer()
        .open_session(&path, "ql-then-f3")
        .expect("F3 opens");

    assert_eq!(opened.initial_lines.rows[0].text, "from the phone");
    assert_eq!(entries_in(&extract), 1, "F3 pulled nothing of its own");
    assert!(shown.exists());
    crate::file_viewer::app_viewer()
        .close_session(&opened.session_id)
        .expect("close");
    COPIES.run_out_the_clock();
    assert_eq!(entries_in(&extract), 0);
}

#[test]
fn quick_look_shows_the_copy_f3_kept_without_pulling() {
    use crate::file_viewer::copy_cache::COPIES;
    let path = a_file_on_a_volume_macos_cant_open("f3-then-ql", "notes.txt", b"from the phone\n");
    let extract = crate::test_support::TestDir::new("f3_then_ql");
    crate::file_viewer::init_materialize_dir(extract.to_path_buf());
    let opened = crate::file_viewer::app_viewer()
        .open_session(&path, "f3-then-ql")
        .expect("F3 opens");
    crate::file_viewer::app_viewer()
        .close_session(&opened.session_id)
        .expect("close");

    let shown = preview_then_leave(&path, "f3-then-ql", &extract, 1_000, &COPIES);

    assert_eq!(std::fs::read(&shown).expect("on disk"), b"from the phone\n");
    assert_eq!(entries_in(&extract), 1, "Quick Look pulled nothing of its own");
}

#[test]
fn quick_looks_lower_limit_still_refuses_a_file_f3_kept() {
    use crate::file_viewer::copy_cache::COPIES;
    let path = a_file_on_a_volume_macos_cant_open("f3-then-ql-limit", "big.txt", &[b'x'; 500]);
    let extract = crate::test_support::TestDir::new("f3_then_ql_limit");
    crate::file_viewer::init_materialize_dir(extract.to_path_buf());
    let opened = crate::file_viewer::app_viewer()
        .open_session(&path, "f3-then-ql-limit")
        .expect("F3 opens under its own cap");

    let tickets = PullTickets::new();
    let got = resolve_preview_target_in(&path, "f3-then-ql-limit", &extract, 100, &tickets.begin(), &COPIES);

    assert!(
        matches!(
            got,
            PreviewTarget::Refused(QuickLookOutcome::TooLarge { size: 500, limit: 100 })
        ),
        "got {got:?}"
    );
    crate::file_viewer::app_viewer()
        .close_session(&opened.session_id)
        .expect("close");
}

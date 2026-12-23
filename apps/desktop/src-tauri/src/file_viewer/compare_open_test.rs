//! A compare over two entries of one zip, end to end through the app's viewer: both sides
//! are pulled through the app's materializer, and closing the compare window frees both.

use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;

use super::app_viewer as viewer;
use super::compare::{
    CompareKind, CompareMode, CompareOpenWatch, CompareRequest, CompareSegmentKind, CompareSide, CompareView,
};
use super::materialize::init_materialize_dir;
use super::pending_open::PendingOpen;

/// Registers a real local "root" volume so the archive route finds a parent volume.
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
    let mut writer = zip::ZipWriter::new(std::fs::File::create(path).expect("creates the zip"));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, content) in entries {
        writer.start_file(*name, options).expect("starts an entry");
        writer.write_all(content).expect("writes an entry");
    }
    writer.finish().expect("finishes the zip");
}

fn temps_in(dir: &Path) -> usize {
    cmdr_fs::dir_read::read_dir(dir).map_or(0, |entries| entries.count())
}

#[test]
fn two_entries_of_one_zip_compare_and_closing_the_window_lets_go_of_both_temps() {
    ensure_root_volume();
    let extract = crate::test_support::TestDir::new("compare_zip_extract");
    init_materialize_dir(extract.to_path_buf());
    let src = crate::test_support::TestDir::new("compare_zip_src");
    let zip = src.join("bundle.zip");
    build_zip(
        &zip,
        &[("old.txt", b"one\ntwo\nthree\n"), ("new.txt", b"one\n2\nthree\n")],
    );

    let request = CompareRequest {
        window_label: "compare-zip-test".to_string(),
        left_path: cmdr_fs::testing::app_path_of_native(&zip.join("old.txt")),
        left_volume_id: "root".to_string(),
        right_path: cmdr_fs::testing::app_path_of_native(&zip.join("new.txt")),
        right_volume_id: "root".to_string(),
        mode: CompareMode::Auto,
        view: CompareView {
            ignore_whitespace: false,
            ignore_line_endings: false,
            show_all: false,
            expanded_folds: Vec::new(),
        },
    };
    let opened = viewer()
        .open_compare_for_window(&request, &PendingOpen::new(), &CompareOpenWatch::new())
        .expect("both entries open");
    assert_eq!(opened.kind, CompareKind::Text);
    // Each side shows its entry's name, not its temp's.
    assert_eq!(
        (opened.left.file_name.as_str(), opened.right.file_name.as_str()),
        ("old.txt", "new.txt")
    );
    assert_eq!(temps_in(&extract), 2, "each side holds its own temp");
    let rows = viewer()
        .compare_lines(&opened.session_id, CompareSide::Left, 0, 10)
        .expect("lines");
    assert_eq!(rows.rows[1].kind, CompareSegmentKind::Modified);

    // The titlebar close: the window's `Destroyed` handler frees it by label.
    viewer().close_session_for_window("compare-zip-test");
    assert_eq!(
        temps_in(&extract),
        2,
        "closing the window keeps both copies for a while"
    );
    super::copy_cache::COPIES.run_out_the_clock();
    assert_eq!(temps_in(&extract), 0, "both go once their two minutes run out");
}

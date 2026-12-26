//! A PDF inside a zip, which `inspect_file` reads through the app's archive route.

use std::sync::atomic::AtomicBool;

use cmdr_archive::test_fixtures::{build_zip, stored};
use cmdr_tools::testing::read::inspect::fixture::two_page_pdf;
use cmdr_tools::testing::read::inspect::{Content, FileRow, TextAsk, WindowOpts, inspect_path};

use crate::test_support::{TestDir, ensure_scratch_root_volume, native_app_path};

#[test]
fn a_pdf_inside_a_zip_reads_as_a_pdf() {
    // `root` over the scratch folder's own filesystem root: `/` is no root on Windows.
    ensure_scratch_root_volume();
    let dir = TestDir::new("inspect_pdf_in_zip");
    let zip = dir.join("bundle.zip");
    std::fs::write(&zip, build_zip(&[stored("docs/report.pdf", two_page_pdf())])).expect("a zip");
    // The app text an agent sends: the zip's app path, then the entry's names.
    let inner = format!("{}/docs/report.pdf", native_app_path(&zip).to_text());

    let row = inspect_path(&inner, &TextAsk::Window(WindowOpts::default()), &AtomicBool::new(false));
    let FileRow::Ok(file) = &row else {
        panic!("expected an ok row, got {row:?}")
    };
    let Content::Pdf(pdf) = &file.content else {
        panic!("expected a pdf row, got {row:?}")
    };
    assert_eq!(pdf.page_count, Some(2));
    assert_eq!(pdf.title.as_deref(), Some("Quarterly report"));
    let pages = pdf.pages.as_ref().expect("a window read carries its pages");
    assert!(pages.pages[0].text.contains("Hello from page one"));
}

//! Test bundles built with `codesign` at test time. Nothing a test can build satisfies the release
//! requirement's team pin, so these prove the refusals, and the validity half against
//! [`fixture_requirement`].

use std::ffi::OsStr;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use lzma_rust2::{XzOptions, XzWriter};

pub const FIXTURE_ID: &str = "com.example.cmdr-updater-fixture";

/// A minimal `.app` at `app` with an executable, a resource, and an `Info.plist` naming
/// `version`, unsigned.
pub fn unsigned_bundle_at(app: &Path, version: &str) -> PathBuf {
    let contents = app.join("Contents");
    fs::create_dir_all(contents.join("MacOS")).expect("test fixture: create MacOS/");
    fs::create_dir_all(contents.join("Resources")).expect("test fixture: create Resources/");
    // Any Mach-O will do, stripped of the Apple signature it ships with.
    let exe = contents.join("MacOS/Fixture");
    fs::copy("/usr/bin/true", &exe).expect("test fixture: copy a Mach-O");
    run_codesign(&[OsStr::new("--remove-signature"), exe.as_os_str()]);
    fs::write(contents.join("Resources/data.txt"), "sealed\n").expect("test fixture: write a resource");
    let mut info = plist::Dictionary::new();
    info.insert("CFBundleIdentifier".into(), FIXTURE_ID.into());
    info.insert("CFBundleExecutable".into(), "Fixture".into());
    info.insert("CFBundleShortVersionString".into(), version.into());
    plist::Value::Dictionary(info)
        .to_file_xml(contents.join("Info.plist"))
        .expect("test fixture: write Info.plist");
    app.to_path_buf()
}

/// The same bundle, ad-hoc signed: what someone holding only the updater key can produce.
pub fn ad_hoc_signed_bundle_at(app: &Path, version: &str) -> PathBuf {
    unsigned_bundle_at(app, version);
    run_codesign(&[
        OsStr::new("--force"),
        OsStr::new("--sign"),
        OsStr::new("-"),
        OsStr::new("--identifier"),
        OsStr::new(FIXTURE_ID),
        app.as_os_str(),
    ]);
    app.to_path_buf()
}

pub fn unsigned_fixture(dir: &Path) -> PathBuf {
    unsigned_bundle_at(&dir.join("Fixture.app"), "1.0.0")
}

pub fn ad_hoc_signed_fixture(dir: &Path) -> PathBuf {
    ad_hoc_signed_bundle_at(&dir.join("Fixture.app"), "1.0.0")
}

/// A requirement the ad-hoc fixture satisfies, so the tamper tests isolate signature validity
/// from the team pin.
pub fn fixture_requirement() -> String {
    format!("identifier \"{FIXTURE_ID}\"")
}

/// Packs `root`'s children into a `.tar.gz` at `archive`, the way the bundler does (`Cmdr.app/` at
/// the top).
pub fn tar_gz(root: &Path, archive: &Path) {
    let mut gz = flate2::write::GzEncoder::new(
        fs::File::create(archive).expect("test fixture: create the archive"),
        flate2::Compression::default(),
    );
    gz.write_all(&tar_of(root)).expect("test fixture: compress the tar");
    gz.finish().expect("test fixture: finish the gzip");
}

/// The same tar as [`tar_gz`], as the release pipeline repacks it (`scripts/macos-repack.sh`).
pub fn tar_xz(root: &Path, archive: &Path) {
    fs::write(archive, xz(&tar_of(root), XzOptions::with_preset(6))).expect("test fixture: write the archive");
}

/// `bytes` as one xz stream.
pub fn xz(bytes: &[u8], options: XzOptions) -> Vec<u8> {
    let mut writer = XzWriter::new(Vec::new(), options).expect("test fixture: start the xz stream");
    writer.write_all(bytes).expect("test fixture: compress");
    writer.finish().expect("test fixture: finish the xz stream")
}

/// The tar of `root`'s children.
#[allow(
    clippy::disallowed_methods,
    reason = "a test fixture listing the scratch folder it just built; this crate links no `cmdr-fs` to read through"
)]
pub fn tar_of(root: &Path) -> Vec<u8> {
    let mut builder = tar::Builder::new(Vec::new());
    for entry in fs::read_dir(root).expect("test fixture: list the archive root") {
        let entry = entry.expect("test fixture: read an archive root entry");
        builder
            .append_dir_all(entry.file_name(), entry.path())
            .expect("test fixture: pack a dir");
    }
    builder.into_inner().expect("test fixture: finish the tar")
}

fn run_codesign(args: &[&OsStr]) {
    let output = Command::new("codesign")
        .args(args)
        .output()
        .expect("test fixture: run codesign");
    assert!(
        output.status.success(),
        "codesign: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

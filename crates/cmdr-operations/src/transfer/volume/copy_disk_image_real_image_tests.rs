//! Copies out of images `hdiutil` made a moment ago, in every way it packs one: a small
//! signed app comes out whole, and macOS still accepts its signature. And copies out of discs,
//! and of installer packages.
//!
//! `#[ignore]`d: `hdiutil` attaches an image of its own while it makes one. Run by
//! `pnpm check disk-images`, serialized in the `disk-image` nextest group and machine-wide by
//! the harness's session lock.

use std::collections::BTreeMap;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::process::Command;

use cmdr_fs::testing::disk_images::{CreateFs, DiskImageSession, PackedAs};
use cmdr_local::LocalPosixVolume;

use super::*;

const INFO_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>NAME</string>
<key>CFBundleIdentifier</key><string>com.example.NAME</string>
<key>CFBundlePackageType</key><string>KIND</string>
</dict></plist>"#;

fn plist(name: &str, kind: &str) -> String {
    INFO_PLIST.replace("NAME", name).replace("KIND", kind)
}

fn codesign(args: &[&str], app: &Path) {
    let output = Command::new("/usr/bin/codesign")
        .args(args)
        .arg(app)
        .output()
        .expect("codesign runs");
    assert!(
        output.status.success(),
        "codesign {args:?} on {}: {}",
        app.display(),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Bytes that pack partly: runs of zeros, text, and noise, past one block of every packing.
fn mixed_bytes() -> Vec<u8> {
    let mut noise = 0x2545_f491_4f6c_dd1d_u64;
    (0..5 * 1024 * 1024_u32)
        .map(|at| match (at >> 16) % 3 {
            0 => 0,
            1 => b"disk image "[at as usize % 11],
            _ => {
                noise ^= noise << 13;
                noise ^= noise >> 7;
                noise ^= noise << 17;
                noise as u8
            }
        })
        .collect()
}

/// `Tiny.app`, signed, with a framework full of links as real ones have, and beside it a file
/// with an attribute.
fn folder_with_an_app(dir: &TestDir) -> PathBuf {
    let folder = dir.join("contents");
    let app = folder.join("Tiny.app/Contents");
    let framework = app.join("Frameworks/Part.framework");
    let version = framework.join("Versions/A");
    for made in [&app.join("MacOS"), &app.join("Resources"), &version.join("Resources")] {
        std::fs::create_dir_all(made).expect("a folder");
    }
    std::fs::write(app.join("Info.plist"), plist("Tiny", "APPL")).expect("a plist");
    std::fs::write(app.join("Resources/data.bin"), mixed_bytes()).expect("a resource");
    std::fs::write(app.join("Resources/empty"), b"").expect("an empty resource");
    std::fs::write(version.join("Resources/Info.plist"), plist("Part", "FMWK")).expect("a plist");
    for binary in [app.join("MacOS/Tiny"), version.join("Part")] {
        // The bytes alone: a copy would bring the system file's flags along.
        std::fs::write(&binary, std::fs::read("/usr/bin/true").expect("reads")).expect("a binary");
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    symlink("A", framework.join("Versions/Current")).expect("a link");
    symlink("Versions/Current/Part", framework.join("Part")).expect("a link");
    symlink("Versions/Current/Resources", framework.join("Resources")).expect("a link");
    let app = folder.join("Tiny.app");
    codesign(&["--force", "--deep", "--sign", "-"], &app);
    codesign(&["--verify", "--deep", "--strict"], &app);

    let note = folder.join("Read me.txt");
    std::fs::write(&note, b"hello").expect("a file");
    std::fs::set_permissions(&note, std::fs::Permissions::from_mode(0o640)).expect("chmod");
    xattr::set(&note, "com.example.note", b"kept").expect("an attribute");
    folder
}

#[derive(Debug, PartialEq, Eq)]
enum Item {
    Folder,
    Link(PathBuf),
    File {
        bytes: Vec<u8>,
        mode: u32,
        note: Option<Vec<u8>>,
    },
}

/// Everything under `root`, by its path there.
fn everything_in(root: &Path) -> BTreeMap<PathBuf, Item> {
    let mut found = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in std::fs::read_dir(&folder).expect("lists") {
            let path = entry.expect("an entry").path();
            let metadata = std::fs::symlink_metadata(&path).expect("a stat");
            let item = if metadata.is_symlink() {
                Item::Link(std::fs::read_link(&path).expect("a target"))
            } else if metadata.is_dir() {
                pending.push(path.clone());
                Item::Folder
            } else {
                Item::File {
                    bytes: std::fs::read(&path).expect("reads"),
                    mode: metadata.permissions().mode() & 0o7777,
                    note: xattr::get(&path, "com.example.note").expect("reads"),
                }
            };
            found.insert(path.strip_prefix(root).expect("under it").to_path_buf(), item);
        }
    }
    found
}

/// Which items differ, by name: the bytes would bury them.
fn differing(want: &BTreeMap<PathBuf, Item>, got: &BTreeMap<PathBuf, Item>) -> Vec<PathBuf> {
    let paths = want.keys().chain(got.keys());
    let mut paths: Vec<_> = paths
        .filter(|path| want.get(*path) != got.get(*path))
        .cloned()
        .collect();
    paths.dedup();
    paths
}

async fn an_app_comes_out_whole(fs: CreateFs) {
    let session = DiskImageSession::acquire();
    let engine = TestOperations::new();
    let dir = TestDir::new("real-dmg");
    let folder = folder_with_an_app(&dir);
    let want = everything_in(&folder);
    for packed in [
        PackedAs::Zlib,
        PackedAs::Bzip2,
        PackedAs::Lzfse,
        PackedAs::Lzma,
        PackedAs::ReadOnly,
        PackedAs::ReadWrite,
    ] {
        let image = dir.join(format!("{packed:?}.dmg"));
        session
            .pack_folder(&folder, &image, fs, packed)
            .expect("hdiutil makes it");
        let parent = InMemoryVolume::new("Parent").with_local_fs_access();
        let source = opened(Arc::new(parent), &crate::testing::app_path_of(&image));
        let out = TestDir::new("real-dmg-out");
        let dest: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
            "Dest",
            out.to_str().expect("a text path"),
            crate::host::testing::pane_order_host(),
        ));
        let events = Arc::new(CollectorEventSink::new());
        copy(
            &events,
            &make_state(&engine),
            &source,
            &["Tiny.app", "Read me.txt"],
            dest,
        )
        .await
        .unwrap_or_else(|failure| panic!("{fs:?} {packed:?}: {:?}", failure.error));
        let got = everything_in(&out);
        assert_eq!(differing(&want, &got), Vec::<PathBuf>::new(), "{fs:?} {packed:?}");
        codesign(&["--verify", "--deep", "--strict"], &out.join("Tiny.app"));
        assert_eq!(
            unchecked(&events),
            packed == PackedAs::ReadWrite,
            "{packed:?}: only an image without checksums goes unchecked"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "makes real disk images"]
async fn a_signed_app_comes_out_whole_of_every_hfs_image() {
    an_app_comes_out_whole(CreateFs::HfsPlus).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "makes real disk images"]
async fn a_signed_app_comes_out_whole_of_every_apfs_image() {
    an_app_comes_out_whole(CreateFs::Apfs).await;
}

/// Each says what it is, so the person hears more than "damaged".
#[tokio::test]
#[ignore = "makes real disk images"]
async fn an_encrypted_and_a_sparse_image_say_what_they_are() {
    let session = DiskImageSession::acquire();
    let dir = TestDir::new("real-dmg-refused");
    let folder = dir.join("contents");
    std::fs::create_dir(&folder).expect("a folder");
    std::fs::write(folder.join("a.txt"), b"a").expect("a file");
    for (packed, made, want) in [
        (PackedAs::Encrypted, "locked.dmg", DiskImageFault::Encrypted),
        (PackedAs::Sparse, "sparse.dmg.sparseimage", DiskImageFault::Unsupported),
    ] {
        let asked = dir.join(made.trim_end_matches(".sparseimage"));
        session
            .pack_folder(&folder, &asked, CreateFs::HfsPlus, packed)
            .expect("hdiutil makes it");
        let parent = InMemoryVolume::new("Parent").with_local_fs_access();
        let source = opened(Arc::new(parent), &crate::testing::app_path_of(&dir.join(made)));
        let answer = source.list_directory(source.root(), None).await;
        assert!(
            matches!(&answer, Err(VolumeError::DiskImage { fault, .. }) if *fault == want),
            "{packed:?}: {answer:?}"
        );
    }
}

/// Discs, in each of the ways `hdiutil` makes one. It attaches nothing for that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "makes real disk images"]
async fn everything_comes_out_of_every_disc() {
    let _session = DiskImageSession::acquire();
    let engine = TestOperations::new();
    let dir = TestDir::new("real-iso");
    let folder = dir.join("contents");
    let deep = folder.join("Things/deeper");
    std::fs::create_dir_all(&deep).expect("a folder");
    std::fs::write(folder.join("a rather long file name, with an é.txt"), b"hello").expect("a file");
    std::fs::write(deep.join("empty"), b"").expect("a file");
    std::fs::write(deep.join("data.bin"), mixed_bytes()).expect("a file");
    let contents = |root: &Path| -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        let bytes = |item| match item {
            Item::File { bytes, .. } => Some(bytes),
            Item::Folder | Item::Link(_) => None,
        };
        everything_in(root)
            .into_iter()
            .map(|(path, item)| (path, bytes(item)))
            .collect()
    };
    for kinds in [&["-iso", "-joliet"][..], &["-udf"], &["-iso", "-joliet", "-udf"]] {
        let image = dir.join(format!("disc{}.iso", kinds.concat()));
        let made = Command::new("/usr/bin/hdiutil")
            .args(["makehybrid", "-quiet", "-o"])
            .arg(&image)
            .args(kinds)
            .arg(&folder)
            .status()
            .expect("hdiutil runs");
        assert!(made.success(), "{kinds:?}");
        let parent = InMemoryVolume::new("Parent").with_local_fs_access();
        let source = opened(Arc::new(parent), &crate::testing::app_path_of(&image));
        let out = TestDir::new("real-iso-out");
        let dest: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
            "Dest",
            out.to_str().expect("a text path"),
            crate::host::testing::pane_order_host(),
        ));
        let events = Arc::new(CollectorEventSink::new());
        let names = ["Things", "a rather long file name, with an é.txt"];
        copy(&events, &make_state(&engine), &source, &names, dest)
            .await
            .unwrap_or_else(|failure| panic!("{kinds:?}: {:?}", failure.error));
        assert!(contents(&folder) == contents(&out), "{kinds:?}");
    }
}

/// The same app out of a package, in each of the ways `pkgbuild` packs one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "makes real installer packages"]
async fn a_signed_app_comes_out_whole_of_every_package() {
    let _session = DiskImageSession::acquire();
    let engine = TestOperations::new();
    let dir = TestDir::new("real-pkg");
    let folder = folder_with_an_app(&dir);
    let want = everything_in(&folder);
    for (payload, options) in [
        ("Payload", &["--compression", "legacy"][..]),
        ("Payload", &["--compression", "latest", "--min-os-version", "12.0"]),
        (
            "LargeSegmentedPayload",
            &["--large-payload", "--min-os-version", "12.0"],
        ),
    ] {
        let package = dir.join(format!("made{}.pkg", options.concat()));
        let made = Command::new("/usr/bin/pkgbuild")
            .args([
                "--quiet",
                "--identifier",
                "com.example.tiny",
                "--version",
                "1",
                "--root",
            ])
            .arg(&folder)
            .args(options)
            .arg(&package)
            .status()
            .expect("pkgbuild runs");
        assert!(made.success(), "{options:?}");
        let parent = InMemoryVolume::new("Parent").with_local_fs_access();
        let source = opened(Arc::new(parent), &crate::testing::app_path_of(&package));
        let out = TestDir::new("real-pkg-out");
        let dest: Arc<dyn Volume> = Arc::new(LocalPosixVolume::local_folder(
            "Dest",
            out.to_str().expect("a text path"),
            crate::host::testing::pane_order_host(),
        ));
        let events = Arc::new(CollectorEventSink::new());
        copy(&events, &make_state(&engine), &source, &[payload], dest)
            .await
            .unwrap_or_else(|failure| panic!("{options:?}: {:?}", failure.error));
        let landed = out.join(payload);
        assert_eq!(
            differing(&want, &everything_in(&landed)),
            Vec::<PathBuf>::new(),
            "{options:?}"
        );
        codesign(&["--verify", "--deep", "--strict"], &landed.join("Tiny.app"));
        assert!(
            !unchecked(&events),
            "{options:?}: a package's sums were compared as it opened"
        );
    }
}

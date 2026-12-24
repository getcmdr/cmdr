//! Whether one volume serves a whole selection, over the app's real routes: the batch check (the
//! folder's half of the question asked once per folder) held equal to its plain reading, every
//! path asked by itself. The engine's half, on fakes:
//! `crates/cmdr-operations/src/routing/source_routes_tests.rs`.
//!
//! ❗ A wrong "one volume" would read every other item through the wrong one.

use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathFlavor, reading_as};
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operations::Operations;
use cmdr_operations::testing::{possibly_routed, source_on_another_volume, source_on_another_volume_by_name};
use proptest::prelude::*;

use crate::file_system::git::wiring::set_virtual_portal_enabled;
use crate::file_system::volume::manager::{app_path_routes_over_its_parent, get_volume_manager};

/// A path as a row spells it, in any host's grammar, canonical or not.
fn row(text: &str) -> AppPathBuf {
    AppPath::from_listed_row(text)
        .unwrap_or_else(|why| panic!("{text:?} is no row: {why}"))
        .into_owned()
}

fn rows<S: AsRef<str>>(texts: &[S]) -> Vec<AppPathBuf> {
    texts.iter().map(|text| row(text.as_ref())).collect()
}

/// The batch's answer, after checking that the plain reading gives the same one, path by path too.
async fn odd_one<S: AsRef<str>>(engine: &Operations, volume_id: &str, texts: &[S]) -> Option<String> {
    let paths = rows(texts);
    let each: Vec<bool> = paths.iter().map(|path| app_path_routes_over_its_parent(path)).collect();
    assert_eq!(possibly_routed(engine, &paths), each, "{paths:?}");
    let answer = source_on_another_volume(engine, volume_id, &paths).await;
    let plain = source_on_another_volume_by_name(engine, volume_id, &paths).await;
    let text = |path: Option<AppPathBuf>| path.map(|path| path.wire().into_owned());
    assert_eq!(text(answer.clone()), text(plain), "{paths:?}");
    text(answer)
}

fn zip_bytes() -> Vec<u8> {
    use std::io::Write;
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for name in ["x.txt", "y.txt"] {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .expect("start");
        writer.write_all(b"x").expect("write");
    }
    writer.finish().expect("finish").into_inner()
}

/// A drive in the app's registry holding `/share/mods.zip` and `/share/other.zip`, the same zip in
/// an accented folder (one composed character), and a restic repo at `/share/repo`.
async fn drive(tag: &str) -> String {
    let drive = InMemoryVolume::new("Share");
    let at = |text: &str| AppPathBuf::parse(text, PathFlavor::Posix).expect("a fixture path");
    for zip in ["/share/mods.zip", "/share/other.zip", "/share/caf\u{e9}/mods.zip"] {
        drive.create_file(&at(zip), &zip_bytes()).await.expect("a zip");
    }
    drive
        .create_file(&at("/share/repo/config"), b"encrypted")
        .await
        .expect("config");
    for dir in ["data", "index", "keys", "snapshots"] {
        let dir = at(&format!("/share/repo/{dir}"));
        drive.create_directory(&dir).await.expect("a repo folder");
    }
    let id = cmdr_fs::testing::unique_test_id(tag);
    get_volume_manager().register(
        &cmdr_fs::testing::test_volume_id(&id),
        Arc::new(drive) as Arc<dyn Volume>,
    );
    id
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_path_is_found_wherever_it_stands() {
    let engine = super::test_engine();
    let id = drive("source-routes-position").await;
    let plain: Vec<String> = (0..40).map(|n| format!("/share/file-{n}.txt")).collect();
    assert_eq!(odd_one(&engine, &id, &plain).await, None);

    for odd in [
        "/share/mods.zip/x.txt",
        "/share/repo/Browse snapshots",
        "/share/repo/Browse snapshots/latest",
    ] {
        for at in [1, 20, 40] {
            let mut texts = plain.clone();
            texts.insert(at, odd.to_string());
            assert_eq!(
                odd_one(&engine, &id, &texts).await.as_deref(),
                Some(odd),
                "{odd} at {at}"
            );
        }
        // Leading, it decides the volume, and the first plain file is the odd one.
        let mut texts = plain.clone();
        texts.insert(0, odd.to_string());
        assert_eq!(
            odd_one(&engine, &id, &texts).await.as_deref(),
            Some("/share/file-0.txt")
        );
    }
}

/// One folder holds both a repo's real files and its virtual row: the folder can't answer alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn siblings_of_one_folder_can_sit_on_two_volumes() {
    let engine = super::test_engine();
    let id = drive("source-routes-siblings").await;
    let row = "/share/repo/Browse snapshots";
    let texts = ["/share/repo/config", "/share/repo/data", row, "/share/repo/keys"];
    assert_eq!(odd_one(&engine, &id, &texts).await.as_deref(), Some(row));

    let one_archive = ["/share/mods.zip/x.txt", "/share/mods.zip/y.txt"];
    assert_eq!(odd_one(&engine, &id, &one_archive).await, None);
    let two_archives = ["/share/mods.zip/x.txt", "/share/other.zip/x.txt"];
    assert_eq!(
        odd_one(&engine, &id, &two_archives).await.as_deref(),
        Some(two_archives[1])
    );
    // The zip file itself is a plain file on its drive.
    assert_eq!(odd_one(&engine, &id, &["/share/a.txt", "/share/mods.zip"]).await, None);
}

/// A name routes by its exact spelling where the route's own lookup does, whatever it looks like.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_name_differing_in_capitals_or_accent_form_answers_as_before() {
    let engine = super::test_engine();
    let id = drive("source-routes-look-alike").await;
    let composed = "/share/caf\u{e9}/mods.zip/x.txt";
    assert_eq!(
        odd_one(&engine, &id, &["/share/a", composed]).await.as_deref(),
        Some(composed)
    );
    // Another folder on this drive, which tells the two forms apart, so no archive is there.
    let decomposed = "/share/cafe\u{301}/mods.zip/x.txt";
    assert_eq!(odd_one(&engine, &id, &["/share/a", decomposed]).await, None);
    assert_eq!(
        odd_one(&engine, &id, &[composed, decomposed]).await.as_deref(),
        Some(decomposed)
    );
    // `.ZIP` names an archive too, but none has that name here.
    assert_eq!(
        odd_one(&engine, &id, &["/share/a", "/share/MODS.ZIP/x.txt"]).await,
        None
    );
    assert_eq!(
        odd_one(&engine, &id, &["/share/repo/config", "/share/repo/browse snapshots"]).await,
        None
    );
}

/// This check tells routes apart, not disks: a volume mounted inside the folder is still read
/// through the volume the caller named, and so is a look-alike of its mount point.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mount_point_inside_the_folder_answers_as_before() {
    let engine = super::test_engine();
    let id = drive("source-routes-mount").await;
    let mounted = cmdr_fs::testing::unique_test_id("source-routes-mounted");
    get_volume_manager().register(
        &cmdr_fs::testing::test_volume_id(&mounted),
        Arc::new(InMemoryVolume::new("Mounted").with_root("/share/mnt")),
    );
    let texts = ["/share/a", "/share/mnt", "/share/mnt/b", "/share/MNT/b", "/share/c"];
    assert_eq!(odd_one(&engine, &id, &texts).await, None);
    let odd = "/share/mods.zip/x.txt";
    assert_eq!(
        odd_one(&engine, &id, &["/share/mnt/b", odd]).await.as_deref(),
        Some(odd)
    );
}

#[cfg(unix)] // Makes a symlink.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_reached_through_a_link_is_found() {
    let engine = super::test_engine();
    let dir = cmdr_fs::testing::TestDir::new("source_routes_link");
    std::fs::create_dir(dir.join("real")).expect("a folder");
    std::fs::write(dir.join("real/mods.zip"), zip_bytes()).expect("a zip");
    std::os::unix::fs::symlink(dir.join("real"), dir.join("link")).expect("a link");
    let id = cmdr_fs::testing::unique_test_id("source-routes-link");
    get_volume_manager().register(
        &cmdr_fs::testing::test_volume_id(&id),
        Arc::new(cmdr_local::LocalVolume::local_folder(
            "Disk",
            &*dir,
            crate::volume_host::host(),
        )),
    );
    let at = |rel: &str| {
        cmdr_operations::testing::app_path_of(&dir.join(rel))
            .wire()
            .into_owned()
    };

    let through = at("link/mods.zip/x.txt");
    assert_eq!(
        odd_one(&engine, &id, &[at("a"), at("link"), through.clone()]).await,
        Some(through.clone())
    );
    assert_eq!(odd_one(&engine, &id, &[at("a"), at("link/b")]).await, None);
    odd_one(&engine, &id, &[at("real/mods.zip/x.txt"), through]).await;
}

/// A mapped or `subst` letter and a share are other roots of plain paths, in either host's reading.
#[test]
fn windows_roots_answer_as_before() {
    let engine = super::test_engine();
    let texts = [
        ("C:/x/a.txt", false),
        ("Z:/x/a.txt", false),
        ("Z:/a.txt", false),
        ("Z:/a.zip/b.txt", true),
        ("Z:/a.zip", false),
        ("//testnas.local/share/a.txt", false),
        ("//testnas.local/share/Browse snapshots", true),
        ("//testnas.local/share/r/.git/branches", true),
        ("//testnas.local/share/r/.git/config", false),
        ("Z:/r/.git/tags/v1", true),
    ];
    let paths = rows(&texts.map(|(text, _)| text));
    let expected = texts.map(|(_, routed)| routed);
    set_virtual_portal_enabled(true);
    for host in [PathFlavor::Windows, PathFlavor::Posix] {
        reading_as(host, || {
            assert_eq!(possibly_routed(&engine, &paths), expected, "{host:?}")
        });
    }
}

const ROOTS: [&str; 10] = [
    "/",
    "/",
    "/",
    "C:/",
    "c:/",
    "//nas/share/",
    "sftp://nas/",
    "sftp://box.zip/",
    "//",
    "",
];
const NAMES: [&str; 22] = [
    "a",
    "a",
    "b.txt",
    "m.zip",
    "M.ZIP",
    "m.tar.gz",
    "s.exe",
    ".zip",
    ".git",
    ".git",
    "branches",
    "tags",
    "config",
    "Browse snapshots",
    "browse snapshots",
    "\u{e9}",
    "e\u{301}",
    ".",
    "",
    r"x\y",
    "\u{0}12",
    "\u{10FEE9}.zip",
];

/// A folder of a few names and one name in it, so a list has many runs in one folder.
fn list() -> impl Strategy<Value = Vec<String>> {
    let names = || prop::sample::select(NAMES.to_vec());
    let folder = (
        prop::sample::select(ROOTS.to_vec()),
        prop::collection::vec(names(), 0..4),
    );
    let run = (folder, prop::collection::vec(names(), 1..5));
    prop::collection::vec(run, 1..5).prop_map(|runs| {
        let mut texts = Vec::new();
        for ((root, folder), names) in runs {
            for name in names {
                let below: Vec<&str> = folder.iter().copied().chain([name]).collect();
                texts.push(format!("{root}{}", below.join("/")));
            }
        }
        texts.retain(|text| !text.is_empty());
        texts
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2_000))]

    /// Every path, in its place in a list, gets the answer it gets by itself.
    #[test]
    fn a_list_answers_as_each_path_by_itself(texts in list(), portal in any::<bool>()) {
        let engine = super::test_engine();
        let paths = rows(&texts);
        set_virtual_portal_enabled(portal);
        for host in [PathFlavor::Posix, PathFlavor::Windows] {
            let (batch, each) = reading_as(host, || {
                let each: Vec<bool> = paths.iter().map(|path| app_path_routes_over_its_parent(path)).collect();
                (possibly_routed(&engine, &paths), each)
            });
            prop_assert_eq!(batch, each, "{:?} as {:?}", &texts, host);
        }
    }
}

/// The check over a huge selection, beside its plain reading. By hand, in a release build:
/// `cargo test --release -p cmdr --lib source_routes_tests::bench -- --ignored --nocapture`
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "a by-hand measurement: `docs/notes/move-start-200k-2026-12-13.md`"]
#[expect(
    clippy::print_stderr,
    reason = "a by-hand harness: its numbers are what it's run for"
)]
async fn bench() {
    let engine = super::test_engine();
    let id = drive("source-routes-bench").await;
    for folders in [1, 100] {
        for count in [1_000, 15_000, 200_000] {
            let paths: Vec<AppPathBuf> = (0..count)
                .map(|n| {
                    row(&format!(
                        "/Users/test_user_1/cmdr-bench/source-{}/file-{n:06}.txt",
                        n % folders
                    ))
                })
                .collect();
            let (mut plain, mut batch) = (Vec::new(), Vec::new());
            for _ in 0..9 {
                let started = std::time::Instant::now();
                assert!(source_on_another_volume_by_name(&engine, &id, &paths).await.is_none());
                plain.push(started.elapsed().as_secs_f64() * 1e3);
                let started = std::time::Instant::now();
                assert!(source_on_another_volume(&engine, &id, &paths).await.is_none());
                batch.push(started.elapsed().as_secs_f64() * 1e3);
            }
            let median = |mut runs: Vec<f64>| {
                runs.sort_by(f64::total_cmp);
                runs[runs.len() / 2]
            };
            eprintln!(
                "{count} paths in {folders} folders: {:.2} ms by name, {:.2} ms now",
                median(plain),
                median(batch)
            );
        }
    }
}

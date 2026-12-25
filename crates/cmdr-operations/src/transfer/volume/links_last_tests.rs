//! Links out of an archive land as links, exactly as stored, in every format that has
//! them and by every route (`links_last.rs`), and what a person sees of one that can't.
//! The hostile half is `links_last_attack_tests.rs`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use cmdr_archive::test_fixtures::{LinkItem, LinksFormat, links_archive};
use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPath;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::types::SkipReason;

use super::super::links_last_test_support::{Scene, tree};
use crate::types::{ConflictResolution, SourceItemOutcome};

/// The date the builders give every entry.
const ARCHIVED: Duration = Duration::from_secs(1_704_164_640);

/// An app as a Mac packs one: links to a folder, to a file through that link, up and out,
/// and to nowhere.
const FRAMEWORK: &[LinkItem<'_>] = &[
    LinkItem::Dir("App"),
    LinkItem::Link("App/Kit", b"Versions/Current/Kit"),
    LinkItem::Dir("App/Versions"),
    LinkItem::Link("App/Versions/Current", b"A"),
    LinkItem::Dir("App/Versions/A"),
    LinkItem::File("App/Versions/A/Kit", b"the code"),
    LinkItem::Link("App/Versions/A/up", b"../../../../elsewhere"),
    LinkItem::Link("App/nowhere", b"/no/such/place"),
];

fn framework_tree(under: &str) -> Vec<(String, Option<PathBuf>)> {
    let at = |path: &str, target: Option<&str>| (format!("{under}{path}"), target.map(Into::into));
    vec![
        at("App", None),
        at("App/Kit", Some("Versions/Current/Kit")),
        at("App/Versions", None),
        at("App/Versions/A", None),
        at("App/Versions/A/Kit", None),
        at("App/Versions/A/up", Some("../../../../elsewhere")),
        at("App/Versions/Current", Some("A")),
        at("App/nowhere", Some("/no/such/place")),
    ]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_comes_out_with_its_links_and_still_works() {
    for format in LinksFormat::ALL {
        let scene = Scene::new(format, FRAMEWORK);
        let ran = scene.copy(&["App"], scene.disk(), ConflictResolution::Stop).await;
        assert_eq!(ran.skipped(), (0, vec![]), "{format:?}");
        assert_eq!(tree(&scene.out("")), framework_tree(""), "{format:?}");
        // What the links are for: the file behind two of them.
        assert_eq!(
            std::fs::read(scene.out("App/Kit")).expect("through the links"),
            b"the code",
            "{format:?}"
        );
        assert_eq!(ran.landed_clean(), ["App"], "{format:?}: a move may drop it");
        let complete = ran.events().complete.lock_ignore_poison();
        assert_eq!(complete[0].files_processed, 5, "{format:?}: one file and four links");
    }
}

/// Making a link in a folder changes the folder's date, so it's set after.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_keeps_its_date_though_links_were_made_in_it() {
    for format in LinksFormat::ALL {
        // The zip and 7z builders date no folder.
        if matches!(format, LinksFormat::Zip | LinksFormat::SevenZ) {
            continue;
        }
        let scene = Scene::new(format, FRAMEWORK);
        let ran = scene.copy(&["App"], scene.disk(), ConflictResolution::Stop).await;
        assert_eq!(ran.skipped().0, 0, "{format:?}");
        for folder in ["App", "App/Versions", "App/Versions/A"] {
            let modified = std::fs::metadata(scene.out(folder)).expect("stat").modified();
            assert_eq!(modified.expect("a date"), UNIX_EPOCH + ARCHIVED, "{format:?} {folder}");
        }
    }
}

/// Every selection a person can make: the archive as a folder, a link alone, links beside
/// files, more of each than the concurrent driver starts at.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_picked_on_its_own_or_among_others_lands_as_itself() {
    let items = [
        LinkItem::Link("one", b"file"),
        LinkItem::File("file", b"contents"),
        LinkItem::Link("two", b"folder/inner"),
        LinkItem::Dir("folder"),
        LinkItem::Link("folder/inner", b"../file"),
    ];
    for format in LinksFormat::ALL {
        let scene = Scene::new(format, &items);
        let ran = scene.copy(&["one"], scene.disk(), ConflictResolution::Stop).await;
        assert_eq!(ran.skipped(), (0, vec![]), "{format:?}");
        assert_eq!(
            tree(&scene.out("")),
            [("one".into(), Some("file".into()))],
            "{format:?}"
        );
        assert_eq!(ran.landed_clean(), ["one"], "{format:?}");

        let scene = Scene::new(format, &items);
        let picked = ["one", "file", "two", "folder"];
        let ran = scene.copy(&picked, scene.disk(), ConflictResolution::Stop).await;
        assert_eq!(ran.skipped(), (0, vec![]), "{format:?}");
        let landed = [
            ("file".to_owned(), None),
            ("folder".into(), None),
            ("folder/inner".into(), Some(PathBuf::from("../file"))),
            ("one".into(), Some("file".into())),
            ("two".into(), Some("folder/inner".into())),
        ];
        assert_eq!(tree(&scene.out("")), landed, "{format:?}");
        let mut clean = ran.landed_clean();
        clean.sort();
        assert_eq!(clean, ["file", "folder", "one", "two"], "{format:?}");
        let outcomes = ran.events().source_items_done.lock_ignore_poison();
        assert!(
            outcomes.len() == 4 && outcomes.iter().all(|done| done.outcome == SourceItemOutcome::Done),
            "{format:?}: each source is told of once, as done: {outcomes:?}"
        );
    }
}

/// A share, a phone, a FAT stick: the link is left out, counted, and named by its reason,
/// with no stand-in file, and a move keeps the folder in the archive.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn where_a_link_cant_be_held_its_left_out_and_said_so() {
    for format in LinksFormat::ALL {
        for refuses_when_asked in [false, true] {
            let scene = Scene::new(format, FRAMEWORK);
            // Only a file system that was asked can be named as the reason.
            let why = match refuses_when_asked {
                true => SkipReason::LinkNotHeld,
                false => SkipReason::NoContent,
            };
            let dest = InMemoryVolume::new("no links").with_space_info(10_000_000, 10_000_000);
            let dest = Arc::new(if refuses_when_asked {
                dest.with_links_refused()
            } else {
                dest
            });
            let ran = scene
                .copy(&["App"], Arc::clone(&dest) as _, ConflictResolution::Stop)
                .await;
            assert_eq!(ran.skipped(), (4, vec![(why, 4)]), "{format:?}");
            assert!(ran.landed_clean().is_empty(), "{format:?}");
            assert!(dest.exists(app_path!("/App/Versions/A/Kit")).await, "{format:?}");
            for link in ["/App/Kit", "/App/nowhere", "/App/Versions/Current"] {
                let link = AppPath::from_normalized(link).expect("a path");
                assert!(!dest.exists(link).await, "{format:?} {link:?}");
            }
            // Alone, it's the whole source that landed nothing.
            let ran = scene
                .copy(&["App/Kit"], Arc::clone(&dest) as _, ConflictResolution::Stop)
                .await;
            assert_eq!(ran.skipped(), (1, vec![(why, 1)]), "{format:?}");
            let outcomes = ran.events().source_items_done.lock_ignore_poison();
            assert_eq!(outcomes.len(), 1, "{format:?}");
            assert_eq!(outcomes[0].outcome, SourceItemOutcome::Skipped, "{format:?}");
            assert_eq!(outcomes[0].skip_reason, Some(why), "{format:?}");
        }
    }
}

/// A target no link can hold is that same skip, and everything around it lands.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_with_an_unusable_target_is_left_out_alone() {
    let items = [
        LinkItem::Link("d/empty", b""),
        LinkItem::Link("d/nul", b"ok\0/evil"),
        LinkItem::Link("d/good", b"file"),
        LinkItem::File("d/file", b"contents"),
    ];
    // A tar's header field ends at its NUL, so there it's a target like any other.
    for format in [
        LinksFormat::Zip,
        LinksFormat::SevenZ,
        LinksFormat::Rar,
        LinksFormat::Lha,
    ] {
        let scene = Scene::new(format, &items);
        let ran = scene.copy(&["d"], scene.disk(), ConflictResolution::Stop).await;
        assert_eq!(ran.skipped(), (2, vec![(SkipReason::NoContent, 2)]), "{format:?}");
        assert_eq!(
            tree(&scene.out("d")),
            [("file".to_owned(), None), ("good".into(), Some("file".into()))],
            "{format:?}"
        );
        assert!(ran.landed_clean().is_empty(), "{format:?}: a move keeps the folder");
    }
}

/// The longest target Linux takes fits; one a disk can't hold is a skip, ❌ never the end
/// of the copy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_very_long_target_lands_or_is_left_out_and_never_stops_the_copy() {
    let longest = "n/".repeat(2047);
    let too_long = "n/".repeat(2048);
    let items = [
        LinkItem::Link("d/longest", longest.as_bytes()),
        LinkItem::Link("d/too-long", too_long.as_bytes()),
        LinkItem::File("d/file", b"contents"),
    ];
    for format in LinksFormat::ALL {
        // A level 0 LZH header has no room for either.
        if format == LinksFormat::Lha {
            continue;
        }
        let scene = Scene::new(format, &items);
        let ran = scene.copy(&["d"], scene.disk(), ConflictResolution::Stop).await;
        let (skipped, reasons) = ran.skipped();
        assert!((1..=2).contains(&skipped), "{format:?}: {skipped}");
        assert_eq!(reasons, [(SkipReason::NoContent, skipped)], "{format:?}");
        assert!(scene.out("d/file").exists(), "{format:?}");
        if skipped == 1 {
            let landed = std::fs::read_link(scene.out("d/longest")).expect("a link");
            assert_eq!(landed, Path::new(&longest), "{format:?}");
        }
    }
}

/// Something has the link's name: each answer a person can give for a file, given for a
/// link. What an earlier link there leads to is never touched.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_meeting_a_file_or_a_link_does_what_the_answer_says() {
    let items = [LinkItem::File("d/file", b"new"), LinkItem::Link("d/link", b"file")];
    for format in LinksFormat::ALL {
        for in_the_way in ["a file", "a link"] {
            for (policy, lands, skips) in [
                (ConflictResolution::Overwrite, "link", 0),
                (ConflictResolution::Rename, "link (1)", 0),
                (ConflictResolution::Skip, "none", 1),
                (ConflictResolution::Stop, "link", 0),
            ] {
                let scene = Scene::new(format, &items);
                std::fs::create_dir(scene.out("d")).expect("mkdir");
                let was = match in_the_way {
                    "a file" => {
                        std::fs::write(scene.out("d/link"), "mine").expect("write");
                        None
                    }
                    _ => {
                        let outside = scene.dir.join("outside/file");
                        cmdr_fs::testing::symlink(&outside, scene.out("d/link")).expect("link");
                        Some(outside)
                    }
                };
                let around = scene.around();
                let ran = scene.copy(&["d"], scene.disk(), policy).await;
                let what = format!("{format:?}, {in_the_way}, {policy:?}");
                assert_eq!(ran.skipped().0, skips, "{what}");
                let mut expected = vec![("file".to_owned(), None), ("link".to_owned(), was)];
                match lands {
                    "link" => expected[1].1 = Some("file".into()),
                    "none" => {}
                    renamed => expected.push((renamed.to_owned(), Some("file".into()))),
                }
                assert_eq!(tree(&scene.out("d")), expected, "{what}");
                assert_eq!(scene.around(), around, "{what}");
                let asked = ran.events().conflicts.lock_ignore_poison().len();
                assert_eq!(asked, usize::from(policy == ConflictResolution::Stop), "{what}");
            }
        }
    }
}

/// Extracting the same archive again over itself, "Overwrite all", ends where it began.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn extracting_twice_gives_the_same_tree() {
    for format in LinksFormat::ALL {
        let scene = Scene::new(format, FRAMEWORK);
        for _ in 0..2 {
            let ran = scene.copy(&["App"], scene.disk(), ConflictResolution::Overwrite).await;
            assert_eq!(ran.skipped(), (0, vec![]), "{format:?}");
            assert_eq!(tree(&scene.out("")), framework_tree(""), "{format:?}");
        }
    }
}

/// An album zipped while links stood in for files that had moved, taken out where those files are:
/// a link that would lead to itself there keeps the file (#2436), and any other link still
/// replaces. The question waits for the link's own turn, so it meets what the extract just wrote.
const ALBUM: &[LinkItem<'_>] = &[
    LinkItem::Dir("Album"),
    LinkItem::Link("Album/arrives.jpg", b"new.jpg"),
    LinkItem::Link("Album/elsewhere.jpg", b"../elsewhere.jpg"),
    LinkItem::Link("Album/full.jpg", b"HERE/Album/full.jpg"),
    LinkItem::File("Album/new.jpg", b"new"),
    LinkItem::Link("Album/nowhere.jpg", b"/no/such/place"),
    LinkItem::Link("Album/relative.jpg", b"../Album/relative.jpg"),
    LinkItem::Link("Album/through.jpg", b"HERE/shortcut"),
];
const KEPT: [&str; 3] = ["full.jpg", "relative.jpg", "through.jpg"];
const REPLACED: [&str; 3] = ["arrives.jpg", "elsewhere.jpg", "nowhere.jpg"];

/// The archive of [`ALBUM`], taken out into the folder that `HERE` stands for.
fn album_for(format: LinksFormat, here: &str) -> Vec<u8> {
    let targets: Vec<Vec<u8>> = ALBUM
        .iter()
        .map(|item| match item {
            LinkItem::Link(_, target) => String::from_utf8_lossy(target).replace("HERE", here).into_bytes(),
            _ => Vec::new(),
        })
        .collect();
    let items: Vec<LinkItem<'_>> = ALBUM
        .iter()
        .zip(&targets)
        .map(|(item, target)| match *item {
            LinkItem::Dir(path) => LinkItem::Dir(path),
            LinkItem::File(path, bytes) => LinkItem::File(path, bytes),
            LinkItem::Link(path, _) => LinkItem::Link(path, target),
        })
        .collect();
    links_archive(format, &items)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_would_lead_to_itself_where_it_lands_keeps_the_file() {
    for format in LinksFormat::ALL {
        let scene = Scene::new(format, &[]);
        let here = scene.dir.join("out").to_string_lossy().into_owned();
        std::fs::write(&scene.archive, album_for(format, &here)).expect("write the archive");
        std::fs::create_dir(scene.out("Album")).expect("a folder");
        std::fs::write(scene.out("elsewhere.jpg"), "elsewhere").expect("write");
        std::os::unix::fs::symlink(scene.out("Album/through.jpg"), scene.out("shortcut")).expect("a link");
        let at = |name: &str| scene.out("Album").join(name);
        for name in KEPT.iter().chain(&REPLACED) {
            std::fs::write(at(name), "the only copy").expect("write");
        }

        let ran = scene
            .copy(&["Album"], scene.disk(), ConflictResolution::Overwrite)
            .await;

        assert_eq!(
            ran.skipped(),
            (3, vec![(SkipReason::LinkToDestination, 3)]),
            "{format:?}"
        );
        assert!(
            ran.landed_clean().is_empty(),
            "{format:?}: a move keeps the album in the archive"
        );
        for name in KEPT {
            assert!(!at(name).is_symlink(), "{format:?}: {name}");
            assert_eq!(
                std::fs::read(at(name)).expect("read"),
                b"the only copy",
                "{format:?}: {name}"
            );
        }
        for name in REPLACED {
            assert!(at(name).is_symlink(), "{format:?}: {name}");
        }

        // The link picked by itself, which is a source of its own.
        let ran = scene
            .copy(&["Album/full.jpg"], scene.disk(), ConflictResolution::Overwrite)
            .await;
        assert_eq!(ran.skipped(), (0, vec![]), "{format:?}: nothing has its name there");
        std::fs::remove_file(scene.out("full.jpg")).expect("remove");
        std::fs::write(scene.out("full.jpg"), "the only copy").expect("write");
        let own = links_archive(format, &[LinkItem::Link("full.jpg", b"../out/full.jpg")]);
        std::fs::write(&scene.archive, own).expect("write the archive");
        let ran = scene
            .copy(&["full.jpg"], scene.disk(), ConflictResolution::Overwrite)
            .await;
        assert_eq!(
            ran.skipped(),
            (1, vec![(SkipReason::LinkToDestination, 1)]),
            "{format:?}"
        );
        assert_eq!(
            std::fs::read(scene.out("full.jpg")).expect("read"),
            b"the only copy",
            "{format:?}"
        );
    }
}

/// The same album onto a server that holds links, which only the server can look at.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_would_lead_to_itself_on_a_server_keeps_the_file() {
    let at = |path: &str| AppPath::from_normalized(path).expect("a canonical path").to_owned();
    let scene = Scene::new(LinksFormat::Zip, &[]);
    std::fs::write(&scene.archive, album_for(LinksFormat::Zip, "")).expect("write the archive");
    let server = InMemoryVolume::new("server").with_space_info(1_000_000, 900_000);
    let server = Arc::new(server.with_links());
    server.create_directory(&at("/Album")).await.expect("a folder");
    server
        .create_file(&at("/elsewhere.jpg"), b"elsewhere")
        .await
        .expect("write");
    server.plant_symlink(Path::new("/shortcut"), Path::new("/Album/through.jpg"));
    for name in KEPT.iter().chain(&REPLACED) {
        let file = at(&format!("/Album/{name}"));
        server.create_file(&file, b"the only copy").await.expect("write");
    }

    let dest = Arc::clone(&server) as Arc<dyn Volume>;
    let ran = scene.copy(&["Album"], dest, ConflictResolution::Overwrite).await;

    assert_eq!(ran.skipped(), (3, vec![(SkipReason::LinkToDestination, 3)]));
    for name in KEPT {
        let target = server.read_link_target(&at(&format!("/Album/{name}"))).await;
        assert_eq!(target.expect("it's there"), None, "{name} is still the file");
    }
    for name in REPLACED {
        let target = server.read_link_target(&at(&format!("/Album/{name}"))).await;
        assert!(target.expect("it's there").is_some(), "{name} is the link");
    }
}

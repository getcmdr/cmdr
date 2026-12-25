//! What a mirror FROM an archive may cost the other side: nothing whose replacement didn't arrive,
//! whether the archive is locked, damaged, or another one by now, or holds a link to what it would
//! replace.

use std::path::Path;
use std::sync::Arc;

use cmdr_archive::test_fixtures::{
    LinkItem, LinksFormat, build_encrypted_7z, build_stored_rar, build_zipcrypto_zip, damage_rar_member,
    encrypted_entry, links_archive,
};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_operation_log::types::{Initiator, OperationId, SkipReason};

use super::archive_source_tests::Scene;
use super::test_support::reasons;
use super::{SyncDeleteHow, SyncRun, SyncSide, SyncStep};
use crate::event_sinks::CollectorEventSink;
use crate::target_binding::TargetExpectation;
use crate::testing::app_path_of;
use crate::types::WriteOperationError;

/// What's at `rel` under `out/` now, as the review would have seen it.
async fn reviewed(scene: &Scene, rel: &str) -> TargetExpectation {
    let disk = crate::host::testing::scratch_disk_root();
    TargetExpectation::read(&*disk, &app_path_of(&scene.dir.join("out").join(rel)))
        .await
        .expect("readable")
}

/// A removal of `rel` under `out/`, for the replacement at `place` where there is one.
async fn removal(scene: &Scene, rel: &str, place: Option<&str>) -> SyncStep {
    SyncStep::Delete {
        side: SyncSide::Right,
        rel_path: rel.into(),
        how: SyncDeleteHow::Permanent,
        target: reviewed(scene, rel).await,
        size_hint: None,
        replacement: place.map(Into::into),
    }
}

/// The run's one copy lands in the place of what stands there: over it, or, with `place`, once it's
/// out of the way.
async fn onto(scene: &Scene, mut run: SyncRun, rel: &str, place: Option<&str>) -> SyncRun {
    let there = reviewed(scene, rel).await;
    let Some(SyncStep::Copy {
        overwrite,
        target,
        replacement,
        ..
    }) = run.steps.first_mut()
    else {
        panic!("one copy");
    };
    match place {
        Some(place) => *replacement = Some(place.into()),
        None => {
            *overwrite = true;
            *target = there;
        }
    }
    run
}

fn write(scene: &Scene, rel: &str, text: &str) {
    let at = scene.dir.join("out").join(rel);
    std::fs::create_dir_all(at.parent().expect("a folder")).expect("a folder");
    std::fs::write(at, text).expect("write");
}

/// A folder moved to the backup drive with a link left in its place, zipped, and the zip mirrored
/// there: the link leads to the very folder it would replace, so the folder stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_never_replaces_what_it_leads_to() {
    for format in LinksFormat::ALL {
        for (target, rel) in [("photos", "photos/in/1.jpg"), ("photos/in", "photos/in/1.jpg")] {
            for relative in [false, true] {
                let scene = Scene::holding(format.file_name(), |out| {
                    let to = match relative {
                        true => Path::new("../out").join(target),
                        false => out.join(target),
                    };
                    links_archive(
                        format,
                        &[LinkItem::Link("photos", to.to_str().expect("text").as_bytes())],
                    )
                });
                write(&scene, rel, "the only copy");
                let mut run = onto(&scene, scene.run("", &["photos"]).await, "photos", Some("photos")).await;
                for gone in ["photos/in/1.jpg", "photos/in", "photos"] {
                    run.steps.push(removal(&scene, gone, Some("photos")).await);
                }

                let events = scene.settle(run).await;

                let what = format!("{format:?} to {target}, relative: {relative}");
                assert_eq!(scene.read(rel), "the only copy", "{what}");
                assert_eq!(reasons(&events), [(SkipReason::LinkToDestination, 4)], "{what}");
            }
        }
    }
}

/// A link that leads to something else from where it lands still replaces what stands at its name,
/// whether the archive holds what it leads to or only the other side does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_to_something_else_replaces() {
    for format in LinksFormat::ALL {
        for target in ["photos-old", "../out/photos-old", "FULL/photos-old"] {
            let mut text = String::new();
            let scene = Scene::holding(format.file_name(), |out| {
                text = target.replace("FULL", out.to_str().expect("text"));
                links_archive(format, &[LinkItem::Link("photos", text.as_bytes())])
            });
            write(&scene, "photos", "a file");
            write(&scene, "photos-old/1.jpg", "real");
            let mut run = onto(&scene, scene.run("", &["photos"]).await, "photos", Some("photos")).await;
            run.steps.push(removal(&scene, "photos", Some("photos")).await);

            let events = scene.settle(run).await;

            let what = format!("{format:?} to {target}");
            assert_eq!(reasons(&events), [], "{what}");
            let link = std::fs::read_link(scene.dir.join("out/photos")).expect("a link");
            assert_eq!(link, Path::new(&text), "{what}");
        }
    }
}

/// One that leads nowhere from there keeps the real entry, as it does off a plain folder (#2388).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_that_leads_nowhere_from_its_new_place_replaces_nothing() {
    for format in LinksFormat::ALL {
        for (target, why) in [
            ("missing", SkipReason::BrokenLink),
            ("/no/such/place", SkipReason::BrokenLink),
            ("../out", SkipReason::NoContent),
            // Its way there goes through the very file it would replace.
            ("photos/../photos-old", SkipReason::LinkToDestination),
        ] {
            let scene = Scene::holding(format.file_name(), |_| {
                links_archive(format, &[LinkItem::Link("photos", target.as_bytes())])
            });
            write(&scene, "photos", "the only copy");
            let mut run = onto(&scene, scene.run("", &["photos"]).await, "photos", Some("photos")).await;
            run.steps.push(removal(&scene, "photos", Some("photos")).await);

            let events = scene.settle(run).await;

            let what = format!("{format:?} to {target}");
            assert_eq!(scene.read("photos"), "the only copy", "{what}");
            assert_eq!(reasons(&events), [(why, 2)], "{what}");
        }
    }
}

/// Every way an archive lists a file it won't give: the old one stays, copied over or replaced.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_the_archive_wont_give_costs_nothing() {
    let text = b"a new text long enough to tell";
    let mut flipped = links_archive(LinksFormat::Zip, &[LinkItem::File("a.txt", text)]);
    let at = flipped.windows(5).position(|w| w == b"a new").expect("stored as it is");
    flipped[at] ^= 0xff;
    let archives: [(&str, Vec<u8>); 4] = [
        ("damaged.zip", flipped),
        (
            "damaged.rar",
            damage_rar_member(&build_stored_rar(&[("a.txt", text)]), "a.txt"),
        ),
        (
            "locked.zip",
            build_zipcrypto_zip(&[encrypted_entry("a.txt", text)], "x"),
        ),
        ("locked.7z", build_encrypted_7z(&[("a.txt", text)], "x", false)),
    ];
    for (name, bytes) in archives {
        // Over a file, and in a folder's place.
        for shape in ["over", "folder"] {
            let scene = Scene::holding(name, |_| bytes.clone());
            let old = if shape == "over" { "a.txt" } else { "a.txt/old" };
            write(&scene, old, "the old text");
            let run = scene.run("", &["a.txt"]).await;
            let run = if shape == "over" {
                onto(&scene, run, "a.txt", None).await
            } else {
                let mut run = onto(&scene, run, "a.txt", Some("a.txt")).await;
                run.steps.push(removal(&scene, "a.txt/old", Some("a.txt")).await);
                run.steps.push(removal(&scene, "a.txt", Some("a.txt")).await);
                run
            };

            let events = scene.settle(run).await;

            assert_eq!(scene.read(old), "the old text", "{name}, {shape}");
            assert_eq!(
                events.errors.lock_ignore_poison().len(),
                1,
                "{name}, {shape}: it says so"
            );
            let left: Vec<_> = std::fs::read_dir(scene.dir.join("out")).expect("list").collect();
            assert_eq!(left.len(), 1, "{name}, {shape}: {left:?}");
        }
    }
}

/// Another archive under the same name since the review: its file isn't the reviewed one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_that_changed_since_the_review_replaces_nothing() {
    for format in [
        LinksFormat::Zip,
        LinksFormat::Tar,
        LinksFormat::SevenZ,
        LinksFormat::Rar,
    ] {
        let scene = Scene::holding(format.file_name(), |_| {
            links_archive(format, &[LinkItem::File("a.txt", b"reviewed")])
        });
        write(&scene, "a.txt", "the old text");
        let run = onto(&scene, scene.run("", &["a.txt"]).await, "a.txt", None).await;
        let other = links_archive(format, &[LinkItem::File("a.txt", b"another text")]);
        std::fs::write(scene.dir.join(format.file_name()), other).expect("write");

        let events = scene.settle(run).await;

        assert_eq!(scene.read("a.txt"), "the old text", "{format:?}");
        assert_eq!(reasons(&events), [(SkipReason::Drift, 1)], "{format:?}");
    }
}

/// The archive is read front to back there, and the file on the other side is still held to the
/// review.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_that_changed_since_the_review_is_never_written_over() {
    for format in [
        LinksFormat::Zip,
        LinksFormat::TarGz,
        LinksFormat::SevenZ,
        LinksFormat::Rar,
    ] {
        let scene = Scene::holding(format.file_name(), |_| {
            links_archive(
                format,
                &[LinkItem::File("a.txt", b"new"), LinkItem::File("b.txt", b"new b")],
            )
        });
        write(&scene, "a.txt", "old");
        write(&scene, "b.txt", "old b");
        let mut run = onto(&scene, scene.run("", &["a.txt"]).await, "a.txt", None).await;
        run.steps
            .extend(onto(&scene, scene.run("", &["b.txt"]).await, "b.txt", None).await.steps);
        write(&scene, "a.txt", "changed meanwhile");

        let events = scene.settle(run).await;

        assert_eq!(scene.read("a.txt"), "changed meanwhile", "{format:?}");
        assert_eq!(scene.read("b.txt"), "new b", "{format:?}");
        assert_eq!(reasons(&events), [(SkipReason::TargetChanged, 1)], "{format:?}");
    }
}

/// History takes back what a run copied out of an archive, and leaves the archive alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_run_from_an_archive_removes_what_it_copied() {
    for format in LinksFormat::ALL {
        let bytes = links_archive(
            format,
            &[LinkItem::File("a.txt", b"a"), LinkItem::File("sub/b.txt", b"b")],
        );
        let scene = Scene::holding(format.file_name(), |_| bytes.clone());
        write(&scene, "kept.txt", "beside them");
        let events = Arc::new(CollectorEventSink::new());
        let run = scene.run("", &["a.txt", "sub"]).await;
        let started = scene
            .engine
            .start_sync(Arc::clone(&events) as _, run, Initiator::User)
            .await
            .expect("the run starts");
        super::test_support::settled(&events).await;
        assert_eq!(scene.read("sub/b.txt"), "b", "{format:?}");
        scene.log.writer().flush_blocking().expect("the journal flushes");

        let parts: Vec<_> = (started.part_operation_ids.iter())
            .map(|id| OperationId::from_wire(id.as_str()))
            .collect();
        let undo = scene
            .engine
            .undo_operations(&parts, Initiator::User, Arc::new(CollectorEventSink::new()))
            .await;

        assert_eq!(undo.skipped, 0, "{format:?}: {undo:?}");
        let left: Vec<_> = std::fs::read_dir(scene.dir.join("out"))
            .expect("list")
            .map(|entry| entry.expect("an entry").file_name())
            .collect();
        assert_eq!(left, ["kept.txt"], "{format:?}");
        let archive = std::fs::read(scene.dir.join(format.file_name())).expect("the archive");
        assert!(archive == bytes, "{format:?}");
    }
}

/// An archive picked through a link is where the link leads: the folder it's really in is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_behind_a_link_never_synchronizes_onto_its_real_folder() {
    let real = cmdr_fs::testing::TestDir::new("sync-from-archive-real");
    let scene = Scene::holding("links.zip", |_| {
        links_archive(LinksFormat::Zip, &[LinkItem::File("sub/a.txt", b"a")])
    });
    std::fs::rename(scene.dir.join("links.zip"), real.join("moved.zip")).expect("move");
    std::os::unix::fs::symlink(real.join("moved.zip"), scene.dir.join("links.zip")).expect("a link");
    for inside in ["", "sub"] {
        let mut run = scene.run(inside, &["a.txt"][..usize::from(inside == "sub")]).await;
        run.right_root = app_path_of(&real);

        let refused = scene
            .engine
            .start_sync(Arc::new(CollectorEventSink::new()), run, Initiator::User)
            .await;

        assert!(
            matches!(refused, Err(WriteOperationError::DestinationInsideSource { .. })),
            "{inside:?}: {refused:?}"
        );
    }
}

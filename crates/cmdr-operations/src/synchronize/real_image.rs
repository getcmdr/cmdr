//! An overwrite across two spellings of one name, on real disk images (macOS). HFS+ stores every
//! accent decomposed, whatever a copy asks for, so it lists `café.txt` the way a share macOS mounted
//! does; APFS keeps the form it was given and finds either. Both ignore case.
//!
//! `#[ignore]`d: each attaches a real disk image. Hand-run with
//! `cargo nextest run -p cmdr-operations --run-ignored only -E 'test(synchronize::real_image::)'`,
//! or through `pnpm check disk-images`.

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::name_fold::fold_name;
use cmdr_fs::testing::disk_images::{DiskImage, DiskImageSession, ImageSpec};
use cmdr_operation_log::types::SkipReason;

use super::test_support::{Rig, verdict_for};
use super::{SyncSide, SyncStep};
use crate::testing::app_path_of;
use crate::types::SourceItemOutcome;

use SyncSide::{Left, Right};

/// The name the source has, and the one the target was given.
const SPELLINGS: [(&str, &str); 5] = [
    ("caf\u{e9}.txt", "cafe\u{301}.txt"),
    ("nai\u{308}ve.txt", "na\u{ef}ve.txt"),
    ("Notes.txt", "notes.txt"),
    ("R\u{c9}SUM\u{c9}.txt", "re\u{301}sume\u{301}.txt"),
    ("plain.txt", "plain.txt"),
];

/// The scratch disk on the left, `image`'s volume on the right.
async fn onto(image: &DiskImage) -> Rig {
    let mut rig = Rig::local_mem().await;
    let disk = crate::host::testing::scratch_disk_root();
    rig.engine.volumes().register("right", std::sync::Arc::clone(&disk));
    let root = image.volumes()[0].mount_point.join("R"); // allowed-std-join: a real disk image's native mount
    (rig.right, rig.right_root) = (disk, app_path_of(&root));
    rig.mkdir(Right, "").await;
    rig
}

/// The one name `side`'s listing has for `name`, in whatever spelling.
async fn listed(rig: &Rig, side: SyncSide, name: &str) -> String {
    let rows = rig
        .volume(side)
        .list_directory(&rig.path(side, ""), None)
        .await
        .expect("listed");
    let names: Vec<String> = (rows.iter().map(|row| row.name.wire().into_owned()))
        .filter(|row| fold_name(row) == fold_name(name))
        .collect();
    assert_eq!(names.len(), 1, "one file of the name: {names:?}");
    names.into_iter().next().expect("one")
}

/// An overwrite of what `to` lists for `name`, captured now.
async fn overwrite(rig: &Rig, from: SyncSide, name: &str) -> SyncStep {
    let (source, landing) = (listed(rig, from, name).await, listed(rig, from.other(), name).await);
    let mut step = rig.copy(from, &source, true).await;
    if let SyncStep::Copy {
        landing_rel_path,
        target,
        ..
    } = &mut step
    {
        *target = rig.expect(from.other(), &landing).await;
        *landing_rel_path = (landing != source).then_some(landing);
    }
    step
}

async fn replaces_each_file_and_leaves_an_edited_one(spec: ImageSpec) {
    let session = DiskImageSession::acquire();
    let image = DiskImage::attach(&session, spec).expect("attached");
    for from in [Left, Right] {
        for edited in [false, true] {
            let rig = onto(&image).await;
            let to = from.other();
            let mut steps = Vec::new();
            for (source, target) in SPELLINGS {
                rig.file(from, source, format!("newer {source}").as_bytes()).await;
                rig.file(to, target, b"old").await;
                steps.push(overwrite(&rig, from, source).await);
            }
            if edited {
                for (_, target) in SPELLINGS {
                    rig.file(to, target, b"edited since the review").await;
                }
            }

            let (events, _) = rig.run(steps).await;

            assert!(events.errors.lock_ignore_poison().is_empty());
            for (source, target) in SPELLINGS {
                let now = rig.read(to, &listed(&rig, to, target).await).await.expect("there");
                let spelled = listed(&rig, from, source).await;
                let verdict = verdict_for(&events, &rig.path(from, &spelled));
                let label = format!("{spec:?} from {from:?} {source:?} edited={edited}");
                if edited {
                    assert_eq!(now, b"edited since the review", "{label}");
                    let kept = (SourceItemOutcome::Skipped, Some(SkipReason::TargetChanged));
                    assert_eq!(verdict, Some(kept), "{label}");
                } else {
                    assert_eq!(now, format!("newer {source}").as_bytes(), "{label}");
                    assert_eq!(verdict, Some((SourceItemOutcome::Done, None)), "{label}");
                }
            }
            for side in [Left, Right] {
                let root = rig.native(side, "");
                std::fs::remove_dir_all(&root).expect("the next round starts empty");
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "attaches a real disk image; run via `pnpm check disk-images`"]
async fn a_disk_that_decomposes_every_accent_takes_each_changed_file() {
    replaces_each_file_and_leaves_an_edited_one(ImageSpec::Hfs).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "attaches a real disk image; run via `pnpm check disk-images`"]
async fn a_disk_that_keeps_the_form_it_was_given_takes_each_changed_file() {
    replaces_each_file_and_leaves_an_edited_one(ImageSpec::Apfs).await;
}

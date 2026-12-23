//! What an agent's move by copy leaves in place, told before it starts (#2276). Every cell holds
//! the answer to what the move then really does: it runs the same move and compares what's still
//! at the source, so a question can't name what moves, ❌ nor leave out what stays.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::wait_until_async;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::types::Initiator;
use tokio_util::sync::CancellationToken;

use super::{LeftBehind, WalkLimits};
use crate::agent_landing_tests::{AgentRules, autostart};
use crate::event_sinks::CollectorEventSink;
use crate::host::OperationEventSink;
use crate::testing::{TestOperations, app_path_of};
use crate::types::{AgreedGround, ClashAnswer, SkipCause, StartAnswers, VolumeCopyConfig};

const WAIT: Duration = Duration::from_secs(20);

fn path(text: &str) -> AppPathBuf {
    app_path_of(Path::new(text))
}

/// Where a move runs, among the ways one copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Between {
    /// Two volumes: each file is copied, and folders merge.
    TwoVolumes,
    /// One bucket: a folder renames by copying, and folders don't merge.
    OneBucket,
}

const EVERY_WAY: [Between; 2] = [Between::TwoVolumes, Between::OneBucket];

struct World {
    engine: TestOperations,
    source: Arc<InMemoryVolume>,
    dest: Arc<InMemoryVolume>,
    dest_id: &'static str,
}

impl World {
    /// `at_source` under `/src`, `at_dest` under `/out`.
    async fn of(between: Between, at_source: &[&str], at_dest: &[&str]) -> Self {
        let engine = TestOperations::with(|builder| builder.protected_entries(Arc::new(AgentRules)));
        let source = Arc::new(match between {
            Between::TwoVolumes => InMemoryVolume::new("Src"),
            Between::OneBucket => InMemoryVolume::new("Src").with_object_store_renames(),
        });
        engine.volumes().register("src", Arc::clone(&source) as Arc<dyn Volume>);
        let (dest, dest_id) = match between {
            Between::OneBucket => (Arc::clone(&source), "src"),
            Between::TwoVolumes => {
                let dest = Arc::new(InMemoryVolume::new("Dst"));
                engine.volumes().register("dst", Arc::clone(&dest) as Arc<dyn Volume>);
                (dest, "dst")
            }
        };
        for (volume, files, top) in [(&source, at_source, "/src"), (&dest, at_dest, "/out")] {
            volume.create_directory(&path(top)).await.expect("a top folder");
            for file in files {
                put(volume, file).await;
            }
        }
        Self {
            engine,
            source,
            dest,
            dest_id,
        }
    }

    async fn told_within(&self, sources: &[&str], answers: &StartAnswers, limits: &WalkLimits) -> LeftBehind {
        let sources: Vec<AppPathBuf> = sources.iter().map(|source| path(source)).collect();
        self.engine
            .left_behind_within(
                "src",
                &sources,
                (self.dest_id, "/out"),
                answers,
                limits,
                &CancellationToken::new(),
            )
            .await
            .expect("a move that copies")
    }

    async fn told(&self, sources: &[&str], answers: &StartAnswers) -> LeftBehind {
        let sources: Vec<AppPathBuf> = sources.iter().map(|source| path(source)).collect();
        self.engine
            .a_move_leaves_behind(
                "src",
                &sources,
                (self.dest_id, "/out"),
                answers,
                &CancellationToken::new(),
            )
            .await
            // A lone small file in a bucket renames in one call, so there's nothing to look for.
            .unwrap_or_else(LeftBehind::nothing)
    }

    /// Runs the move for real, and answers what it left out as private or as a link.
    async fn really_leaves(&self, sources: &[&str], answers: StartAnswers) -> BTreeSet<String> {
        let events = Arc::new(CollectorEventSink::new());
        self.engine
            .start_volume_move(
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                "src".to_string(),
                sources.iter().map(|source| path(source)).collect(),
                self.dest_id.to_string(),
                "/out".to_string(),
                VolumeCopyConfig {
                    answers: Some(answers),
                    ..VolumeCopyConfig::default()
                },
                Initiator::AiClient,
                None,
            )
            .await
            .expect("the move starts");
        wait_until_async(WAIT, "the move to settle", || {
            !events.settled.lock_ignore_poison().is_empty()
        })
        .await;
        assert!(events.errors.lock_ignore_poison().is_empty(), "{:?}", events.errors);
        let settled = events.settled.lock_ignore_poison();
        let skipped = settled[0].skipped.as_ref().expect("a move lists what it skipped");
        skipped
            .items
            .iter()
            .filter(|item| matches!(item.reason, SkipCause::Protected | SkipCause::Link))
            .map(|item| item.path.clone())
            .collect()
    }
}

async fn put(volume: &InMemoryVolume, file: &str) {
    let file = path(file);
    volume
        .create_directory_all(cmdr_fs::app_path::PathArithmetic::parent(&*file).expect("a folder"))
        .await
        .expect("a folder");
    volume.create_file(&file, b"bytes").await.expect("a file");
}

fn named(told: &LeftBehind) -> BTreeSet<String> {
    told.left.items.iter().map(|item| item.path.clone()).collect()
}

fn skipping() -> StartAnswers {
    StartAnswers::skipping_clashes()
}

/// The question says exactly what the move then leaves: one entry, many, a whole private folder,
/// several picked items, a file among them, and nothing at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn it_names_exactly_what_the_move_leaves() {
    let shapes: [(&str, &[&str], &[&str], usize); 5] = [
        (
            "nothing private",
            &["/src/proj/a.txt", "/src/proj/sub/b.txt"],
            &["/src/proj"],
            0,
        ),
        (
            "one private folder, named once",
            &["/src/proj/a.txt", "/src/proj/.ssh/id_ed25519", "/src/proj/.ssh/config"],
            &["/src/proj"],
            1,
        ),
        (
            "many, at every depth",
            &[
                "/src/proj/.ssh/k",
                "/src/proj/a/.ssh/k",
                "/src/proj/a/b/.ssh/k",
                "/src/proj/a/b/c.txt",
                "/src/proj/z/.ssh/k",
            ],
            &["/src/proj"],
            4,
        ),
        (
            "two folders and a file",
            &["/src/one/.ssh/k", "/src/one/x.txt", "/src/two/.ssh/k", "/src/loose.txt"],
            &["/src/one", "/src/two", "/src/loose.txt"],
            2,
        ),
        ("a file alone", &["/src/loose.txt"], &["/src/loose.txt"], 0),
    ];
    for between in EVERY_WAY {
        for (shape, files, sources, count) in shapes {
            let what = format!("{between:?}, {shape}");
            let world = World::of(between, files, &[]).await;

            let told = world.told(sources, &skipping()).await;

            assert!(told.complete, "{what}: it looked everywhere");
            assert_eq!(told.left.total, count as u64, "{what}: {told:?}");
            let left = world.really_leaves(sources, skipping()).await;
            assert_eq!(named(&told), left, "{what}: the question and the move agree");
            for stayed in &left {
                assert!(
                    world.source.exists(&path(stayed)).await,
                    "{what}: {stayed} is still there"
                );
            }
        }
    }
}

/// A folder whose name is taken stays whole where folders don't merge, which the question already
/// says; where they do merge, what's private in it is named.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_that_meets_its_name_is_named_only_where_it_merges() {
    for between in EVERY_WAY {
        for on_clash in [ClashAnswer::Skip, ClashAnswer::KeepBoth] {
            let world = World::of(
                between,
                &["/src/proj/.ssh/k", "/src/proj/a.txt"],
                &["/out/proj/theirs.txt"],
            )
            .await;
            let answers = StartAnswers { on_clash, ..skipping() };

            let told = world.told(&["/src/proj"], &answers).await;

            let what = format!("{between:?}, {on_clash:?}");
            assert!(told.complete, "{what}");
            let merges = between == Between::TwoVolumes;
            assert_eq!(named(&told).len(), usize::from(merges), "{what}: {told:?}");
            assert_eq!(
                named(&told),
                world.really_leaves(&["/src/proj"], answers).await,
                "{what}"
            );
            assert_eq!(world.dest.exists(&path("/out/proj/a.txt")).await, merges, "{what}");
        }
    }
}

/// A repository's hooks stay out of a repository that's already there, and move with a fresh one.
/// A place the person says yes to lets them in, so the question that asks for that yes ❌ never
/// says they stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hooks_stay_only_where_nobody_agreed_to_land_them() {
    let files: &[&str] = &[
        "/src/app/main.rs",
        "/src/app/.git/hooks/post-checkout",
        "/src/app/.git/HEAD",
    ];
    let agreeing = StartAnswers {
        agreed: AgreedGround {
            carried: Vec::new(),
            landing: vec![(path("/out/app"), autostart())],
        },
        ..skipping()
    };
    for (already_there, answers, stays) in [
        (&["/out/app/.git/config"] as &[&str], skipping(), true),
        (&["/out/app/.git/config"], agreeing, false),
        (&["/out/app/README"], skipping(), false),
        (&[], skipping(), false),
    ] {
        let world = World::of(Between::TwoVolumes, files, already_there).await;
        let what = format!("beside {already_there:?}, agreed to {:?}", answers.agreed.landing);

        let told = world.told(&["/src/app"], &answers).await;

        assert_eq!(!named(&told).is_empty(), stays, "{what}: {told:?}");
        assert_eq!(
            named(&told),
            world.really_leaves(&["/src/app"], answers).await,
            "{what}"
        );
    }
}

/// An agent's move follows no link inside a folder, so links stay too, and the question says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn links_inside_a_folder_are_named_too() {
    let engine_source = InMemoryVolume::new("Src").with_links();
    let world = World::of(Between::TwoVolumes, &[], &[]).await;
    let source = Arc::new(engine_source);
    world
        .engine
        .volumes()
        .register("src", Arc::clone(&source) as Arc<dyn Volume>);
    put(&source, "/src/proj/real.txt").await;
    source
        .create_symlink(&path("/src/proj/shortcut"), Path::new("real.txt"))
        .await
        .expect("a link");

    let told = world.told(&["/src/proj"], &skipping()).await;

    assert_eq!(named(&told), BTreeSet::from(["/src/proj/shortcut".to_string()]));
    assert_eq!(named(&told), world.really_leaves(&["/src/proj"], skipping()).await);
}

/// A picked link to a folder on this disk: the move takes along what that folder holds, all but the
/// private data, so the question looks into it as it does into a picked folder.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picked_link_to_a_folder_is_looked_into_like_the_folder() {
    if cmdr_fs::testing::skip_without_symlinks() {
        return;
    }
    let world = World::of(Between::TwoVolumes, &[], &[]).await;
    let dir = cmdr_fs::testing::TestDir::new("left-behind-picked-link");
    std::fs::create_dir_all(dir.join("src/real/.ssh")).expect("folders");
    std::fs::write(dir.join("src/real/a.txt"), b"bytes").expect("a file");
    std::fs::write(dir.join("src/real/.ssh/k"), b"key").expect("a key");
    cmdr_fs::testing::symlink(dir.join("src/real"), dir.join("src/proj")).expect("a link");
    let source = Arc::new(cmdr_local::LocalVolume::local_folder(
        "Src",
        dir.to_path_buf(),
        crate::host::testing::pane_order_host(),
    ));
    world.engine.volumes().register("src", source as Arc<dyn Volume>);
    let picked = app_path_of(&dir.join("src/proj")).wire().into_owned();

    let told = world.told(&[&picked], &skipping()).await;
    let left = world.really_leaves(&[&picked], skipping()).await;

    assert!(
        world.dest.exists(&path("/out/proj/a.txt")).await,
        "it takes the folder's files"
    );
    assert_eq!(left.len(), 1, "and leaves the private one");
    assert_eq!(named(&told), left, "{told:?}");
}

/// A move that renames carries everything along, so nothing stays: its own question asks about
/// that (`protected_a_move_carries`).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_renames_leaves_nothing_behind() {
    let world = World::of(Between::TwoVolumes, &["/src/proj/.ssh/k"], &[]).await;
    world.source.create_directory(&path("/out")).await.expect("a folder");

    let told = world
        .engine
        .a_move_leaves_behind(
            "src",
            &[path("/src/proj")],
            ("src", "/out"),
            &skipping(),
            &CancellationToken::new(),
        )
        .await;

    assert_eq!(told, None);
}

/// Too much to look through: it names what it found so far and says there may be more, ❌ never
/// that this is all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_too_big_to_look_through_says_so() {
    for between in EVERY_WAY {
        let world = World::of(
            between,
            &["/src/proj/.ssh/k", "/src/proj/a/b/c/d/.ssh/k", "/src/proj/a/x.txt"],
            &[],
        )
        .await;
        let limits = WalkLimits {
            entries: 2,
            ..WalkLimits::default()
        };

        let told = world.told_within(&["/src/proj"], &skipping(), &limits).await;

        assert!(!told.complete, "{between:?}: {told:?}");
        assert_eq!(
            named(&told),
            BTreeSet::from(["/src/proj/.ssh".to_string()]),
            "{between:?}: what's near the top is found first"
        );
    }
}

/// A server that doesn't answer in time: the person hears "may stay" instead of waiting.
#[tokio::test(start_paused = true)]
async fn a_slow_server_never_keeps_the_person_waiting() {
    let world = World::of(Between::TwoVolumes, &["/src/proj/.ssh/k"], &[]).await;
    let source = Arc::new(never_lists::NeverLists {
        inner: Arc::clone(&world.source),
    });
    world.engine.volumes().register("src", source as Arc<dyn Volume>);
    let started = tokio::time::Instant::now();

    let told = world.told(&["/src/proj"], &skipping()).await;

    assert_eq!(
        told,
        LeftBehind {
            complete: false,
            ..LeftBehind::nothing()
        }
    );
    assert!(started.elapsed() <= WalkLimits::default().time + Duration::from_secs(1));
}

/// A folder it can't read holds nobody knows what: that's a "may", not a "nothing".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_source_it_cannot_read_says_more_may_stay() {
    let world = World::of(Between::TwoVolumes, &["/src/proj/.ssh/k"], &[]).await;

    let told = world.told(&["/src/gone", "/src/proj"], &skipping()).await;

    assert!(!told.complete);
    assert_eq!(told.left.total, 1, "the one it can read is still named: {told:?}");
}

/// A server that takes a listing and never answers it.
mod never_lists {
    use std::pin::Pin;

    use super::*;
    use cmdr_fs::app_path::AppPath;
    use cmdr_fs::entry::FileEntry;
    use cmdr_fs::volume::{ListingProgress, VolumeError};

    pub(super) struct NeverLists {
        pub(super) inner: Arc<InMemoryVolume>,
    }

    crate::transfer::volume::forward_volume_methods!(impl Volume for NeverLists, inner => every_other_method {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }

        fn list_directory_with_cancel<'a>(
            &'a self,
            _path: &'a AppPath,
            _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
            _cancel: Option<&'a CancellationToken>,
        ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
            Box::pin(std::future::pending())
        }
    });
}

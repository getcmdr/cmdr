//! What an agent's copy, move, and rename do about an entry whose place nobody can look at
//! (#2594), where there's no share to wait for: they stop before anything moves, say why, and call
//! nothing protected.

use super::*;
use crate::types::WriteOperationError;

/// Nobody can look at anything under a `deploy` or `.git` folder.
struct CantLook(Grounds);

impl CantLook {
    fn of(&self, path: &AppPath) -> Grounds {
        match path.wire().split('/').any(|part| matches!(part, "deploy" | ".git")) {
            true => self.0,
            false => Grounds::NONE,
        }
    }
}

impl ProtectedEntries for CantLook {
    fn sits_in(&self, path: &AppPath, _is_directory: bool) -> Grounds {
        self.of(path)
    }
    fn lands_in(&self, path: &AppPath, _is_directory: bool) -> Grounds {
        self.of(path)
    }
}

fn blind_engine(why: Grounds) -> TestOperations {
    let engine = TestOperations::with(|builder| builder.protected_entries(Arc::new(CantLook(why))));
    engine.register_local_root();
    engine
}

/// How it failed, with nothing in its skip list.
async fn failure_of(collector: &CollectorEventSink) -> WriteOperationError {
    wait_until_async(WAIT, "the operation to settle", || {
        !collector.settled.lock_ignore_poison().is_empty()
    })
    .await;
    let skipped = collector.settled.lock_ignore_poison()[0].skipped.clone();
    assert_eq!(skipped.expect("a skip list").total, 0, "nothing is called protected");
    let errors = collector.errors.lock_ignore_poison();
    errors.first().expect("it says why it stopped").error.clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_local_copy_and_move_stop_before_anything_lands() {
    for moves in [false, true] {
        let engine = blind_engine(Grounds::REFUSED);
        let dir = local_tree();
        let root = dir.path();

        let collector = local_transfer(&engine, root, agent(), moves).await;
        let failure = failure_of(&collector).await;

        assert!(
            matches!(failure, WriteOperationError::PermissionDenied { .. }),
            "moves={moves}: {failure:?}"
        );
        assert!(root.join("downloads/app/.git/hooks/post-checkout").exists());
        assert!(root.join("downloads/app/main.rs").exists());
        assert!(!root.join("code/app/main.rs").exists(), "moves={moves}");
        assert!(!root.join("code/app/.git/hooks").exists(), "moves={moves}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rename_never_carries_what_nobody_could_look_at() {
    for why in [Grounds::NO_ANSWER, Grounds::REFUSED] {
        let engine = blind_engine(why);
        let mem = rename_tree(&engine).await;

        let collector = rename_within(&engine, Some(StartAnswers::skipping_clashes())).await;
        let failure = failure_of(&collector).await;

        assert!(
            !matches!(failure, WriteOperationError::HoldsProtected { .. }),
            "it doesn't know that: {failure:?}"
        );
        assert!(mem.exists(&path("/src/proj/notes.txt")).await);
        assert!(!mem.exists(&path("/out/proj")).await, "nothing arrived");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_never_asks_about_what_nobody_could_look_at() {
    let engine = blind_engine(Grounds::NO_ANSWER);
    let _mem = rename_tree(&engine).await;
    let mem = test_volume_id("mem");

    let carried = engine
        .protected_a_move_carries(
            &mem,
            &[path("/src/proj")],
            Some((&mem, "/out")),
            &tokio_util::sync::CancellationToken::new(),
        )
        .await;

    assert!(carried.is_err(), "a question can't name what nobody knows: {carried:?}");
}

//! ❗ A real process, killed with `SIGKILL` between two real renames on the real disk: what its
//! ledger file holds is what the kernel kept, and the next launch gives the item its name back.
//! `cut_off_tests.rs` walks every step; this proves that its simulated death is the real one.

use std::path::Path;
use std::process::{Command, Stdio};

use super::*;

/// The child's folder, its ledger's folder, and the announcement it dies at.
const CHILD_DIR: &str = "CMDR_KILLED_RENAME_DIR";
const CHILD_DATA: &str = "CMDR_KILLED_RENAME_DATA";
const CHILD_DIES_AT: &str = "CMDR_KILLED_RENAME_DIES_AT";
/// Which of [`BATCHES`] it runs.
const CHILD_BATCH: &str = "CMDR_KILLED_RENAME_BATCH";

/// Kills its own process at the `left`th announcement, two per step, so nothing gets to clean up.
struct KillsItself {
    left: std::sync::atomic::AtomicUsize,
}

impl crate::host::OwnWrites for KillsItself {
    fn announce(&self, _path: &Path) {
        if self.left.fetch_sub(1, std::sync::atomic::Ordering::SeqCst) == 1 {
            // SAFETY: a plain syscall on this process's own id.
            unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
            // The kill can land a moment after the call returns, and no step may follow it.
            loop {
                std::thread::park();
            }
        }
    }
}

/// The child half. Does nothing unless a parent set its variables.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_child_that_is_killed_partway() {
    let path = cmdr_fs::native_text::env_path;
    let number = |name| std::env::var(name).ok().and_then(|text| text.parse::<usize>().ok());
    let (Some(dir), Some(data), Some(dies_at), Some(batch)) = (
        path(CHILD_DIR),
        path(CHILD_DATA),
        number(CHILD_DIES_AT),
        number(CHILD_BATCH),
    ) else {
        return;
    };
    let engine = TestOperations::with(|builder| builder.own_writes(Arc::new(KillsItself { left: dies_at.into() })));
    engine.register_local_root();
    engine.claim_ledger(Some(&data)).expect("the first claim").wait();
    let events = Arc::new(CollectorEventSink::new());
    let rows = rows_on_disk(&dir, BATCHES[batch].renames);
    engine
        .start_renames(events.clone(), "root".to_string(), rows, Initiator::User, None)
        .await
        .expect("the batch starts");
    settled(&events).await;
}

/// Runs batch `index` in a child killed right before its `step`th rename. What the folder holds
/// then, and after the next launch.
fn killed_before_step(index: usize, step: usize) -> (Vec<String>, Vec<String>) {
    use std::os::unix::process::ExitStatusExt;

    let (dir, data) = (TestDir::new("killed_rename"), TestDir::new("killed_rename_data"));
    seed_on_disk(&dir, BATCHES[index].before);
    let status = Command::new(std::env::current_exe().expect("the test binary"))
        .args([
            "rename::batch_order_tests::killed_tests::the_child_that_is_killed_partway",
            "--exact",
        ])
        .env(CHILD_DIR, &*dir)
        .env(CHILD_DATA, &*data)
        .env(CHILD_DIES_AT, (2 * step - 1).to_string())
        .env(CHILD_BATCH, index.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("the child runs");
    assert_eq!(status.signal(), Some(libc::SIGKILL), "the child was killed: {status:?}");
    let at_death = held_on_disk(&dir);

    let next = TestOperations::new();
    next.claim_ledger(Some(&data)).expect("the claim").wait();
    (at_death, held_on_disk(&dir))
}

fn hides_one(held: &[String]) -> bool {
    held.iter()
        .any(|entry| entry.starts_with(cmdr_fs::staging::BULK_RENAME_TEMP_PREFIX))
}

/// The two swaps of [`BATCHES`], whose other row goes first: undone when the neighbor hadn't moved
/// yet, finished when it had.
#[test]
fn a_swap_killed_between_two_renames_hides_nothing_after_the_next_launch() {
    for index in [4, 5] {
        let label = BATCHES[index].label;
        let (at_death, now) = killed_before_step(index, 3);
        assert!(hides_one(&at_death), "{label}: {at_death:?}");
        assert_eq!(now, ["a=a", "b=b", "y=x"], "{label}");

        let (at_death, now) = killed_before_step(index, 4);
        assert!(hides_one(&at_death), "{label}: {at_death:?}");
        assert_eq!(now, BATCHES[index].after, "{label}");
    }
}

/// On Linux a change of case is one rename, so nothing is ever between two.
#[cfg(target_os = "macos")]
#[test]
fn a_change_of_case_killed_between_its_two_renames_is_back_under_its_old_name() {
    let (at_death, now) = killed_before_step(2, 2);
    assert!(hides_one(&at_death), "{at_death:?}");
    assert_eq!(now, ["Note=Note", "Photos=Photos", "other=other"]);
}

//! An item that Cmdr had under a name of its own as it died, on a share that's only mounted at the
//! next launch: a link waits there for the direct connection, since the mount would move the file or
//! folder it leads to, and anything else goes back right away.

use super::*;
use crate::in_flight_temps::ParkedItems;
use crate::state::WriteOperationState;
use crate::transfer::volume::displace_destination;
use cmdr_fs::staging::BULK_RENAME_TEMP_PREFIX;

/// The ledger's file in the app's data folder.
const LEDGER: &str = "in-flight-temps.log";

/// Cmdr on its direct connection, with a ledger on disk.
struct FirstApp {
    engine: TestOperations,
    data: TestDir,
    direct: Arc<dyn Volume>,
}

impl FirstApp {
    fn on(rig: &Rig) -> Self {
        let engine = TestOperations::new();
        let data = TestDir::new("put-back-data");
        engine.claim_ledger(Some(&data)).expect("the first claim").wait();
        let direct = Rig::volume(&rig.share, Reached::Directly, &rig.questions);
        engine.volumes().register(SHARE, Arc::clone(&direct));
        Self { engine, data, direct }
    }

    fn state(&self) -> Arc<WriteOperationState> {
        let state = self.engine.new_operation_state(Duration::ZERO);
        Arc::new(state.with_journal_volumes(SHARE.into(), SHARE.into()))
    }

    /// The next launch, with the share on its mount, once the launch sweep is through.
    fn dies_and_starts_again(self, rig: &Rig) -> TestOperations {
        let left = TestDir::new("put-back-left");
        std::fs::copy(self.data.join(LEDGER), left.join(LEDGER)).expect("the ledger is there");
        let next = TestOperations::new();
        let mount = Rig::volume(&rig.share, Reached::Mounted, &rig.questions);
        next.volumes().register(SHARE, mount);
        next.claim_ledger(Some(&left)).expect("the next claim").wait();
        next
    }
}

/// Each kind of item a crash can leave: what it is, and what puts it under a private name.
async fn hide(app: &FirstApp, rig: &Rig, rel: &str, by_a_batch_rename: bool) {
    let state = app.state();
    let from = app_path_of(&rig.at(rel));
    if !by_a_batch_rename {
        let aside = displace_destination(&state, &app.direct, &from, false).await;
        // Dropped with its record still there, as a crash leaves it.
        drop(aside.expect("set aside").expect("it was there"));
        return;
    }
    let private = app_path_of(&rig.at(&format!("picked/{BULK_RENAME_TEMP_PREFIX}7-{}", uuid::Uuid::new_v4())));
    let onward = app_path_of(&rig.at("picked/swapped"));
    let parked = ParkedItems::of(state.scope())
        .park_on(SHARE, &*app.direct, &private, &from, &onward)
        .await;
    drop(parked.expect("written down"));
    app.direct
        .rename(&from, &private, false)
        .await
        .expect("it's hidden now");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hidden_link_waits_for_the_connection_and_leaves_what_it_leads_to() {
    if skip_without_symlinks() {
        return;
    }
    for by_a_batch_rename in [true, false] {
        for leads_to in ["elsewhere", "elsewhere/keep.txt"] {
            let what = format!("to {leads_to}, by a batch rename: {by_a_batch_rename}");
            let rig = Rig::connectable("put-back");
            symlink(rig.at(leads_to), rig.at("picked/mine")).expect("symlink");
            let app = FirstApp::on(&rig);
            hide(&app, &rig, "picked/mine", by_a_batch_rename).await;
            assert!(!is_link(&rig.at("picked/mine")), "{what}: it's hidden");

            let next = app.dies_and_starts_again(&rig);
            rig.assert_target_kept(&what);
            assert!(!rig.at("picked/mine").exists(), "{what}: nothing else took its name");

            let direct = Rig::volume(&rig.share, Reached::Directly, &rig.questions);
            next.volumes().register(SHARE, direct);
            wait_until_async(WAIT, "the link to be back", || is_link(&rig.at("picked/mine"))).await;
            rig.assert_target_kept(&what);
        }
    }
}

/// A file or a folder of the person's own never waits for a connection that may not come.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn anything_else_goes_back_through_the_mount() {
    if skip_without_symlinks() {
        return;
    }
    for by_a_batch_rename in [true, false] {
        let rig = Rig::connectable("put-back-plain");
        let app = FirstApp::on(&rig);
        hide(&app, &rig, "picked/own.txt", by_a_batch_rename).await;
        assert!(!rig.at("picked/own.txt").exists());
        let _next = app.dies_and_starts_again(&rig);
        assert_eq!(std::fs::read(rig.at("picked/own.txt")).expect("back"), b"own");
    }
}

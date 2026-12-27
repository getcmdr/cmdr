//! A server that restarts in the middle of an operation and answers before its disks are up: the
//! share is there again, and it's an empty folder. Whichever way the connection comes back, the
//! operation waits until the share is provably the one it started on (#2582).
//!
//! The setup is `smb_switched_off_test.rs`'s. What a comparison weighs is `smb_top_folder.rs`'s.

use super::*;
use cmdr_operation_log::types::OperationId;

/// A share with something on it, which is what tells it from another.
async fn share_with_a_folder(label: &str) -> Share {
    let server = MemorySmbServer::start(&[DOCS]).await;
    server.identify_as(0x2582);
    server.put_folder(DOCS, "reports");
    let share = Share::mounted_from(label, server).await;
    looked_at(&share, 0).await;
    share
}

/// Waits until Cmdr has listed the share's top folder once more than `before`.
async fn looked_at(share: &Share, before: usize) {
    wait_until_async(WAIT, "a look at the top folder", || {
        share.server.top_listings() > before
    })
    .await;
}

/// Moves `names` from this computer into the share's top folder.
async fn move_onto(
    share: &Share,
    local: &Local,
    names: &[&str],
    events: &Arc<CollectorEventSink>,
    engine: &Operations,
) -> OperationId {
    let started = engine
        .start_volume_move(
            Arc::clone(events) as Arc<dyn OperationEventSink>,
            test_volume_id(&local.id),
            names.iter().map(|name| app_path_of(&local.dir.join(name))).collect(),
            test_volume_id(&share.id),
            share.direct.root().wire().into_owned(),
            VolumeCopyConfig::default(),
            Initiator::User,
            None,
        )
        .await
        .expect("it starts");
    OperationId::from_wire(&started.operation_id)
}

/// Waits for the operation to sit on a lost connection, or to have carried on without a look.
async fn waits_or_is_over(share: &Share, events: &Arc<CollectorEventSink>) {
    wait_until_async(WAIT, "the drop to be noticed", || {
        is_over(events) || share.direct.connection_state() == Some(ConnectionState::Disconnected)
    })
    .await;
}

fn is_over(events: &CollectorEventSink) -> bool {
    !events.settled.lock_ignore_poison().is_empty()
}

/// Every connection comes back into the empty folder, and then the disks come up.
#[derive(Debug, Clone, Copy)]
enum ComesBack {
    /// The direct connection reconnects, as a pane's retry has it do.
    ByItself,
    /// macOS dropped the mount, and the person opens the share again.
    OpenedByHand,
    /// The connection came back to the real share first, and the operation carried on into it.
    /// macOS drops the dead mount only then, and the share is opened again.
    OpenedAfterALateDrop,
}

async fn a_move_loses_nothing(back: ComesBack) {
    let whole = big();
    let files: [(&str, &[u8]); 3] = [("a.txt", SMALL), ("b.bin", &whole), ("c.txt", b"third")];
    let names = files.map(|(name, _)| name);
    let share = share_with_a_folder("same-share").await;
    let local = Local::with("same-share-source", &files);
    let events = collector();
    let engine = crate::operations_host::test_engine();
    let hold = share
        .server
        .hold(HeldRequest::Write, "b.bin", 1, HoldAt::BeforeItHappens);
    move_onto(&share, &local, &names, &events, &engine).await;
    stopped_at(&hold, &events).await;

    let hold = if let ComesBack::OpenedAfterALateDrop = back {
        share.server.restart().await;
        let again = share
            .server
            .hold(HeldRequest::Write, "b.bin", 0, HoldAt::BeforeItHappens);
        drop(hold);
        // The operation often finds its own way back, before anyone sees the share lost.
        let a_pane_retries = async {
            waits_or_is_over(&share, &events).await;
            share.direct.attempt_reconnect().await.expect("it's the same share");
            std::future::pending::<()>().await;
        };
        tokio::select! {
            () = stopped_at(&again, &events) => {}
            () = a_pane_retries => {}
        }
        again
    } else {
        hold
    };
    let opened_again = !matches!(back, ComesBack::ByItself);
    if opened_again {
        the_mount_goes(&share).await;
    }
    let real = share.server.restart_serving(DOCS, share.server.empty_disk()).await;
    drop(hold);
    waits_or_is_over(&share, &events).await;
    if opened_again {
        let opened = opened_by_hand(&share).await;
        wait_until_async(WAIT, "the operation to try the share again", || {
            is_over(&events) || share.server.connections_opened() > opened
        })
        .await;
    }
    // One reconnect at a time, so this one's answer comes after the operation's own try.
    if share.direct.attempt_reconnect().await.is_ok() {
        settled(&events).await;
    }

    let over_too_early = is_over(&events);
    let wrong = share.server.restart_serving(DOCS, real).await;
    for (name, bytes) in files {
        let arrived = share.server.file(DOCS, name);
        assert!(
            local.read(name).as_deref() == Some(bytes) || arrived.as_deref() == Some(bytes),
            "{back:?}: {name} is gone"
        );
    }
    assert_eq!(wrong.paths(), Vec::<String>::new(), "{back:?}: into the wrong folder");
    assert!(
        !over_too_early,
        "{back:?}: it ended early with {:?}",
        events.errors.lock_ignore_poison()
    );

    // The disks are up. A pane's retry finds that out now, the operation's own a few seconds later.
    share
        .direct
        .attempt_reconnect()
        .await
        .expect("it's the same share again");
    settled(&events).await;
    assert!(events.errors.lock_ignore_poison().is_empty(), "{back:?}");
    for (name, bytes) in files {
        assert_eq!(
            share.server.file(DOCS, name).as_deref(),
            Some(bytes),
            "{back:?}: {name}"
        );
    }
    assert_eq!(local.named(), Vec::<String>::new(), "{back:?}: it's a move");
}

/// macOS drops the mount, as the unmount handler carries it out.
async fn the_mount_goes(share: &Share) {
    crate::network_host::network().live.registry.unregister(&share.id);
    let gone = Arc::clone(&share.direct);
    tokio::task::spawn_blocking(move || gone.on_unmount())
        .await
        .expect("it ends");
}

/// The person opens the share again: a new session under the same id. Answers how many
/// connections the server has seen once that's done.
async fn opened_by_hand(share: &Share) -> usize {
    let volume_id = test_volume_id(&share.id);
    let session = connect_smb_volume(
        DOCS,
        MountAnchor::at_share_root(app_path_of(&share.mount).wire().into_owned()),
        &volume_id,
        SmbConnectionParams::new(HOST, DOCS, share.server.port(), None, None),
        crate::network_host::network().host.clone(),
    )
    .await
    .expect("a guest gets in");
    register_session_unless_switched_off(&share.own.live, &volume_id, session, AskedBy::Cmdr, &[HOST], DOCS)
        .await
        .expect("both switches are on");
    wait_until_async(WAIT, "the new watcher to connect", || {
        share.server.open_connections() >= 2
    })
    .await;
    share.server.connections_opened()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_move_waits_out_an_empty_folder_its_connection_comes_back_to() {
    a_move_loses_nothing(ComesBack::ByItself).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_move_waits_out_an_empty_folder_a_person_opened_by_hand() {
    a_move_loses_nothing(ComesBack::OpenedByHand).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_move_that_carried_on_waits_out_an_empty_folder_after_a_late_drop() {
    a_move_loses_nothing(ComesBack::OpenedAfterALateDrop).await;
}

/// Nothing may ever prove the share, so Cancel is the way out.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancel_ends_the_wait_with_every_original_in_place() {
    let whole = big();
    let share = share_with_a_folder("same-share-cancel").await;
    let local = Local::with("same-share-cancel-source", &[("b.bin", &whole)]);
    let events = collector();
    let engine = crate::operations_host::test_engine();
    let hold = share
        .server
        .hold(HeldRequest::Write, "b.bin", 1, HoldAt::BeforeItHappens);
    let id = move_onto(&share, &local, &["b.bin"], &events, &engine).await;
    stopped_at(&hold, &events).await;
    share.server.restart_serving(DOCS, share.server.empty_disk()).await;
    drop(hold);
    waits_or_is_over(&share, &events).await;
    assert!(share.direct.attempt_reconnect().await.is_err(), "it's another share");
    assert!(!is_over(&events), "it waits");

    engine.cancel_write_operation(&id, false);
    settled(&events).await;
    assert_eq!(events.cancelled.lock_ignore_poison().len(), 1);
    assert_eq!(local.read("b.bin").as_deref(), Some(whole.as_slice()));
    assert_eq!(share.server.paths(DOCS), Vec::<String>::new());
    // Nobody needs it to be the same any more, and the pane gave up trying long ago.
    wait_until_async(WAIT, "the pane's connection to come back", || {
        share.direct.connection_state() == Some(ConnectionState::Direct)
    })
    .await;
}

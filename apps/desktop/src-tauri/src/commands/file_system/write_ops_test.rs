use super::*;
use cmdr_fs::app_path;
/// A share that holds new folders and files for `delay`, with `/docs/taken`
/// already there, registered under `volume_id`.
async fn register_slowly_creating_volume(volume_id: &str, delay: Duration) {
    use crate::file_system::volume::InMemoryVolume;
    use crate::test_support::SlowVolume;

    let inner = InMemoryVolume::new("Slow NAS");
    inner.create_directory(app_path!("/docs")).await.unwrap();
    inner.create_directory(app_path!("/docs/taken")).await.unwrap();
    get_volume_manager().register_if_absent(
        &cmdr_fs::testing::test_volume_id(volume_id),
        Arc::new(SlowVolume::creating_slowly(inner, delay)),
    );
}

/// An `on_settled` that hands the event to the test, and its receiver.
fn settle_channel() -> (
    impl FnOnce(MutationSettled) + Send + 'static,
    tokio::sync::oneshot::Receiver<MutationSettled>,
) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    (
        move |settled| {
            let _ = tx.send(settled);
        },
        rx,
    )
}

/// ERR-AREUV: a new folder on a busy share took 7–12 s, the dialog said it
/// timed out, and then the folder appeared. Past the deadline the reply is
/// "still running" and the settle says it landed.
#[tokio::test(start_paused = true)]
async fn a_slow_new_folder_replies_still_running_then_settles_landed() {
    use cmdr_operations::testing::MutationSettledOutcome;

    let volume_id = "smb-slow-mkdir-test";
    register_slowly_creating_volume(volume_id, Duration::from_secs(7)).await;
    let (on_settled, rx) = settle_channel();

    let reply = create_directory_replying(
        Some(volume_id.to_string()),
        "/docs".to_string(),
        "photos".to_string(),
        Initiator::User,
        on_settled,
    )
    .await;

    let Ok(MutationReply::StillRunning { pending_id, .. }) = reply else {
        panic!("a 7 s create is still running at the deadline, not refused: {reply:?}");
    };
    let settled = rx.await.expect("the create settles");
    assert_eq!(settled.pending_id, pending_id);
    assert!(matches!(settled.outcome, MutationSettledOutcome::Landed), "{settled:?}");
    let volume = get_volume_manager().get(volume_id).expect("registered");
    assert!(volume.exists(app_path!("/docs/photos")).await);
}

/// The other end a slow create can reach: the volume refuses once it answers,
/// and the settle carries that refusal typed, as an in-time reply would.
#[tokio::test(start_paused = true)]
async fn a_slow_new_file_the_volume_refuses_settles_with_the_typed_reason() {
    use cmdr_operations::testing::MutationSettledOutcome;

    let volume_id = "smb-slow-mkfile-refused-test";
    register_slowly_creating_volume(volume_id, Duration::from_secs(7)).await;
    let (on_settled, rx) = settle_channel();

    let reply = create_file_replying(
        Some(volume_id.to_string()),
        "/docs".to_string(),
        "taken".to_string(),
        Initiator::User,
        on_settled,
    )
    .await;

    assert!(matches!(reply, Ok(MutationReply::StillRunning { .. })), "{reply:?}");
    let settled = rx.await.expect("the create settles");
    assert!(
        matches!(
            &settled.outcome,
            MutationSettledOutcome::Refused {
                error: MutationError::AlreadyExists { name }
            } if name == "taken"
        ),
        "{settled:?}"
    );
}

/// A healthy create answers inside the deadline, and nothing settles later.
#[tokio::test(start_paused = true)]
async fn a_quick_new_folder_replies_done() {
    let volume_id = "smb-quick-mkdir-test";
    register_slowly_creating_volume(volume_id, Duration::from_millis(200)).await;
    let (on_settled, rx) = settle_channel();

    let reply = create_directory_replying(
        Some(volume_id.to_string()),
        "/docs".to_string(),
        "quick".to_string(),
        Initiator::User,
        on_settled,
    )
    .await;

    assert_eq!(reply.ok(), Some(MutationReply::Done));
    assert!(rx.await.is_err(), "an in-time reply never settles");
}

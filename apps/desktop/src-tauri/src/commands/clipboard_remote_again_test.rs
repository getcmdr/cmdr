//! A cut on a server, pasted on another, canceled, and pasted again (#2681), over the clipboard in memory of
//! the parent. The same cut of local files: `clipboard_paste_again_test.rs`.

use super::super::clipboard_local_cut_test::clipboard_paste_again_test::{one_by_one, with_the_apps_effects};
use super::*;

/// ⌘V, canceled at its first question. The paths it asked about, and whether it went through.
async fn paste(read: &ClipboardReadResult, dest: &VolumeId) -> (Vec<String>, bool) {
    let events = Arc::new(CollectorEventSink::new());
    let started = move_between_volumes_on(
        Ok(app_engine()),
        with_the_apps_effects(&events),
        test_volume_id(SFTP_ID),
        read.paths.clone(),
        dest.clone(),
        "/".to_string(),
        Some(VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Stop,
            pastes_cut: true,
            ..VolumeCopyConfig::default()
        }),
        Initiator::User,
    )
    .await
    .expect("the paste starts");
    let is_over = || !events.settled.lock_ignore_poison().is_empty();
    crate::test_support::wait_until_async(SETTLE_BUDGET, "the paste asks or ends", || {
        is_over() || !events.conflicts.lock_ignore_poison().is_empty()
    })
    .await;
    if !is_over() {
        app_engine().cancel_write_operation(&OperationId::from_wire(started.operation_id.as_str()), false);
        crate::test_support::wait_until_async(SETTLE_BUDGET, "the paste settles", is_over).await;
    }
    let conflicts = events.conflicts.lock_ignore_poison();
    let asked = conflicts.iter().map(|clash| clash.destination_path.clone()).collect();
    (asked, !events.complete.lock_ignore_poison().is_empty())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_servers_cut_pasted_again_asks_only_when_the_cut_is_a_new_one() {
    let _turn = TURN.lock().await;
    for new_cut in [false, true] {
        let (source, dest, dest_id) = volumes(InMemoryVolume::new("inbox"), "clip-dest-again").await;
        get_volume_manager().force_register(&test_volume_id(SFTP_ID), one_by_one(&source));
        get_volume_manager().force_register(&dest_id, one_by_one(&dest));
        dest.create_file(&at("/b.jpg"), b"theirs").await.expect("a clash");
        press(ClipboardIntent::Cut, &["a.jpg", "b.jpg"]).await;
        let read = paste_read(sftp(true)).await.expect("a read");
        let (asked, _) = paste(&read, &dest_id).await;
        assert!(asked.len() == 1 && asked[0].ends_with("b.jpg"), "{asked:?}");
        assert!(exists(&source, &row("a.jpg")).await && exists(&dest, "/a.jpg").await);
        dest.delete(&at("/b.jpg")).await.expect("it goes");
        if new_cut {
            press(ClipboardIntent::Cut, &["a.jpg", "b.jpg"]).await;
        }
        // The source is asked what stayed, and until then a paste asks the person.
        crate::test_support::wait_until_async(SETTLE_BUDGET, "it knows what stayed", || {
            let held = store::read_held().expect("the cut");
            clipboard::doubt_about_entry(Some((&EntryMark::of(&held.bytes), held.write_count))).is_none()
        })
        .await;
        let again = paste_read(sftp(true)).await.expect("a read");
        assert_eq!((again.is_cut, doubt(&again)), (true, None));

        let (asked, went_through) = paste(&again, &dest_id).await;

        if new_cut {
            assert!(asked.len() == 1 && asked[0].ends_with("a.jpg"), "❗ {asked:?}");
            assert!(exists(&source, &row("a.jpg")).await, "❗ the original stays");
        } else {
            assert!(asked.is_empty() && went_through, "❗ {asked:?}");
            for name in ["a.jpg", "b.jpg"] {
                assert!(!exists(&source, &row(name)).await, "❗ {name} is in one place");
                assert!(exists(&dest, &format!("/{name}")).await, "❗ {name}");
            }
        }
    }
}

/// ❗ Two pastes of one entry can run at once. Only the first goes on from the one before, or both would take
/// the same originals.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_one_paste_goes_on_from_the_last_one() {
    let _turn = TURN.lock().await;
    let (_source, _dest, _) = volumes(InMemoryVolume::new("inbox"), "clip-dest-again-both").await;
    press(ClipboardIntent::Cut, &["a.jpg", "b.jpg"]).await;
    let mark = EntryMark::of(&store::read_remote().expect("the cut"));
    let first = OperationId::from_wire("op-again-first");
    clipboard::note_last_paste(&mark, &first);
    let mut goes_on_from = Vec::new();
    for id in ["op-again-second", "op-again-third"] {
        let read = paste_read(sftp(true)).await.expect("a read");
        let sources: Vec<_> = read.paths.iter().map(|path| at(path)).collect();
        goes_on_from.push(clipboard::cut_paste::last_paste(&sources));
        assert!(clipboard::cut_paste::claim_for_operation(
            &OperationId::from_wire(id),
            &sources
        ));
    }
    assert_eq!(goes_on_from, [Some(first), None]);
}

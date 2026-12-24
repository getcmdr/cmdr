use super::super::super::staged_write::Replaces;
use super::super::merge_ctx::FileWindow;
use super::*;
use crate::event_sinks::CollectorEventSink;
use crate::testing::TestOperations;
use crate::types::VolumeCopyConfig;
use cmdr_fs::app_path;
use cmdr_fs::app_path::PathArithmetic;
use cmdr_fs::volume::InMemoryVolume;

/// An item bound for a number that's been handed out meets the pick, in the pick's own
/// spelling, whether or not its bytes are there yet. Two folders merge instead, and names
/// that differ in capitals, or sit in such folders, are the destination's to tell apart.
#[tokio::test]
async fn a_handed_out_name_is_met_like_an_entry_of_the_destination() {
    let claimed = ClaimedNames::default();
    assert!(claimed.claim_on_volume(app_path!("/album/a (1)"), true));
    assert!(claimed.claim_on_volume(app_path!("/album/\u{e9} (1).txt"), false));
    let meet = async |path: &AppPath, lands_as_a_folder| match met_at(&claimed, path, None, lands_as_a_folder).await {
        Met::OwnPick(pick) => Some((pick.path.wire().into_owned(), pick.is_directory)),
        Met::Theirs(seen) => {
            assert!(seen.is_none());
            None
        }
    };

    let file = Some(("/album/\u{e9} (1).txt".to_owned(), false));
    assert_eq!(meet(app_path!("/album/\u{e9} (1).txt"), false).await, file);
    assert_eq!(meet(app_path!("/album/e\u{301} (1).txt"), false).await, file);
    assert_eq!(meet(app_path!("/album/\u{e9} (1).txt"), true).await, file);
    let folder = Some(("/album/a (1)".to_owned(), true));
    assert_eq!(meet(app_path!("/album/a (1)"), false).await, folder);
    assert_eq!(meet(app_path!("/album/a (1)"), true).await, None);
    for free in ["/album/b (1)", "/album/A (1)", "/Album/a (1)"] {
        let free = AppPath::from_normalized(free).unwrap();
        assert_eq!(meet(free, false).await, None, "{free:?}");
    }

    claimed.give_back_on_volume(app_path!("/album/A (1)"));
    assert_eq!(meet(app_path!("/album/a (1)"), false).await, folder, "another name's");
    claimed.give_back_on_volume(app_path!("/album/a (1)"));
    assert_eq!(meet(app_path!("/album/a (1)"), false).await, None);
}

/// An entry the destination showed is the pick only under the pick's own spelling: a folder can
/// hold the person's `é (1).txt` in the other Unicode form beside it.
#[tokio::test]
async fn an_entry_in_another_form_beside_a_pick_is_the_persons() {
    let claimed = ClaimedNames::default();
    assert!(claimed.claim_on_volume(app_path!("/\u{e9} (1).txt"), false));
    for (path, own) in [("/\u{e9} (1).txt", true), ("/e\u{301} (1).txt", false)] {
        let path = AppPath::from_normalized(path).unwrap();
        let seen = FileEntry::new(path.file_name().unwrap().to_owned(), path.to_owned(), false, false);
        let met = met_at(&claimed, path, Some(seen), false).await;
        assert_eq!(matches!(met, Met::OwnPick(_)), own, "{path:?}");
    }
}

/// A merge child bound for a number this operation handed out never replaces, clears, or enters
/// what stands there, whatever the answer: by then it may be somebody else's.
#[tokio::test]
async fn a_child_at_a_handed_out_number_takes_nothing_that_stands_there() {
    let at = app_path!("/dst/a (1)");
    for their_folder in [false, true] {
        for incoming_folder in [false, true] {
            for policy in [
                ConflictResolution::Stop,
                ConflictResolution::Skip,
                ConflictResolution::Overwrite,
                ConflictResolution::OverwriteSmaller,
                ConflictResolution::OverwriteOlder,
                ConflictResolution::Rename,
            ] {
                let what = format!("their folder: {their_folder}, incoming: {incoming_folder}, {policy:?}");
                let engine = TestOperations::new();
                let state = Arc::new(engine.new_operation_state(std::time::Duration::ZERO));
                let dest: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("dest"));
                dest.create_directory(app_path!("/dst")).await.unwrap();
                if their_folder {
                    dest.create_directory(at).await.unwrap();
                } else {
                    dest.create_file(at, b"THEIRS").await.unwrap();
                }
                let events = CollectorEventSink::new();
                let config = VolumeCopyConfig {
                    conflict_resolution: policy,
                    ..VolumeCopyConfig::default()
                };
                let (latch, hints, displaced) = Default::default();
                let ctx = MergeCtx {
                    events: &events,
                    operation_id: "op",
                    config: &config,
                    state: &state,
                    apply_to_all: &latch,
                    source_hints: &hints,
                    window: FileWindow::serial(),
                    displaced: &displaced,
                    probe: None,
                    locked: None,
                    links: None,
                    batch: None,
                    root_was_there: true,
                };
                let pick = VolumePick {
                    path: at.to_owned(),
                    is_directory: false,
                };

                let resolved = resolve_own_pick(&ctx, app_path!("/src/a (1)"), incoming_folder, &dest, &pick).await;

                let lands_at = resolved.unwrap().map(|resolved| {
                    assert_eq!(resolved.replaces, Replaces::Nothing, "{what}");
                    assert!(resolved.displaced.is_none(), "{what}");
                    resolved.write_path
                });
                let expected = (policy == ConflictResolution::Rename).then(|| app_path!("/dst/a (2)").to_owned());
                assert_eq!(lands_at, expected, "{what}");
                assert!(events.conflicts.lock_ignore_poison().is_empty(), "{what}");
                assert_eq!(
                    dest.list_directory(app_path!("/dst"), None).await.unwrap().len(),
                    1,
                    "{what}"
                );
            }
        }
    }
}

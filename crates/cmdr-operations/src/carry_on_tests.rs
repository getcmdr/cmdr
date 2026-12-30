//! The one decision (`after`) and what surrounds it: the switch, the latch, and the list.

use std::sync::Arc;

use super::*;
use crate::state::WriteOperationState;
use crate::testing::TestOperations;

fn denied(path: &str) -> WriteOperationError {
    WriteOperationError::PermissionDenied {
        path: path.to_owned(),
        message: "no".into(),
        errno: None,
        refusal: crate::types::PermissionRefusal::Unclassified,
        refused_folder: None,
        side: None,
    }
}

fn item<'a>(path: &str, error: &'a WriteOperationError) -> FailedItem<'a> {
    FailedItem {
        path: path.to_owned(),
        is_folder: false,
        files: 1,
        is_uncounted: false,
        place: format!("/to{path}"),
        headed: None,
        error,
        source: SourceLook::NotAsked,
        at_its_place: AtItsPlace::Nothing,
    }
}

fn carrying_on() -> Arc<WriteOperationState> {
    let state = TestOperations::new().new_operation_state(std::time::Duration::ZERO);
    Arc::new(state.carrying_on())
}

/// ❗ What nothing in the app may change by accident: an engine carries on only when it's built to.
#[test]
fn an_engine_stops_at_a_failure_unless_it_is_built_to_carry_on() {
    let failure = denied("/a");
    let ordinary = TestOperations::new().new_operation_state(std::time::Duration::ZERO);
    let ordinary = ordinary.carrying_on_like_its_engine();
    assert!(!ordinary.goes_on_without(item("/a", &failure)));
    assert!(ordinary.carry_on.not_transferred().is_none());

    let engine = TestOperations::with(|b| b.carrying_on_past_failures());
    let state = engine.new_operation_state(std::time::Duration::ZERO);
    assert!(
        !state.goes_on_without(item("/a", &failure)),
        "an operation that didn't ask stops"
    );
    let state = engine.new_operation_state(std::time::Duration::ZERO);
    let state = state.carrying_on_like_its_engine();
    assert!(state.goes_on_without(item("/a", &failure)));
}

#[test]
fn the_list_is_capped_and_the_count_beside_it_is_the_real_one() {
    let state = carrying_on();
    let failure = denied("/a");
    for at in 0..NOT_TRANSFERRED_CAP + 7 {
        assert!(state.goes_on_without(item(&format!("/{at}"), &failure)));
    }
    let folder = FailedItem {
        is_folder: true,
        files: 40,
        ..item("/folder", &failure)
    };
    assert!(state.goes_on_without(folder));

    let list = state.carry_on.not_transferred().expect("a list");
    assert_eq!(list.items.len(), NOT_TRANSFERRED_CAP);
    assert_eq!(list.files, NOT_TRANSFERRED_CAP + 7 + 40);
    assert_eq!(list.items[0].path, "/0", "the first ones, in order");
    let reasons: Vec<_> = list.reasons.iter().map(|count| (count.reason, count.files)).collect();
    let denied = NotTransferredReason::PermissionDenied;
    assert_eq!(reasons, [(denied, list.files)], "❗ the ones past the cap too");
}

/// A file in a folder that then fails as a whole is that folder's, ❌ not one more. One beside it isn't.
#[test]
fn a_folder_that_fails_takes_along_what_failed_in_it() {
    let state = carrying_on();
    let failure = denied("/a");
    for path in ["/folder/a", "/folder/b/c", "/folder two/a"] {
        assert!(state.goes_on_without(item(path, &failure)));
    }
    let folder = |path: &str, files| FailedItem {
        is_folder: true,
        files,
        ..item(path, &failure)
    };
    // `files` is what its copy still held.
    assert!(state.goes_on_without(folder("/folder", 3)));
    assert!(state.goes_on_without(folder("/empty", 0)));

    let list = state.carry_on.not_transferred().expect("a list");
    let items: Vec<(&str, usize)> = list.items.iter().map(|item| (&*item.path, item.files)).collect();
    assert_eq!(items, [("/folder two/a", 1), ("/folder", 5), ("/empty", 1)]);
    assert_eq!(list.files, 7);
}

/// Past the cap too, where a file is counted and not listed: a folder whose every file had failed was
/// one more, on top of them.
#[test]
fn a_folder_takes_along_what_failed_in_it_past_the_cap_too() {
    let state = carrying_on();
    let failure = denied("/a");
    for at in 0..NOT_TRANSFERRED_CAP {
        assert!(state.goes_on_without(item(&format!("/{at}"), &failure)));
    }
    for path in ["/folder/a", "/folder/b/c", "/folder two/a"] {
        assert!(state.goes_on_without(item(path, &failure)));
    }
    let folder = FailedItem {
        is_folder: true,
        files: 0,
        ..item("/folder", &failure)
    };
    assert!(state.goes_on_without(folder));
    let list = state.carry_on.not_transferred().expect("a list");
    assert_eq!(list.items.len(), NOT_TRANSFERRED_CAP);
    assert_eq!(
        list.files,
        NOT_TRANSFERRED_CAP + 2 + 1,
        "the folder's two, and its neighbor's one"
    );
}

/// ❗ Nobody knows what's in a folder that wouldn't open, so neither that one nor a folder above it says
/// that its count is what it holds.
#[test]
fn a_folder_above_one_that_wouldnt_open_claims_no_count_either() {
    let state = carrying_on();
    state.carry_on.note_uncounted("/photos/closed".into());
    let failure = denied("/a");
    let folder = |path: &str| FailedItem {
        is_folder: true,
        files: 40,
        ..item(path, &failure)
    };
    for path in ["/photos", "/photos/closed", "/photos/closed two", "/other"] {
        assert!(state.goes_on_without(folder(path)));
    }
    let list = state.carry_on.not_transferred().expect("a list");
    let uncounted: Vec<&str> = (list.items.iter())
        .filter(|item| item.holds_uncounted)
        .map(|item| &*item.path)
        .collect();
    assert_eq!(uncounted, ["/photos", "/photos/closed"]);
}

/// ❗ The failure that ends an operation climbs out through folders and drivers that would each take
/// it, or a later one, for an item's own.
#[test]
fn once_a_failure_stopped_the_operation_no_other_is_carried_on_past() {
    let state = carrying_on();
    assert!(!state.goes_on_without(item(
        "/a",
        &WriteOperationError::DestinationFull { path: "/to/a".into() }
    )));
    assert!(!state.goes_on_without(item("/b", &denied("/b"))));
    assert!(state.carry_on.not_transferred().is_none());
}

/// A missing path is one item's only when somebody saw it gone from a folder that stands.
#[test]
fn a_missing_source_is_one_items_failure_only_when_its_folder_stands() {
    let missing = WriteOperationError::SourceNotFound { path: "/a".into() };
    for (source, goes_on) in [
        (SourceLook::OnlyTheItemLeft, true),
        (SourceLook::CantTell, false),
        (SourceLook::NotAsked, false),
    ] {
        let failed = FailedItem {
            source,
            ..item("/a", &missing)
        };
        assert_eq!(carrying_on().goes_on_without(failed), goes_on, "{source:?}");
    }
}

fn damaged(path: &str) -> WriteOperationError {
    WriteOperationError::SourceDamaged {
        path: path.to_owned(),
        message: "unread".into(),
    }
}

/// `path` couldn't be read, and its drive answered the look at it as `source`.
fn unread(state: &WriteOperationState, path: &str, source: SourceLook) -> bool {
    let error = damaged(path);
    state.goes_on_without(FailedItem {
        source,
        ..item(path, &error)
    })
}

/// ❗ A bad spot is one file's own only while the drive it's on still answers.
#[test]
fn a_file_that_cant_be_read_is_left_out_only_while_its_drive_answers() {
    for (source, goes_on) in [
        (SourceLook::BothAnswer, true),
        (SourceLook::OnlyTheItemLeft, false),
        (SourceLook::CantTell, false),
        (SourceLook::NotAsked, false),
    ] {
        assert_eq!(unread(&carrying_on(), "/a", source), goes_on, "{source:?}");
    }
}

/// ❗ Several in a row are a dying drive, whatever it answers a look with. Only a file read whole since
/// then says otherwise, ❌ not an empty one, nor one that may have been read before the spot was met.
#[test]
fn several_files_in_a_row_that_cant_be_read_stop_the_operation() {
    let state = carrying_on();
    let two = |state: &WriteOperationState| {
        assert!(unread(state, "/a", SourceLook::BothAnswer));
        assert!(unread(state, "/b", SourceLook::BothAnswer));
    };
    two(&state);
    let before = state.carry_on.before_a_read();
    state.carry_on.read_whole(before, 1);
    two(&state);
    assert!(!unread(&state, "/c", SourceLook::BothAnswer), "the third in a row");
    assert_eq!(state.carry_on.not_transferred().expect("a list").files, 4);

    let state = carrying_on();
    let before = state.carry_on.before_a_read();
    two(&state);
    state.carry_on.read_whole(before, 1);
    state.carry_on.read_whole(state.carry_on.before_a_read(), 0);
    assert!(!unread(&state, "/c", SourceLook::BothAnswer));
}

/// ❗ An item nobody can tell about ends the operation, though its error is one item's own: the look at it
/// was refused, say, once its server was back. Nor does anything go on once one has ended like that.
#[test]
fn an_item_in_doubt_stops_the_operation_whatever_its_error_says() {
    let refused = denied("/a");
    let state = carrying_on();
    state.carry_on.not_sure.may_have_landed(|| item("/b", &refused).place);
    assert!(state.goes_on_without(item("/a", &refused)), "it's another item's place");
    assert!(!state.goes_on_without(item("/b", &refused)));

    let state = carrying_on();
    state.carry_on.not_sure.list(crate::types::NotSureItem {
        path: "/b".into(),
        is_folder: false,
        place: "/to/b".into(),
    });
    assert!(!state.goes_on_without(item("/a", &refused)));
}

/// A failed Overwrite whose original isn't there is no ordinary failure.
#[test]
fn a_failed_overwrite_goes_on_only_while_the_original_stands() {
    let failure = denied("/a");
    let state = carrying_on();
    let failed = FailedItem {
        at_its_place: AtItsPlace::TheOriginal,
        ..item("/a", &failure)
    };
    assert!(state.goes_on_without(failed));
    assert!(state.carry_on.not_transferred().expect("a list").items[0].original_stands);

    let failed = FailedItem {
        at_its_place: AtItsPlace::OriginalMissing,
        ..item("/a", &failure)
    };
    assert!(!carrying_on().goes_on_without(failed));
}

#[test]
fn a_failure_inside_a_folder_that_took_a_files_place_stops_the_operation() {
    let failure = denied("/a");
    let at = |place: &str| {
        let state = carrying_on();
        state.carry_on.note_replaced("/to/photos".to_owned());
        state.goes_on_without(FailedItem {
            place: place.to_owned(),
            ..item("/a", &failure)
        })
    };
    assert!(!at("/to/photos/deep/a.txt"));
    assert!(!at("/to/photos"));
    assert!(
        at("/to/photos-2/a.txt"),
        "a neighbour with a longer name is no part of it"
    );
}

/// What a stopped operation's message has to name must not be lost behind a finished one.
#[test]
fn an_original_kept_aside_stops_the_operation() {
    let state = carrying_on();
    let kept = crate::types::RecoveredOriginal {
        path: "/to/a".into(),
        kept_at: "/to/.cmdr-temp-x".into(),
        reason: crate::types::KeptAsideReason::InUse,
    };
    state.kept_originals.lock_ignore_poison().push(kept);
    assert!(!state.goes_on_without(item("/a", &denied("/a"))));
}

/// Everything the decisions of 2026-12-22 name as the end of the whole job, and what nobody can tell.
#[test]
fn what_dooms_every_item_after_it_stops_the_operation() {
    use WriteOperationError as E;
    let path = || "/x".to_owned();
    let stops = [
        E::DestinationFull { path: path() },
        E::InsufficientSpace {
            required: 2,
            available: 1,
            volume_name: None,
        },
        E::ReadOnlyDevice {
            path: path(),
            device_name: None,
            side: crate::types::ReadOnlySide::Destination,
        },
        E::DestinationNotFound { path: path() },
        E::DestinationNotConnected { path: path() },
        E::SourceNotConnected { path: path() },
        E::SourceNoLongerConnected { path: path() },
        E::DeviceDisconnected {
            path: path(),
            side: None,
        },
        E::ServerConnectionLost {
            path: path(),
            volume_name: "nas".into(),
            gave_up_after_secs: Some(900),
        },
        E::ConnectionInterrupted { path: path() },
        E::WriteNotConfirmed { path: path() },
        E::MoveNotConfirmed {
            path: path(),
            errno: None,
            volume_name: None,
        },
        E::LandingNotRecorded { path: path() },
        E::SourceNotRemoved {
            path: path(),
            landed_at: path(),
            cause: Box::new(denied("/x")),
        },
        E::NewDataKeptAt {
            path: path(),
            kept_at: path(),
            message: "no".into(),
        },
        E::OriginalsKeptAside {
            cause: Box::new(denied("/x")),
            recovered: Vec::new(),
        },
        E::Cancelled { message: "no".into() },
        E::IoError {
            path: path(),
            message: "no".into(),
        },
    ];
    for error in stops {
        assert!(!carrying_on().goes_on_without(item("/a", &error)), "{error:?}");
    }
    let goes_on = [
        E::FileInUse { path: path() },
        E::FileLocked { path: path() },
        E::NameTooLong { path: path() },
        E::InvalidName {
            path: path(),
            message: "no".into(),
        },
        E::DestinationExists { path: path() },
        E::SourceChanged { path: path() },
        E::ArchiveEntryDamaged {
            path: path(),
            message: "no".into(),
        },
    ];
    for error in goes_on {
        assert!(carrying_on().goes_on_without(item("/a", &error)), "{error:?}");
    }
}

#[test]
fn a_canceled_operation_carries_on_past_nothing() {
    let state = carrying_on();
    state
        .request_stop(crate::operation_intent::StopRequest::KeepPartials)
        .ok();
    assert!(!state.goes_on_without(item("/a", &denied("/a"))));
}

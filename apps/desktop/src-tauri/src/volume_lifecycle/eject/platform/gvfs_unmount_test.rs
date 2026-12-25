use super::open_files::Unseen;
use super::*;
use std::cell::{Cell, RefCell};

const NOBODY: Option<ShareUse> = Some(ShareUse {
    pids: Vec::new(),
    unseen: Unseen::Nobody,
});

fn an_app() -> Option<ShareUse> {
    Some(ShareUse {
        pids: vec![4242],
        unseen: Unseen::Nobody,
    })
}

/// Unmounts a share the look at who uses it answers `used` for, where `gio` answers `gio` and the folder then reads as
/// `listed`, one answer per look (the last one repeats). Answers the outcome and whether `gio` ran.
fn unmount_where(
    force: bool,
    used: Option<ShareUse>,
    gio: ToolOutcome,
    listed: &[Option<bool>],
) -> (ToolOutcome, bool) {
    let gio_ran = Cell::new(false);
    let looks = RefCell::new(listed.iter());
    let last = listed.last().copied().flatten();
    let outcome = unmount_with(
        force,
        || used,
        || {
            gio_ran.set(true);
            gio
        },
        || looks.borrow_mut().next().copied().unwrap_or(last),
        |_| {},
    );
    (outcome, gio_ran.get())
}

#[test]
fn a_share_nobody_uses_is_unmounted() {
    let (outcome, _) = unmount_where(false, NOBODY, ToolOutcome::Succeeded, &[Some(false)]);
    assert_eq!(outcome, ToolOutcome::Succeeded);
}

/// ❗ `gio` would take it and say it worked, cutting the holder off mid-file.
#[test]
fn a_share_in_use_is_refused_without_asking_gio() {
    let (outcome, gio_ran) = unmount_where(false, an_app(), ToolOutcome::Succeeded, &[Some(false)]);
    assert!(!gio_ran, "the holder would lose what it's writing");
    assert!(
        matches!(outcome, ToolOutcome::Exited { code: Some(_), .. }),
        "got {outcome:?}"
    );
}

/// ❗ GVFS has a file open for somebody the walk through `/proc` can't see. Nobody to name is no
/// reason to cut them off.
#[test]
fn a_share_in_use_by_somebody_unseen_is_refused_too() {
    let used = ShareUse {
        pids: Vec::new(),
        unseen: Unseen::Somebody,
    };
    let (outcome, gio_ran) = unmount_where(false, Some(used), ToolOutcome::Succeeded, &[Some(false)]);
    assert!(!gio_ran, "the holder would lose what it's writing");
    assert!(
        matches!(outcome, ToolOutcome::Exited { code: Some(_), .. }),
        "got {outcome:?}"
    );
}

/// A machine that can't be asked would otherwise keep every share mounted for good.
#[test]
fn a_look_that_couldnt_tell_is_no_reason_to_refuse() {
    let couldnt_ask = ShareUse {
        pids: Vec::new(),
        unseen: Unseen::CouldntTell,
    };
    for used in [Some(couldnt_ask), None] {
        let (outcome, gio_ran) = unmount_where(false, used, ToolOutcome::Succeeded, &[Some(false)]);
        assert!(gio_ran);
        assert_eq!(outcome, ToolOutcome::Succeeded);
    }
}

#[test]
fn a_force_takes_a_share_in_use() {
    let (outcome, gio_ran) = unmount_where(true, an_app(), ToolOutcome::Succeeded, &[Some(false)]);
    assert!(gio_ran);
    assert_eq!(outcome, ToolOutcome::Succeeded);
}

#[test]
fn a_folder_that_lags_gio_is_waited_for() {
    let listed = [Some(true), Some(true), Some(false)];
    let (outcome, _) = unmount_where(false, NOBODY, ToolOutcome::Succeeded, &listed);
    assert_eq!(outcome, ToolOutcome::Succeeded);
}

/// ❗ Never "unmounted" while the share is still there, whatever `gio` said.
#[test]
fn a_share_still_listed_was_not_unmounted() {
    let (outcome, _) = unmount_where(false, NOBODY, ToolOutcome::Succeeded, &[Some(true)]);
    assert!(
        matches!(outcome, ToolOutcome::Exited { code: Some(_), .. }),
        "got {outcome:?}"
    );
}

#[test]
fn gio_is_believed_when_the_folder_cant_be_read() {
    let (outcome, _) = unmount_where(false, NOBODY, ToolOutcome::Succeeded, &[None]);
    assert_eq!(outcome, ToolOutcome::Succeeded);
}

#[test]
fn a_refusal_from_gio_comes_back_as_it_is() {
    let refusal = || ToolOutcome::Exited {
        code: Some(2),
        stderr: "gio: File system is busy".to_string(),
    };
    let (outcome, _) = unmount_where(false, NOBODY, refusal(), &[Some(true)]);
    assert_eq!(outcome, refusal());
}

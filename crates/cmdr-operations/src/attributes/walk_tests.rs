//! What a Change attributes walk reaches, what it writes, what it skips and why, and what it
//! journals, on the in-memory volume (`test_support.rs`).

use std::path::Path;

use cmdr_fs::metadata::{AttributeModelAnswer, AttributesUnavailable, BitChange, UserFlags};
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::volume::{AttributeWriteLie, Volume, VolumeError};

use cmdr_operation_log::types::NotRollbackableReason;

use super::AttributesInside::{Both, Files, Folders};
use super::test_support::*;
use crate::types::AttributeSkips;

const ALL_SKIPPED_NOTHING: Option<AttributeSkips> = None;

fn permission_denied(class: OsErrorClass) -> VolumeError {
    VolumeError::PermissionDenied {
        path: "/refused".into(),
        raw_os_error: class.host_code(),
    }
}

/// Whether this host numbers "not permitted" (Unix's `EPERM`), so a refusal carrying it
/// counts as not the owner. Windows numbers none: there the same refusal arrives with no
/// code and counts as no access (`skips.rs`).
fn host_numbers_eperm() -> bool {
    OsErrorClass::NotPermitted.host_code().is_some()
}

/// `/t` (755) holding `a.txt` (664), `sub/` (775), and `sub/b.txt` (660).
async fn tree(rig: &Rig) {
    rig.dir("/t", 0o755).await;
    rig.file("/t/a.txt", 0o664).await;
    rig.dir("/t/sub", 0o775).await;
    rig.file("/t/sub/b.txt", 0o660).await;
}

/// `g-w` on two files with different modes: each loses group write and keeps the rest of
/// its own mode, each journaled with its own before and after.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_flat_selection_changes_each_item_from_its_own_mode() {
    let rig = Rig::new();
    rig.file("/a.txt", 0o664).await;
    rig.file("/b.txt", 0o660).await;

    let ran = rig
        .run(&["/a.txt", "/b.txt"], config(mode_change(0o020, BitChange::Off), None))
        .await;

    assert_eq!((rig.mode("/a.txt").await, rig.mode("/b.txt").await), (0o644, 0o640));
    assert_eq!(
        rig.mode_rows(&ran.id),
        [("/a.txt".into(), 0o664, 0o644), ("/b.txt".into(), 0o660, 0o640)]
    );
    let complete = ran.complete();
    assert_eq!((complete.files_processed, complete.files_skipped), (2, 0));
    assert_eq!(complete.attribute_skips, ALL_SKIPPED_NOTHING);
}

/// Without "inside", a selected folder changes and nothing in it does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_selected_folder_alone_changes_only_itself() {
    let rig = Rig::new();
    tree(&rig).await;

    rig.run(&["/t"], config(mode_change(0o002, BitChange::On), None)).await;

    assert_eq!(rig.mode("/t").await, 0o757);
    assert_eq!(rig.mode("/t/a.txt").await, 0o664, "nothing inside changes");
}

/// "Inside: files" reaches every file at any depth, and no folder but the selected one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inside_files_reaches_nested_files_and_no_inner_folder() {
    let rig = Rig::new();
    tree(&rig).await;

    let ran = rig
        .run(&["/t"], config(mode_change(0o004, BitChange::Off), Some(Files)))
        .await;

    assert_eq!(rig.mode("/t").await, 0o751, "the selected folder always changes");
    assert_eq!(rig.mode("/t/a.txt").await, 0o660);
    assert_eq!(rig.mode("/t/sub/b.txt").await, 0o660, "already without it: no row");
    assert_eq!(rig.mode("/t/sub").await, 0o775, "an inner folder isn't a file");
    assert_eq!(ran.complete().files_processed, 3, "t, a.txt, sub/b.txt");
    assert_eq!(rig.rows(&ran.id).len(), 2, "an item already right journals nothing");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inside_folders_reaches_inner_folders_and_no_file() {
    let rig = Rig::new();
    tree(&rig).await;

    rig.run(&["/t"], config(mode_change(0o002, BitChange::On), Some(Folders)))
        .await;

    assert_eq!((rig.mode("/t").await, rig.mode("/t/sub").await), (0o757, 0o777));
    assert_eq!(
        (rig.mode("/t/a.txt").await, rig.mode("/t/sub/b.txt").await),
        (0o664, 0o660)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inside_both_reaches_everything() {
    let rig = Rig::new();
    tree(&rig).await;

    let ran = rig
        .run(&["/t"], config(mode_change(0o001, BitChange::On), Some(Both)))
        .await;

    assert_eq!((rig.mode("/t").await, rig.mode("/t/sub").await), (0o755, 0o775));
    assert_eq!(
        (rig.mode("/t/a.txt").await, rig.mode("/t/sub/b.txt").await),
        (0o665, 0o661)
    );
    assert_eq!(ran.complete().files_processed, 4);
}

/// Smart execute (`chmod X`): setting `x` lands on folders and on files that already have
/// some `x`, never on a plain file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn smart_execute_sets_x_on_folders_and_already_executable_files_only() {
    let rig = Rig::new();
    rig.dir("/t", 0o700).await;
    rig.file("/t/plain.txt", 0o644).await;
    rig.file("/t/tool.sh", 0o744).await;

    let change = mode_change(0o011, BitChange::On).with_smart_execute(true);
    rig.run(&["/t"], config(change, Some(Both))).await;

    assert_eq!(rig.mode("/t").await, 0o711);
    assert_eq!(rig.mode("/t/plain.txt").await, 0o644);
    assert_eq!(rig.mode("/t/tool.sh").await, 0o755);
}

/// A link inside is counted and never followed: its target, outside the selection, keeps
/// its mode.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_inside_is_skipped_and_its_target_untouched() {
    let rig = Rig::new();
    rig.dir("/t", 0o755).await;
    rig.file("/outside.txt", 0o600).await;
    rig.store
        .create_symlink(&app("/t/link"), Path::new("/outside.txt"))
        .await
        .expect("a link");

    let ran = rig
        .run(&["/t"], config(mode_change(0o044, BitChange::On), Some(Both)))
        .await;

    assert_eq!(rig.mode("/outside.txt").await, 0o600);
    assert_eq!(ran.complete().attribute_skips.map(|s| s.link), Some(1));
}

/// A selected link is skipped too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_selected_link_is_skipped() {
    let rig = Rig::new();
    rig.file("/target.txt", 0o600).await;
    rig.store
        .create_symlink(&app("/link"), Path::new("/target.txt"))
        .await
        .expect("a link");

    let ran = rig
        .run(&["/link"], config(mode_change(0o044, BitChange::On), None))
        .await;

    assert_eq!(rig.mode("/target.txt").await, 0o600);
    assert_eq!(ran.complete().attribute_skips.map(|s| s.link), Some(1));
    assert!(rig.rows(&ran.id).is_empty());
}

/// A link to a folder that a listing reports AS a folder (Samba, #613) is asked what it
/// is, and never descended.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_listed_as_a_folder_is_never_descended() {
    let rig = Rig::over(store(), TestVolume::hiding_links);
    rig.dir("/t", 0o755).await;
    rig.dir("/elsewhere", 0o755).await;
    rig.file("/elsewhere/kept.txt", 0o600).await;
    rig.store
        .create_symlink(&app("/t/link"), Path::new("/elsewhere"))
        .await
        .expect("a link");

    let ran = rig
        .run(&["/t"], config(mode_change(0o044, BitChange::On), Some(Both)))
        .await;

    assert_eq!(
        rig.mode("/elsewhere/kept.txt").await,
        0o600,
        "never reached through the link"
    );
    assert_eq!(ran.complete().attribute_skips.map(|s| s.link), Some(1));
}

/// A refusal is one counted skip, typed by its errno and the item's state; the rest
/// changes and the operation completes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_refusal_is_a_typed_skip_and_the_rest_changes() {
    let rig = Rig::new();
    rig.dir("/t", 0o755).await;
    for name in ["mine", "theirs", "closed", "locked", "ro"] {
        rig.file(&format!("/t/{name}.txt"), 0o644).await;
    }
    let store = &rig.store;
    store.set_attribute_write_lie(
        Path::new("/t/theirs.txt"),
        AttributeWriteLie::Refuse(permission_denied(OsErrorClass::NotPermitted)),
    );
    store.set_attribute_write_lie(
        Path::new("/t/closed.txt"),
        AttributeWriteLie::Refuse(permission_denied(OsErrorClass::AccessDenied)),
    );
    let mut locked = store.read_attributes(&app("/t/locked.txt")).await.expect("readable");
    locked.flags = UserFlags::LOCKED;
    store
        .write_attributes(&app("/t/locked.txt"), &locked)
        .await
        .expect("locks");
    store.set_attribute_write_lie(
        Path::new("/t/locked.txt"),
        AttributeWriteLie::Refuse(permission_denied(OsErrorClass::NotPermitted)),
    );
    store.set_attribute_write_lie(
        Path::new("/t/ro.txt"),
        AttributeWriteLie::Refuse(VolumeError::ReadOnly("/t/ro.txt".into())),
    );

    let ran = rig
        .run(&["/t"], config(mode_change(0o020, BitChange::On), Some(Files)))
        .await;

    assert_eq!(rig.mode("/t/mine.txt").await, 0o664);
    let complete = ran.complete();
    let (not_owner, no_access) = if host_numbers_eperm() { (1, 1) } else { (0, 2) };
    assert_eq!(
        complete.attribute_skips,
        Some(AttributeSkips {
            not_owner,
            no_access,
            locked: 1,
            read_only_volume: 1,
            ..AttributeSkips::default()
        })
    );
    assert_eq!((complete.files_processed, complete.files_skipped), (6, 4));
    assert_eq!(
        rig.mode_rows(&ran.id)
            .iter()
            .map(|(p, ..)| p.as_str())
            .collect::<Vec<_>>(),
        ["/t/mine.txt", "/t"],
        "only what changed is journaled"
    );
}

/// A write refused midway that couldn't put its first step back reports what it left, and
/// that is journaled (so the undo can put it back) as well as counted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_refused_midway_journals_what_it_left() {
    let rig = Rig::new();
    rig.file("/a.txt", 0o644).await;
    rig.store.set_attribute_write_lie(
        Path::new("/a.txt"),
        AttributeWriteLie::RefuseAfterTheMode(permission_denied(OsErrorClass::NotPermitted)),
    );

    let change = mode_change(0o020, BitChange::On).with_flags(UserFlags::HIDDEN, BitChange::On);
    let ran = rig.run(&["/a.txt"], config(change, None)).await;

    assert_eq!(rig.mode_rows(&ran.id), [("/a.txt".into(), 0o644, 0o664)]);
    let skips = ran.complete().attribute_skips.expect("one skip");
    let counted = if host_numbers_eperm() {
        skips.not_owner
    } else {
        skips.no_access
    };
    assert_eq!(counted, 1, "{skips:?}");
}

/// A filesystem that keeps less than asked (a kernel dropping setgid): the row holds what
/// resulted, and the item counts as not fully applied.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_write_that_lands_short_journals_the_result_and_says_so() {
    let rig = Rig::new();
    rig.file("/a.txt", 0o644).await;
    rig.store
        .set_attribute_write_lie(Path::new("/a.txt"), AttributeWriteLie::DropsModeBits(0o2000));

    let ran = rig
        .run(&["/a.txt"], config(mode_change(0o2020, BitChange::On), None))
        .await;

    assert_eq!(rig.mode_rows(&ran.id), [("/a.txt".into(), 0o644, 0o664)]);
    let complete = ran.complete();
    assert_eq!(complete.attribute_skips.map(|s| s.not_fully_applied), Some(1));
    assert_eq!(complete.files_skipped, 0, "it changed: it isn't left as it was");
}

/// A change every item already wears journals nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_nothing_needs_journals_nothing() {
    let rig = Rig::new();
    tree(&rig).await;

    let ran = rig
        .run(&["/t"], config(mode_change(0o400, BitChange::On), Some(Both)))
        .await;

    assert!(rig.rows(&ran.id).is_empty());
    assert_eq!(ran.complete().files_processed, 4);
    let reason = rig.op_row(&ran.id).not_rollbackable_reason;
    assert_eq!(reason, Some(NotRollbackableReason::NothingToUndo));
}

/// An item replaced between the scan and its write (another node under the same name) is
/// left alone, counted as vanished.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_swapped_after_the_scan_is_skipped() {
    let rig = Rig::new();
    rig.dir("/t", 0o755).await;
    rig.file("/t/a.txt", 0o644).await;
    rig.file("/t/b.txt", 0o644).await;
    rig.volume.swap_after_listing("/t", "/t/a.txt");

    let ran = rig
        .run(&["/t"], config(mode_change(0o020, BitChange::On), Some(Files)))
        .await;

    assert_eq!(
        rig.mode_rows(&ran.id)
            .iter()
            .map(|(p, ..)| p.as_str())
            .collect::<Vec<_>>(),
        ["/t/b.txt", "/t"],
        "the stranger under a.txt's name is never written"
    );
    assert_eq!(rig.mode("/t/b.txt").await, 0o664);
    assert_eq!(ran.complete().attribute_skips.map(|s| s.vanished), Some(1));
}

/// A folder inside on a filesystem where nothing can change (a FAT stick mounted there) is
/// counted and never entered.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_subtree_where_nothing_can_change_is_counted_and_left() {
    let store = store().with_attribute_model_under(
        "/t/stick",
        AttributeModelAnswer::Unavailable(AttributesUnavailable::NoPermissionsOnThisFilesystem),
    );
    let rig = Rig::over(store, |volume| volume);
    rig.dir("/t", 0o755).await;
    rig.file("/t/a.txt", 0o644).await;
    rig.store.create_directory(&app("/t/stick")).await.expect("a folder");
    rig.file_as_made("/t/stick/b.txt").await;
    let made = rig.mode("/t/stick/b.txt").await;

    let ran = rig
        .run(&["/t"], config(mode_change(0o020, BitChange::On), Some(Files)))
        .await;

    assert_eq!(rig.mode("/t/a.txt").await, 0o664);
    assert_eq!(rig.mode("/t/stick/b.txt").await, made);
    assert_eq!(ran.complete().attribute_skips.map(|s| s.unavailable), Some(1));
}

/// A folder inside that leads onto another drive or server (an SMB share's DFS link) is a
/// wall: counted as another drive and never entered, so nothing there changes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_leading_to_another_drive_is_counted_and_never_entered() {
    let rig = Rig::over(store().with_another_drive_at("/t/link"), |volume| volume);
    rig.dir("/t", 0o755).await;
    rig.file("/t/a.txt", 0o644).await;
    rig.dir("/t/link", 0o755).await;
    rig.file("/t/link/far.txt", 0o644).await;

    let ran = rig
        .run(&["/t"], config(mode_change(0o020, BitChange::On), Some(Both)))
        .await;

    assert_eq!(rig.mode("/t/a.txt").await, 0o664);
    assert_eq!(rig.mode("/t/link").await, 0o755, "the wall itself stays as it was");
    assert_eq!(
        rig.mode("/t/link/far.txt").await,
        0o644,
        "and nothing behind it changes"
    );
    assert_eq!(ran.complete().attribute_skips.map(|s| s.other_drive), Some(1));
}

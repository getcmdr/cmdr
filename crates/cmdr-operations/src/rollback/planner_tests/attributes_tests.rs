//! Undoing an attributes change puts each item's prior mode, flags, and DOS attributes
//! back exactly, leaves alone an item changed since or gone, and restores folders in the
//! order that never strands their contents (`crates/cmdr-operation-log/DETAILS.md` § "An
//! attributes change restores the exact prior state").

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, PathArithmetic};
use cmdr_fs::metadata::{
    AttributeRefusal, AttributeState, AttributeValues, AttributeWriteError, AttributesChange, DosAttributes, UserFlags,
};
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeError};
use cmdr_operation_log::rollback::RollbackRefusal;
use cmdr_operation_log::types::{EntryType, ItemOutcome, OpKind, RollbackState, RowRole, SkipReason};
use cmdr_operation_log::writer::JournalItem;

use super::test_support::*;

fn values(mode: u32, flags: UserFlags) -> AttributeValues {
    AttributeValues {
        mode: Some(mode),
        flags,
        dos: DosAttributes::NONE,
    }
}

/// The row an attributes change records for `path`: the item itself, no dest, its values
/// before and after.
fn changed(
    seq: i64,
    entry_type: EntryType,
    path: &str,
    before: AttributeValues,
    after: AttributeValues,
) -> JournalItem {
    let (dir, name) = split(path);
    JournalItem {
        seq,
        entry_type,
        row_role: RowRole::RollbackUnit,
        source_volume_id: "v".to_string(),
        source_dir: dir,
        source_name: name,
        dest_volume_id: None,
        dest_dir: None,
        dest_name: None,
        size: None,
        mtime: None,
        outcome: ItemOutcome::Done,
        overwrote: false,
        dest_identity: None,
        tags: None,
        attributes: Some(AttributesChange { before, after }),
        source_mtime: None,
    }
}

fn file_changed(seq: i64, path: &str, before: u32, after: u32) -> JournalItem {
    changed(
        seq,
        EntryType::File,
        path,
        values(before, UserFlags::NONE),
        values(after, UserFlags::NONE),
    )
}

fn app(path: &str) -> &AppPath {
    AppPath::from_normalized(path).expect("a canonical path")
}

async fn attributes_of(volume: &dyn Volume, path: &str) -> AttributeValues {
    volume.read_attributes(app(path)).await.expect("readable").values()
}

async fn set(volume: &dyn Volume, path: &str, to: AttributeValues) {
    let current = volume.read_attributes(app(path)).await.expect("readable");
    volume
        .write_attributes(app(path), &current.with_values(to))
        .await
        .expect("lands");
}

/// Two files, `g-w` applied: `664 → 644` and `660 → 640`, both still reading what the
/// change left.
async fn changed_pair(rig: &Rig) -> Arc<InMemoryVolume> {
    let v = Arc::new(InMemoryVolume::new("V"));
    put(&v, "/a.txt", b"x").await;
    put(&v, "/b.txt", b"x").await;
    set(v.as_ref(), "/a.txt", values(0o644, UserFlags::NONE)).await;
    set(v.as_ref(), "/b.txt", values(0o640, UserFlags::NONE)).await;
    rig.register("v", v.clone());
    rig.seed(
        "op",
        OpKind::Attributes,
        "v",
        None,
        RollbackState::Rollbackable,
        vec![
            file_changed(0, "/a.txt", 0o664, 0o644),
            file_changed(1, "/b.txt", 0o660, 0o640),
        ],
    );
    v
}

#[tokio::test]
async fn undoing_an_attributes_change_restores_every_items_prior_values_exactly() {
    let rig = Rig::new();
    let v = changed_pair(&rig).await;

    let report = rig.rollback("op").await;

    assert_eq!((report.reversed, report.skipped), (2, 0), "{report:?}");
    assert_eq!(report.final_state, RollbackState::RolledBack);
    assert_eq!(
        attributes_of(v.as_ref(), "/a.txt").await,
        values(0o664, UserFlags::NONE)
    );
    assert_eq!(
        attributes_of(v.as_ref(), "/b.txt").await,
        values(0o660, UserFlags::NONE),
        "each file gets its own mode back, so the two keep their difference"
    );
    assert_eq!(rig.read_op("inv-1").kind, OpKind::Attributes);
}

#[tokio::test]
async fn an_item_changed_since_keeps_its_new_attributes() {
    let rig = Rig::new();
    let v = changed_pair(&rig).await;
    set(v.as_ref(), "/b.txt", values(0o600, UserFlags::NONE)).await;

    let report = rig.rollback("op").await;

    assert_eq!((report.reversed, report.skipped), (1, 1), "{report:?}");
    assert_eq!(report.skips[0].reason, SkipReason::Drift);
    assert_eq!(report.final_state, RollbackState::PartiallyRolledBack);
    assert_eq!(
        attributes_of(v.as_ref(), "/b.txt").await,
        values(0o600, UserFlags::NONE),
        "left alone"
    );
}

/// The check covers every class the row records, not only the mode: a file someone locked
/// since reads something the change didn't leave.
#[tokio::test]
async fn a_flag_changed_since_is_drift_too() {
    let rig = Rig::new();
    let v = changed_pair(&rig).await;
    set(v.as_ref(), "/a.txt", values(0o644, UserFlags::LOCKED)).await;

    let report = rig.rollback("op").await;

    assert_eq!((report.reversed, report.skipped), (1, 1), "{report:?}");
    assert_eq!(report.skips[0].reason, SkipReason::Drift);
    assert_eq!(
        attributes_of(v.as_ref(), "/a.txt").await,
        values(0o644, UserFlags::LOCKED)
    );
}

#[tokio::test]
async fn an_item_gone_since_is_a_skip_never_a_restore() {
    let rig = Rig::new();
    let v = changed_pair(&rig).await;
    v.delete(app("/b.txt")).await.expect("delete");

    let report = rig.rollback("op").await;

    assert_eq!((report.reversed, report.skipped), (1, 1), "{report:?}");
    assert_eq!(report.skips[0].reason, SkipReason::Vanished);
    assert_eq!(report.final_state, RollbackState::PartiallyRolledBack);
}

#[tokio::test]
async fn an_item_already_back_to_its_prior_values_counts_as_reversed() {
    let rig = Rig::new();
    let v = changed_pair(&rig).await;
    set(v.as_ref(), "/a.txt", values(0o664, UserFlags::NONE)).await;

    let report = rig.rollback("op").await;

    assert_eq!((report.reversed, report.skipped), (2, 0), "{report:?}");
    assert_eq!(report.final_state, RollbackState::RolledBack);
}

/// A folder now where the change saw a file (or the reverse) isn't the item it changed,
/// whatever it reads.
#[tokio::test]
async fn a_folder_where_the_change_saw_a_file_is_drift() {
    let rig = Rig::new();
    let v = changed_pair(&rig).await;
    v.delete(app("/b.txt")).await.expect("delete");
    mkdir(&v, "/b.txt").await;
    set(v.as_ref(), "/b.txt", values(0o640, UserFlags::NONE)).await;

    let report = rig.rollback("op").await;

    assert_eq!((report.reversed, report.skipped), (1, 1), "{report:?}");
    assert_eq!(report.skips[0].reason, SkipReason::Drift);
    assert_eq!(
        attributes_of(v.as_ref(), "/b.txt").await,
        values(0o640, UserFlags::NONE)
    );
}

#[tokio::test]
async fn a_row_without_its_values_is_never_acted_on() {
    let rig = Rig::new();
    let v = Arc::new(InMemoryVolume::new("V"));
    put(&v, "/a.txt", b"x").await;
    set(v.as_ref(), "/a.txt", values(0o644, UserFlags::NONE)).await;
    rig.register("v", v.clone());
    let row = JournalItem {
        attributes: None,
        source_mtime: None,
        ..file_changed(0, "/a.txt", 0o664, 0o644)
    };
    rig.seed(
        "op",
        OpKind::Attributes,
        "v",
        None,
        RollbackState::Rollbackable,
        vec![row],
    );

    let report = rig.rollback("op").await;

    assert_eq!((report.reversed, report.skipped), (0, 1), "{report:?}");
    assert_eq!(report.skips[0].reason, SkipReason::Failed);
    assert_eq!(
        attributes_of(v.as_ref(), "/a.txt").await,
        values(0o644, UserFlags::NONE),
        "untouched"
    );
}

/// A Locked file whose mode changed: the undo lands the prior mode and keeps the lock. The
/// step order (unlock, chmod, relock) is the volume's, pinned by `cmdr-fs`'
/// `attribute_steps` cells; this pins that the undo asks for the whole prior state at once.
#[tokio::test]
async fn a_locked_files_undo_lands_its_prior_mode_and_keeps_it_locked() {
    let rig = Rig::new();
    let v = Arc::new(InMemoryVolume::new("V"));
    put(&v, "/locked.txt", b"x").await;
    set(v.as_ref(), "/locked.txt", values(0o600, UserFlags::LOCKED)).await;
    rig.register("v", v.clone());
    let row = changed(
        0,
        EntryType::File,
        "/locked.txt",
        values(0o644, UserFlags::LOCKED),
        values(0o600, UserFlags::LOCKED),
    );
    rig.seed(
        "op",
        OpKind::Attributes,
        "v",
        None,
        RollbackState::Rollbackable,
        vec![row],
    );

    let report = rig.rollback("op").await;

    assert_eq!((report.reversed, report.skipped), (1, 0), "{report:?}");
    assert_eq!(
        attributes_of(v.as_ref(), "/locked.txt").await,
        values(0o644, UserFlags::LOCKED)
    );
}

#[tokio::test]
async fn the_undo_of_an_attributes_change_is_never_rolled_back() {
    let rig = Rig::new();
    let v = changed_pair(&rig).await;
    rig.rollback("op").await;
    let undo_rows = rig.read_items("inv-1");
    assert_eq!(
        undo_rows[0].attributes,
        Some(AttributesChange {
            before: values(0o640, UserFlags::NONE),
            after: values(0o660, UserFlags::NONE),
        }),
        "the undo's own row records what it wrote over what it found"
    );

    assert_eq!(rig.refusal_of("inv-1"), RollbackRefusal::IsARollback);

    assert_eq!(rig.read_items("inv-1"), undo_rows, "the undo's rows are untouched");
    assert_eq!(
        attributes_of(v.as_ref(), "/a.txt").await,
        values(0o664, UserFlags::NONE)
    );
}

// ── Access order ─────────────────────────────────────────────────────────────

/// `InMemoryVolume` with a folder's access enforced the way a POSIX kernel does for a
/// non-root owner: an item can be read or changed only while every folder above it grants
/// its owner execute (`x`). Without this, any order "works" in the store.
struct AccessChecked {
    inner: Arc<InMemoryVolume>,
}

impl AccessChecked {
    async fn reachable(&self, path: &AppPath) -> Result<(), VolumeError> {
        let mut folder = path.parent();
        while let Some(dir) = folder {
            if dir.is_root() {
                break;
            }
            let mode = self.inner.read_attributes(dir).await?.mode.unwrap_or(0);
            if mode & 0o100 == 0 {
                return Err(VolumeError::PermissionDenied {
                    path: path.as_str().to_owned(),
                    raw_os_error: Some(13),
                });
            }
            folder = dir.parent();
        }
        Ok(())
    }
}

crate::forward_volume_methods!(impl Volume for AccessChecked, inner => every_other_method {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn read_attributes<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<AttributeState, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            self.reachable(path).await?;
            self.inner.read_attributes(path).await
        })
    }

    fn write_attributes<'a>(
        &'a self,
        path: &'a AppPath,
        target: &'a AttributeState,
    ) -> Pin<Box<dyn Future<Output = Result<AttributeState, AttributeWriteError>> + Send + 'a>> {
        Box::pin(async move {
            self.reachable(path)
                .await
                .map_err(|e| AttributeWriteError::untouched(AttributeRefusal::Volume(e)))?;
            self.inner.write_attributes(path, target).await
        })
    }
});

/// `/tree` with two files in it, everything at `mode` (the folder last, so the files are
/// reachable while they're set).
async fn tree_at(file_mode: u32, folder_mode: u32) -> Arc<InMemoryVolume> {
    let v = Arc::new(InMemoryVolume::new("V"));
    mkdir(&v, "/tree").await;
    put(&v, "/tree/a.txt", b"x").await;
    put(&v, "/tree/b.txt", b"x").await;
    for file in ["/tree/a.txt", "/tree/b.txt"] {
        set(v.as_ref(), file, values(file_mode, UserFlags::NONE)).await;
    }
    set(v.as_ref(), "/tree", values(folder_mode, UserFlags::NONE)).await;
    v
}

fn register_checked(rig: &Rig, v: &Arc<InMemoryVolume>) {
    rig.vm
        .register("v", Arc::new(AccessChecked { inner: Arc::clone(v) }) as Arc<dyn Volume>);
}

/// The order the undo acted in: its own rows, by `seq`.
fn undo_order(rig: &Rig) -> Vec<String> {
    rig.read_items("inv-1").into_iter().map(|row| row.source_name).collect()
}

/// `go-rwx` then `u-rwx` on a tree: the forward walk wrote the files first and REVOKED the
/// folder last (`755 → 000`), journaling in that order. The undo must give the folder its
/// access back BEFORE its files, or it can't reach them. ❗ Folders stay in the `seq DESC`
/// stream; held back for the end like a copy's created folders, this run skips both files.
#[tokio::test]
async fn a_folder_whose_change_revoked_access_gets_it_back_before_its_contents() {
    let rig = Rig::new();
    let v = tree_at(0o000, 0o000).await;
    register_checked(&rig, &v);
    let folder = |seq| {
        changed(
            seq,
            EntryType::Dir,
            "/tree",
            values(0o755, UserFlags::NONE),
            values(0o000, UserFlags::NONE),
        )
    };
    rig.seed(
        "op",
        OpKind::Attributes,
        "v",
        None,
        RollbackState::Rollbackable,
        vec![
            file_changed(0, "/tree/a.txt", 0o644, 0o000),
            file_changed(1, "/tree/b.txt", 0o644, 0o000),
            folder(2),
        ],
    );

    let report = rig.rollback("op").await;

    assert_eq!((report.reversed, report.skipped), (3, 0), "{report:?}");
    assert_eq!(undo_order(&rig), ["tree", "b.txt", "a.txt"]);
    assert_eq!(attributes_of(v.as_ref(), "/tree").await, values(0o755, UserFlags::NONE));
    assert_eq!(
        attributes_of(v.as_ref(), "/tree/a.txt").await,
        values(0o644, UserFlags::NONE)
    );
}

/// `u+rwx` on a `000` tree: the forward walk GRANTED the folder access first (`000 → 755`),
/// then changed what it could now list. The undo revokes it again only AFTER its files, or
/// it locks itself out of them.
#[tokio::test]
async fn a_folder_whose_change_granted_access_loses_it_after_its_contents() {
    let rig = Rig::new();
    let v = tree_at(0o700, 0o755).await;
    register_checked(&rig, &v);
    rig.seed(
        "op",
        OpKind::Attributes,
        "v",
        None,
        RollbackState::Rollbackable,
        vec![
            changed(
                0,
                EntryType::Dir,
                "/tree",
                values(0o000, UserFlags::NONE),
                values(0o755, UserFlags::NONE),
            ),
            file_changed(1, "/tree/a.txt", 0o000, 0o700),
            file_changed(2, "/tree/b.txt", 0o000, 0o700),
        ],
    );

    let report = rig.rollback("op").await;

    assert_eq!((report.reversed, report.skipped), (3, 0), "{report:?}");
    assert_eq!(undo_order(&rig), ["b.txt", "a.txt", "tree"]);
    assert_eq!(attributes_of(v.as_ref(), "/tree").await, values(0o000, UserFlags::NONE));
    assert_eq!(
        attributes_of(v.as_ref(), "/tree/b.txt").await,
        values(0o000, UserFlags::NONE)
    );
}

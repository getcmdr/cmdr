//! An undo journals the names it acted on as themselves (#1831): its own rows are written after
//! the escape mark, so they read `Live`, and a name that isn't Unicode text (`caf\xE9.txt`, a
//! byte escape) or one holding a literal escape-range code point (U+10FEE9, its four byte
//! escapes) must read back as the very path the undo touched. They used to be written as the
//! literal text: the first as its U+FFFD look-alike, the second as the code point a live
//! reading turns into the byte `E9`, so the undo's history named other files.
//!
//! A rollback of a rollback is refused by design (`redo_tests.rs`), so the round trip is the
//! one every reader of the undo's rows takes: the typed reading, through the escape mark.

use std::sync::Arc;

use super::test_support::*;
use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppNameBuf, AppPath, AppPathBuf, Namer, PathArithmetic};
use cmdr_fs::volume::InMemoryVolume;
use cmdr_operation_log::store::{open_read_connection, read_typed_rollback_units};
use cmdr_operation_log::types::{OpKind, OperationId, RollbackState};

#[tokio::test]
async fn an_undo_journals_a_name_that_needs_an_escape_as_itself() {
    for name in [
        AppNameBuf::from_native_bytes(b"caf\xE9.txt").expect("a name that isn't Unicode text"),
        AppNameBuf::from_native_text("x\u{10FEE9}.txt", Namer::Bytes).expect("a literal escape-range name"),
    ] {
        // The in-memory volume's `/` root is a POSIX path on every host, which `from_wire` (the
        // host's grammar) refuses on Windows by design, so the folders are literals.
        let at = |dir: &AppPath| -> AppPathBuf { dir.join(&name).expect("a path") };
        let (from, to) = (at(app_path!("/src")), at(app_path!("/dst")));
        let rig = Rig::new();
        let v = Arc::new(InMemoryVolume::new("V"));
        put(&v, &to.wire(), b"data").await;
        rig.register("v", v.clone());
        rig.seed(
            "op",
            OpKind::Move,
            "v",
            Some("v"),
            RollbackState::Rollbackable,
            vec![file_unit(0, "v", &from.wire(), "v", &to.wire(), 4)],
        );

        let undo = rig.rollback_as("op", "undo").await;
        assert_eq!(undo.final_state, RollbackState::RolledBack, "{name:?}: {undo:?}");
        assert!(exists(&v, &from.wire()).await, "{name:?}: back under its own name");
        assert!(!exists(&v, &to.wire()).await, "{name:?}: and gone from where it was");

        let conn = open_read_connection(rig.writer.db_path()).expect("read conn");
        let rows =
            read_typed_rollback_units(&conn, &OperationId::from_wire("undo"), i64::MAX, 100).expect("the undo's rows");
        let acted_on: Vec<AppPathBuf> = rows.into_iter().map(|unit| unit.source_path).collect();
        assert_eq!(
            acted_on,
            vec![to.clone()],
            "{name:?}: the undo's row names the file it moved"
        );
    }
}

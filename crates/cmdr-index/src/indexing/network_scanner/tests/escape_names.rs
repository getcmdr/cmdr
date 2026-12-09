//! A listed name holding an escape-range code point (U+10FEFF here) walks like any other,
//! on every walk: the fresh scan and the reconcile list the folder by its row's name, which
//! the backend spelled through its own alphabet and decodes back (#1310), so it lists what its
//! row names. The server's literal text read as app spelling instead is a live escape for the
//! byte `0xFF`, which no backend lists, so the folder's subtree went unindexed (#1355). The cover walk's cell is in
//! `lifecycle/cover/network_tests.rs`, next to its harness.

use super::*;
use crate::indexing::network_scanner::bytes_named_volume::{BytesNamedVolume, spelled};

/// The folder's name as the server lists it: a literal U+10FEFF.
const LISTED: &str = "x\u{10FEFF}";

/// [`LISTED`] as its row carries it, the server's alphabet's spelling, and the index's key.
fn row() -> String {
    spelled(LISTED)
}

/// `/LISTED/inside.txt` and `/LISTED/deeper/below.txt`, spelled as their rows carry them,
/// so the walk has to go through the folder twice (its row, then a folder under it).
fn escape_tree() -> Vec<FileEntry> {
    vec![
        entry(&row(), &format!("/{}", row()), true, None),
        entry("inside.txt", &format!("/{}/inside.txt", row()), false, Some(3)),
        entry("deeper", &format!("/{}/deeper", row()), true, None),
        entry("below.txt", &format!("/{}/deeper/below.txt", row()), false, Some(4)),
    ]
}

fn listed_volume(entries: Vec<FileEntry>) -> Arc<dyn Volume> {
    Arc::new(BytesNamedVolume::new(InMemoryVolume::with_entries("Test", entries)))
}

/// The row names under the folder the server lists as [`LISTED`], keyed as the index keys
/// every listed row: by its row name.
fn names_under_the_listed_folder(conn: &Connection) -> Vec<String> {
    let id = resolve_path(conn, &format!("/{}", row()))
        .expect("resolve")
        .expect("the folder keeps its row under its listed name");
    let mut names: Vec<String> = IndexStore::list_children_on(id, conn)
        .expect("list children")
        .into_iter()
        .map(|row| row.name)
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn a_fresh_walk_lists_a_folder_named_with_an_escape_range_code_point() {
    let (writer, db_path, _dir) = fresh_scan(listed_volume(escape_tree())).await;
    writer.shutdown();

    let conn = IndexStore::open_read_connection(&db_path).expect("read conn");
    assert_eq!(names_under_the_listed_folder(&conn), vec!["deeper", "inside.txt"]);
    assert!(
        resolve_path(&conn, &format!("/{}/deeper/below.txt", row()))
            .expect("resolve")
            .is_some(),
        "and the walk reaches a folder under it, by the path it joined"
    );
}

#[tokio::test]
async fn a_reconcile_lists_a_folder_named_with_an_escape_range_code_point() {
    // The first index saw the folder empty; the reconcile finds what landed in it since.
    let (writer, db_path, _dir) =
        fresh_scan(listed_volume(vec![entry(&row(), &format!("/{}", row()), true, None)])).await;
    {
        let wconn = IndexStore::open_write_connection(&db_path).expect("write conn");
        IndexStore::bump_current_epoch(&wconn).expect("bump epoch");
    }

    reconcile_volume_via_trait(
        listed_volume(escape_tree()),
        cmdr_fs::app_path!("/").to_owned(),
        writer.clone(),
        progress(),
        CancellationToken::new(),
        ScanPacer::unpaced(),
    )
    .await
    .expect("reconcile");
    writer.flush().await.expect("flush");
    writer.shutdown();

    let conn = IndexStore::open_read_connection(&db_path).expect("read conn");
    assert_eq!(names_under_the_listed_folder(&conn), vec!["deeper", "inside.txt"]);
    assert!(
        resolve_path(&conn, &format!("/{}/deeper/below.txt", row()))
            .expect("resolve")
            .is_some(),
        "and the reconcile reaches a folder under it, by the path it joined"
    );
}

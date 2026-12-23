//! "Move into the archive" on a file whose name Win32 rewrites: `notes.` beside `notes` (#1842).
//! Whether an original may go is judged by its own `stat`, ❌ never by the neighbor a plain path
//! reaches: an untouched neighbor would vouch for a file saved since it was packed.

use std::fs;

use super::packed_sweep_tests::{ActOn, Cell, LOCAL, an_hour_ago, counts, set_modified};
use crate::testing::app_path_of;

#[tokio::test]
async fn an_original_is_judged_by_itself_and_never_by_its_neighbor() {
    let cell = Cell::new();
    cell.write("docs/plain.txt", b"plain");
    let docs = app_path_of(&cell.local("docs")).to_native().expect("a drive path");
    for name in ["notes.", "notes", "same.", "same"] {
        fs::write(docs.join(name), "aaaa").expect("write");
        set_modified(&docs.join(name), an_hour_ago());
    }
    let sources = [app_path_of(&docs.join("notes.")), app_path_of(&docs.join("same."))];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
    // The odd one is saved, its neighbor isn't; and the other way around.
    fs::write(docs.join("notes."), "saved since").expect("save");
    fs::write(docs.join("same"), "saved since").expect("save");

    let done = cell.delete(LOCAL, &sources, &packed_by).await;

    assert_eq!(counts(done.appeared_during_move), (0, 1, 0), "only `notes.` changed");
    assert_eq!(fs::read_to_string(docs.join("notes.")).expect("kept"), "saved since");
    assert!(
        fs::symlink_metadata(docs.join("same.")).is_err(),
        "an untouched original goes"
    );
    assert_eq!(fs::read_to_string(docs.join("notes")).expect("a neighbor"), "aaaa");
    assert_eq!(
        fs::read_to_string(docs.join("same")).expect("a neighbor"),
        "saved since"
    );
}

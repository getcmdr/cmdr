//! A right-click's "Add to favorites" meets the same checks as the command.

use super::add_to_favorites;
use crate::commands::favorites::add_favorite;
use crate::favorites::store;
use crate::test_support::{TestDir, capture_logs, ensure_scratch_root_volume, native_app_path};

/// What `add` said under the `favorites` target, on a runtime that stays on this thread.
fn said_by(add: impl Future<Output = ()>) -> Vec<String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    let ((), logs) = capture_logs(|| runtime.block_on(add));
    logs.into_iter()
        .filter(|line| line.target == "favorites")
        .map(|line| line.message)
        .collect()
}

#[test]
fn a_right_click_is_refused_wherever_the_command_refuses_and_stores_nothing() {
    ensure_scratch_root_volume();
    let dir = TestDir::new("menu_favorites");
    let zip = dir.join("bundle.zip");
    std::fs::write(&zip, b"PK\x03\x04not-a-real-archive-body").expect("write zip magic");
    let before = store::list().len();

    for path in [
        native_app_path(zip.join("docs")).wire().into_owned(),
        "mtp://no-such-phone/65537/DCIM".to_string(),
        "smb://testnas.local/share".to_string(),
    ] {
        let by_menu = said_by(add_to_favorites(path.clone()));
        let by_command = said_by(async {
            add_favorite(path.clone(), None).await.expect_err("the gate refuses it");
        });

        let (reported, refusal) = by_menu.split_last().expect("the menu says why nothing happened");
        assert_eq!(refusal, by_command, "{path}: the same gate");
        assert_eq!(reported, "Add to favorites: not a folder a favorite can point at");
    }
    assert_eq!(store::list().len(), before);
}

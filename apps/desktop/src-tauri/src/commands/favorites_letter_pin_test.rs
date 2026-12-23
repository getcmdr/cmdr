//! A letter on a saved server's row pins it, so the row (and its letter) stays in the picker while
//! the server is disconnected; clearing the letter leaves the pin alone.

use super::*;
use crate::network::sftp_known_servers;
use crate::saved_servers::test_fixtures::sftp_entry;

fn pinned(host: &str) -> bool {
    sftp_known_servers::all()
        .into_iter()
        .find(|e| e.host == host)
        .expect("the entry stays saved")
        .pinned
}

#[tokio::test]
async fn a_letter_pins_a_saved_server_and_clearing_it_keeps_the_pin() {
    let host = "192.0.2.47";
    sftp_known_servers::remember(sftp_entry(host, false));
    let volume_id = cmdr_fs::volume::sftp_volume_id(host, 2222, "test_user_1").into_unswept();

    set_volume_shortcut(volume_id.clone(), Some("K".to_string()))
        .await
        .expect("the letter saves");
    assert!(pinned(host), "a lettered server stays listed while disconnected");

    set_volume_shortcut(volume_id, None).await.expect("the clear saves");
    assert!(pinned(host), "clearing the letter doesn't unpin");
}

#[tokio::test]
async fn a_letter_on_a_row_that_isnt_a_saved_server_still_saves() {
    set_volume_shortcut("sftp-nothing-was-ever-saved-here".to_string(), Some("Q".to_string()))
        .await
        .expect("any row may hold a letter");
}

//! Names whose bytes aren't UTF-8, over the wire to a server inside the test: what the app
//! gets for one, and what the server is asked for when it's handed back. ❗ A look-alike in
//! either direction is another file. The same against OpenSSH: `integration_test.rs`.
//!
//! Those cells are Unix only: on Windows the client reads names as text, so such a listing ends
//! the session.

#[cfg(unix)]
use cmdr_fs::app_path::PathArithmetic;
use cmdr_fs::app_path::{AppNameBuf, AppPathBuf};
use cmdr_fs::volume::Volume;

use super::super::testing::{app_at, approve_and_connect, fixture_host};
use crate::params::SftpConnectionParams;
use crate::transport::test_peers::{Door, FakeSftp, RecordingServer};
use crate::volume::SftpVolume;

/// One byte apart, and both read as `caf` and a replacement character.
#[cfg(unix)]
const E_ACUTE: &[u8] = b"caf\xE9.txt";
#[cfg(unix)]
const E_GRAVE: &[u8] = b"caf\xE8.txt";
/// What a lossy spelling would name.
#[cfg(unix)]
const LOSSY: &str = "caf\u{FFFD}.txt";

const REMOVE: u8 = 13;
#[cfg(unix)]
const RENAME: u8 = 18;
#[cfg(unix)]
const OPENDIR: u8 = 11;
#[cfg(unix)]
const STAT: u8 = 17;
#[cfg(unix)]
const MKDIR: u8 = 14;

async fn server_holding(names: &'static [&'static [u8]]) -> (RecordingServer, SftpVolume) {
    let server = RecordingServer::start(Door {
        open: true,
        sftp: Some(FakeSftp {
            folders: &["/"],
            names,
            ..FakeSftp::default()
        }),
        ..Door::default()
    })
    .await;
    let params = SftpConnectionParams::new("127.0.0.1", server.port, "test_user_1", "/").without_agent();
    let host = fixture_host(&params, None);
    let volume = approve_and_connect(&host, params).await.expect("connects");
    (server, volume)
}

/// One SSH string: its length, then its bytes.
fn string(bytes: &[u8]) -> Vec<u8> {
    let len = u32::try_from(bytes.len()).expect("a short path");
    [&len.to_be_bytes()[..], bytes].concat()
}

/// The path a row carries, once it crossed IPC as text.
fn sent_back(rows: &[cmdr_fs::entry::FileEntry], name: &[u8]) -> AppPathBuf {
    let name = AppNameBuf::from_native_bytes(name).expect("a name");
    let row = rows.iter().find(|row| *row.name == *name).expect("its row");
    AppPathBuf::from_text(&row.path.wire()).expect("a row's path")
}

#[cfg(unix)]
#[tokio::test]
async fn two_names_one_byte_apart_are_two_rows_and_each_request_names_its_own() {
    let (server, volume) = server_holding(&[E_ACUTE, E_GRAVE, b"plain.txt"]).await;
    let rows = volume.list_directory(&app_at(&volume, "/"), None).await.expect("lists");
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(rows.iter().all(|row| row.name != LOSSY), "{rows:?}");

    let (acute, grave) = (sent_back(&rows, E_ACUTE), sent_back(&rows, E_GRAVE));
    assert_ne!(acute, grave);

    volume.get_metadata(&acute).await.expect("the server has it");
    assert_eq!(server.requests(STAT).last(), Some(&string(b"/caf\xE9.txt")));

    let renamed = app_at(&volume, "/").join(&AppNameBuf::from_native_bytes(b"th\xE9.txt").expect("a name"));
    let renamed = renamed.expect("joins");
    volume.rename(&grave, &renamed, false).await.expect("renames");
    assert_eq!(
        server.requests(RENAME),
        vec![[string(b"/caf\xE8.txt"), string(b"/th\xE9.txt")].concat()]
    );

    volume.delete(&acute).await.expect("deletes");
    assert_eq!(server.requests(REMOVE), vec![string(b"/caf\xE9.txt")]);
}

#[cfg(unix)]
#[tokio::test]
async fn a_folder_with_such_a_name_is_made_and_listed_by_its_bytes() {
    let (server, volume) = server_holding(&[E_ACUTE, E_GRAVE, b"plain.txt"]).await;
    let folder = app_at(&volume, "/")
        .join(&AppNameBuf::from_native_bytes(b"d\xEDa").expect("a name"))
        .expect("joins");

    volume.create_directory(&folder).await.expect("made");
    assert!(server.requests(MKDIR)[0].starts_with(&string(b"/d\xEDa")));

    let rows = volume.list_directory(&folder, None).await.expect("lists");
    assert_eq!(server.requests(OPENDIR), vec![string(b"/d\xEDa")]);
    volume.delete(&sent_back(&rows, E_ACUTE)).await.expect("deletes");
    assert_eq!(server.requests(REMOVE), vec![string(b"/d\xEDa/caf\xE9.txt")]);
}

/// A name that IS text, holding a character the app's escapes are made of: it's spelled
/// escaped, and has to reach the server as the plain UTF-8 it was listed in. On every OS.
#[tokio::test]
async fn a_name_that_looks_like_an_escape_goes_back_as_it_was_listed() {
    const LISTED: &str = "caf\u{10FEE9}.txt";
    const NAMES: &[&[u8]] = &[LISTED.as_bytes()];
    let (server, volume) = server_holding(NAMES).await;
    let rows = volume.list_directory(&app_at(&volume, "/"), None).await.expect("lists");

    volume
        .delete(&sent_back(&rows, LISTED.as_bytes()))
        .await
        .expect("deletes");

    assert_eq!(server.requests(REMOVE), vec![string(format!("/{LISTED}").as_bytes())]);
}

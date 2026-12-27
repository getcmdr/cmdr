//! What a connect learns about the account's home folder. The awkward servers run
//! inside the test (`transport::test_peers::FakeSftp`); the ordinary one is Docker's.

use cmdr_fs::volume::Volume;

use super::super::testing::{app_at, approve_and_connect, connect_fixture, fixture_host, fixture_params};
use crate::params::SftpConnectionParams;
use crate::transport::test_peers::{Door, FakeSftp, Realpath, RecordingServer};
use crate::volume::testing::FIXTURE_PASSWORD;

/// Connects to an in-test server that answers `sftp`, and gives the home it learned.
async fn home_on(sftp: FakeSftp) -> Option<String> {
    let server = RecordingServer::start(Door {
        open: true,
        sftp: Some(sftp),
        ..Door::default()
    })
    .await;
    let params = SftpConnectionParams::new("127.0.0.1", server.port, "test_user_1", "/").without_agent();
    let host = fixture_host(&params, None);
    let volume = approve_and_connect(&host, params)
        .await
        .expect("the connect goes through");
    assert!(
        volume
            .is_directory(&app_at(&volume, "/"))
            .await
            .expect("the session serves"),
        "the root opens whatever the home is"
    );
    volume.home_folder().map(str::to_string)
}

#[tokio::test]
async fn a_home_the_server_names_is_kept() {
    let home = home_on(FakeSftp {
        realpath: Realpath::Is(b"/home/test_user_1"),
        folders: &["/", "/home/test_user_1"],
        ..FakeSftp::default()
    })
    .await;
    assert_eq!(home.as_deref(), Some("/home/test_user_1"));
}

#[tokio::test]
async fn a_home_that_isnt_there_is_no_home() {
    let home = home_on(FakeSftp {
        realpath: Realpath::Is(b"/home/gone"),
        folders: &["/"],
        ..FakeSftp::default()
    })
    .await;
    assert_eq!(home, None);
}

#[tokio::test]
async fn a_home_that_is_a_file_is_no_home() {
    let home = home_on(FakeSftp {
        realpath: Realpath::Is(b"/home/a-file"),
        folders: &["/"],
        files: &["/home/a-file"],
        ..FakeSftp::default()
    })
    .await;
    assert_eq!(home, None);
}

#[tokio::test]
async fn a_server_that_refuses_realpath_still_connects() {
    let home = home_on(FakeSftp {
        realpath: Realpath::Refused,
        folders: &["/"],
        ..FakeSftp::default()
    })
    .await;
    assert_eq!(home, None);
}

/// ❗ The connect may not wait on a server that never answers.
#[tokio::test]
async fn a_server_that_never_answers_realpath_still_connects() {
    let started = std::time::Instant::now();
    let home = home_on(FakeSftp {
        realpath: Realpath::Silent,
        folders: &["/"],
        ..FakeSftp::default()
    })
    .await;
    assert_eq!(home, None);
    assert!(started.elapsed() < super::HOME_BUDGET * 4, "{:?}", started.elapsed());
}

/// ❗ Such a name takes the session down (`DETAILS.md` § "Crate hazards", 4), so the
/// connect comes up on a fresh one that wasn't asked.
#[tokio::test]
async fn a_home_that_isnt_utf8_still_connects() {
    let home = home_on(FakeSftp {
        realpath: Realpath::Is(b"/home/caf\xE9"),
        folders: &["/"],
        ..FakeSftp::default()
    })
    .await;
    assert_eq!(home, None);
}

#[tokio::test]
async fn a_windows_path_is_no_home() {
    let home = home_on(FakeSftp {
        realpath: Realpath::Is(b"C:\\Users\\test_user_1"),
        folders: &["/"],
        ..FakeSftp::default()
    })
    .await;
    assert_eq!(home, None);
}

#[tokio::test]
#[ignore = "needs the SFTP fixture stack: sftp-servers/start.sh (sftp-fixture)"]
async fn sftp_integration_openssh_says_where_home_is() {
    let params = fixture_params("OPENSSH", 12480);
    let host = fixture_host(&params, Some(FIXTURE_PASSWORD));
    let volume = connect_fixture(&host, params).await;
    assert_eq!(volume.home_folder(), Some("/home/test_user_1"));
}

/// An Ask Cmdr turn connects on a runtime of its own, which ends with the turn.
/// The session it leaves behind has to keep serving.
#[test]
fn a_session_opened_on_a_runtime_that_ended_still_serves() {
    let build = || tokio::runtime::Runtime::new().expect("a runtime builds");
    let app = build();
    let server = app.block_on(RecordingServer::start(Door {
        open: true,
        sftp: Some(FakeSftp {
            folders: &["/"],
            ..FakeSftp::default()
        }),
        ..Door::default()
    }));
    let params = SftpConnectionParams::new("127.0.0.1", server.port, "test_user_1", "/").without_agent();
    let host = app.block_on(async { fixture_host(&params, None) });

    let turn = build();
    let volume = turn
        .block_on(approve_and_connect(&host, params))
        .expect("the connect goes through");
    drop(turn);

    assert!(
        build()
            .block_on(volume.is_directory(&app_at(&volume, "/")))
            .expect("the session outlived the turn")
    );
}

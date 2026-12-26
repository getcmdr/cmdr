//! An approval through the app's own engine, volume registry, and saved shares, from the claim to the files on disk.

use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::root_volume_id;
use std::sync::Arc;
use std::time::Duration;

use cmdr_agent::suggestion_answers::bridge::{ApprovalOutcome, ApprovalRefusal, NothingLeft, approve_and_execute};
use cmdr_fs::app_path;
use cmdr_fs::app_path::AppPathBuf;
use cmdr_main_db::open_write_connection;
use cmdr_main_db::proposals::{GroupIntent, NewGroup, NewOp, NewSweep, create_group, create_sweep, page_ops};
use cmdr_main_db::types::{OpStatus, ProposalStatus};
use cmdr_operations::testing::CollectorEventSink;
use cmdr_suggested_ops::facts::RunsAs;
use rusqlite::Connection;

use crate::test_support::{TestDir, wait_until_async};

/// A scratch path as the proposal store holds it: app text (`C:/…` on Windows), as the
/// drive index hands the agent a path, ❌ never the native `C:\…` spelling, which the
/// approval's command edge refuses. Its TEXT (`to_text`), the pair the store reads back, ❌
/// never `into_string`.
fn stored_text(path: &std::path::Path) -> String {
    AppPathBuf::from_native(path)
        .expect("a scratch path is an app path")
        .to_text()
        .into_owned()
}

fn group_status(conn: &Connection, group_id: i64) -> ProposalStatus {
    cmdr_main_db::proposals::get_group(conn, group_id)
        .expect("read")
        .expect("exists")
        .status
}

/// #1524's item-4 twin: preflight stats the path the review's live facts stat, the stored text
/// decoded through the app path (`app_text::read_on_volume`, then crossed at `to_native`), ❌
/// never the text as a `PathBuf`. The cases are where the two could part: a name holding an
/// escape-range code point (stored as its escapes, which only the crossing decodes), and a
/// trailing `/`, which the app path drops and a stat of a file refuses.
#[cfg(unix)]
#[tokio::test]
async fn preflight_stats_the_path_the_live_facts_stat() {
    let dir = TestDir::new("bridge_escape_range_name");
    let odd = char::from_u32(0x10_FEFF).expect("a scalar value");
    let file = dir.join(format!("caf{odd}.txt"));
    std::fs::write(&file, b"here").expect("seed");
    let volume = cmdr_local::LocalVolume::local_folder("Root", "/", crate::volume_host::host());

    for stored in [stored_text(&file), format!("{}/", stored_text(&file))] {
        let live = app_path::app_text::read_on_volume(&stored).expect("the live facts' app path");
        let typed = crate::wire_path::start_paths([stored.as_str()]).expect("the start's app path");

        let unread = cmdr_agent::testing::preflight::nothing_left(&volume, &typed).await;
        // What preflight stats: the start path, crossed at `to_native` (`read_local_at`).
        let statted = typed[0].to_native().expect("a local path");

        assert_eq!(
            statted,
            live.to_native().expect("a local path"),
            "{stored:?}: the file the live facts stat"
        );
        assert_eq!(statted, file, "{stored:?}: the file on disk");
        assert_eq!(unread, None, "{stored:?}: the file is there, so it's bound");
    }
}

/// Registers the local-FS "root" volume the bridge resolves a group's sources through, rooted
/// at the scratch folder's filesystem root (`/`, or its drive on Windows, where `/` is a
/// drive-relative path), as the real `root` volume is.
fn ensure_root_volume() {
    use crate::volume_registry::get_volume_manager;
    use cmdr_local::LocalVolume;
    let scratch = cmdr_fs::testing::scratch_root();
    let fs_root = scratch.ancestors().last().expect("an absolute path has a root");
    get_volume_manager().register_if_absent(
        &test_volume_id("root"),
        Arc::new(LocalVolume::local_folder(
            "Test root",
            fs_root,
            crate::volume_host::host(),
        )),
    );
}

/// A rename group whose files are all gone by the time the user approves it: preflight reads
/// nothing, so the executor has no row to run.
fn vanished_rename_group(dir: &TestDir) -> (Connection, Connection, i64) {
    let db_path = dir.join("main.db");
    let conn = open_write_connection(&db_path).expect("open");
    let set_id = create_sweep(&conn, &NewSweep::default(), 100).expect("sweep");
    // A stored place is an app path (`C:/Users/…` on Windows), as the tool that proposes it
    // writes one.
    let parent = AppPathBuf::from_native(&dir.join("shots"))
        .expect("a scratch dir is an app path")
        .wire()
        .into_owned();
    let group_id = create_group(
        &conn,
        set_id,
        &NewGroup {
            proposer: cmdr_operation_log::types::Initiator::Agent,
            intent: GroupIntent::Rename {
                parent: parent.clone(),
                renames: vec![cmdr_main_db::proposals::NewRename {
                    source_path: format!("{parent}/gone.png"),
                    new_name: "renamed.png".to_string(),
                    snapshot: None,
                }],
            },
            source_volume_id: root_volume_id(),
            display_name: "one screenshot".to_string(),
            rationale: None,
            selector: None,
        },
        100,
    )
    .expect("group");
    let reporting = open_write_connection(&db_path).expect("second connection");
    (conn, reporting, group_id)
}

/// ❗ **A refused approval gives the group back.** The claim moves it to `approved` before the
/// engine is asked, so an engine that then refuses used to leave it approved with nothing
/// running: it vanished from the review list without a word (#184). Nothing ran, so the user
/// is back where they were, and the group is theirs to approve or reject again.
#[tokio::test]
async fn an_approval_the_engine_refuses_returns_the_group_to_pending() {
    ensure_root_volume();
    let dir = TestDir::new("bridge_refused_gives_back");
    let (conn, reporting, group_id) = vanished_rename_group(&dir);

    let outcome = approve_and_execute(
        &conn,
        reporting,
        Arc::new(CollectorEventSink::new()),
        group_id,
        0,
        &cmdr_main_db::proposals::OpSelection::all_except(&[]),
        None,
        200,
        None,
    )
    .await
    .expect("the store answers");

    assert!(
        matches!(
            outcome,
            ApprovalOutcome::Refused(ApprovalRefusal::NothingToRun(NothingLeft::Gone))
        ),
        "nothing could start, because the file is gone, ❌ not unreadable (#1524): {outcome:?}"
    );
    assert_eq!(
        group_status(&conn, group_id),
        ProposalStatus::Pending,
        "the refused group is back on the list"
    );
}

/// An approved rename group renames its file. A rename binds only its parent folder and stores
/// no destination volume, so a target check that wanted one refused every rename group the
/// review dialog approved.
#[tokio::test]
async fn an_approved_rename_group_renames_its_file() {
    ensure_root_volume();
    let dir = TestDir::new("bridge_rename_runs");
    let (conn, reporting, group_id) = vanished_rename_group(&dir);
    std::fs::create_dir_all(dir.join("shots")).expect("parent");
    std::fs::write(dir.join("shots").join("gone.png"), b"here after all").expect("seed");

    let outcome = approve(&conn, reporting, group_id).await;

    assert!(matches!(outcome, ApprovalOutcome::Started(_)), "{outcome:?}");
    let renamed = dir.join("shots").join("renamed.png");
    wait_until_async(Duration::from_secs(5), "the rename lands", || renamed.exists()).await;
}

/// ❗ **An approval is counted when its operation STARTS, never at the claim.** A refused start
/// gives the group back, so counting the claim would count an approval nothing came of, and
/// count the same group again when the user re-approves it. The acceptance-rate metric then
/// reads higher than what users actually let run.
#[tokio::test]
async fn an_approval_is_counted_once_when_it_starts_and_not_when_the_engine_refuses_it() {
    ensure_root_volume();
    let dir = TestDir::new("bridge_counted_at_start");
    let (conn, reporting, group_id) = vanished_rename_group(&dir);
    crate::suggested_ops::analytics::take_captured();

    let refused = approve(&conn, reporting, group_id).await;
    assert!(matches!(refused, ApprovalOutcome::Refused(_)), "{refused:?}");
    assert_eq!(
        crate::suggested_ops::analytics::take_captured(),
        Vec::<String>::new(),
        "nothing ran, so nothing was approved"
    );

    // The file turns up, and the user approves the same group again.
    std::fs::create_dir_all(dir.join("shots")).expect("parent");
    std::fs::write(dir.join("shots").join("gone.png"), b"back").expect("seed");
    let reporting = open_write_connection(&dir.join("main.db")).expect("second connection");
    let started = approve(&conn, reporting, group_id).await;
    assert!(matches!(started, ApprovalOutcome::Started(_)), "{started:?}");

    assert_eq!(
        crate::suggested_ops::analytics::take_captured(),
        vec!["suggestion_group_approved".to_string()],
        "one group ran, so one approval"
    );
}

/// A trash group on `volume_id`, the shape the source-volume check sees before any claim.
fn trash_group_on(dir: &TestDir, volume_id: &str) -> (Connection, Connection, i64) {
    let db_path = dir.join("main.db");
    let conn = open_write_connection(&db_path).expect("open");
    let set_id = create_sweep(&conn, &NewSweep::default(), 100).expect("sweep");
    let group_id = create_group(
        &conn,
        set_id,
        &NewGroup {
            proposer: cmdr_operation_log::types::Initiator::Agent,
            intent: GroupIntent::Trash {
                sources: vec![NewOp {
                    source_path: "/public/old.iso".to_string(),
                    snapshot: None,
                }],
            },
            source_volume_id: test_volume_id(volume_id),
            display_name: "one disk image".to_string(),
            rationale: None,
            selector: None,
        },
        100,
    )
    .expect("group");
    let reporting = open_write_connection(&db_path).expect("second connection");
    (conn, reporting, group_id)
}

async fn approve(conn: &Connection, reporting: Connection, group_id: i64) -> ApprovalOutcome {
    approve_as(conn, reporting, group_id, None).await
}

/// [`approve`], naming the fallback the review showed the user.
async fn approve_as(conn: &Connection, reporting: Connection, group_id: i64, shown: Option<RunsAs>) -> ApprovalOutcome {
    approve_and_execute(
        conn,
        reporting,
        Arc::new(CollectorEventSink::new()),
        group_id,
        0,
        &cmdr_main_db::proposals::OpSelection::all_except(&[]),
        shown,
        200,
        None,
    )
    .await
    .expect("the store answers")
}

/// A trash group on a drive with no Trash, approved against the red "Delete" button the review
/// showed, deletes its files: trashing there can't work, and the user approved the delete
/// (David's call, 2026-10-28).
#[tokio::test(flavor = "multi_thread")]
async fn a_trash_group_approved_as_a_permanent_delete_on_a_drive_with_no_trash_deletes_its_files() {
    use crate::file_system::volume::{InMemoryVolume, Volume};
    use crate::volume_registry::test_support::TestVolumeRegistration;
    let volume_id = "bridge-no-trash-delete-test";
    let volume = Arc::new(InMemoryVolume::new("testshare"));
    volume.create_directory(app_path!("/public")).await.expect("seed dir");
    volume
        .create_file(app_path!("/public/old.iso"), b"an old image")
        .await
        .expect("seed file");
    let _registration = TestVolumeRegistration::install(volume_id, volume.clone() as Arc<dyn Volume>);
    let dir = TestDir::new("bridge_no_trash_delete");
    let (conn, reporting, group_id) = trash_group_on(&dir, volume_id);

    let outcome = approve_as(&conn, reporting, group_id, Some(RunsAs::PermanentDelete)).await;

    assert!(matches!(outcome, ApprovalOutcome::Started(_)), "{outcome:?}");
    let gone = || {
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current()
                .block_on(volume.get_metadata(app_path!("/public/old.iso")))
                .is_err()
        })
    };
    wait_until_async(Duration::from_secs(5), "the file is deleted", gone).await;
    wait_for_op_status(&conn, group_id, OpStatus::Done).await;
}

/// Waits until the group's one op reads `status`: the decorator writes it as its source settles.
async fn wait_for_op_status(conn: &Connection, group_id: i64, status: OpStatus) {
    wait_until_async(Duration::from_secs(5), "the op's outcome is recorded", || {
        page_ops(conn, group_id, 10, 0).expect("ops")[0].status == status
    })
    .await;
}

/// ❗ **A deleted op reads `done`, not `pending`.** The agent hears what happened from these
/// rows, and the next launch's recovery reads them: an op left `pending` after its file was
/// deleted says nothing reached it.
#[tokio::test(flavor = "multi_thread")]
async fn an_approved_delete_group_on_the_local_disk_records_its_op_done() {
    ensure_root_volume();
    let dir = TestDir::new("bridge_root_delete_status");
    let file = dir.join("old.iso");
    std::fs::write(&file, b"an old image").expect("seed");
    let db_path = dir.join("main.db");
    let conn = open_write_connection(&db_path).expect("open");
    let set_id = create_sweep(&conn, &NewSweep::default(), 100).expect("sweep");
    let group_id = create_group(
        &conn,
        set_id,
        &NewGroup {
            proposer: cmdr_operation_log::types::Initiator::Agent,
            intent: GroupIntent::Delete {
                sources: vec![NewOp {
                    source_path: stored_text(&file),
                    snapshot: None,
                }],
            },
            source_volume_id: root_volume_id(),
            display_name: "one disk image".to_string(),
            rationale: None,
            selector: None,
        },
        100,
    )
    .expect("group");
    let reporting = open_write_connection(&db_path).expect("second connection");

    let outcome = approve(&conn, reporting, group_id).await;

    assert!(matches!(outcome, ApprovalOutcome::Started(_)), "{outcome:?}");
    wait_until_async(Duration::from_secs(5), "the file is deleted", || !file.exists()).await;
    wait_for_op_status(&conn, group_id, OpStatus::Done).await;
}

/// A suggestion about a saved share nobody has mounted is refused as NOT CONNECTED, the
/// transfer dialogs' own variant, so the dialog says "open it from the volume switcher" rather
/// than "it's gone". It was refused before the claim, so the group never left `pending`.
#[tokio::test]
async fn approving_a_group_on_a_share_nobody_connected_is_refused_as_not_connected() {
    use cmdr_network::known_shares::{self, AuthOptions, ConnectionMode, KnownNetworkShare};
    let volume_id = "smb-198-51-100-62-11483-public-bridge-test";
    known_shares::remember_share(KnownNetworkShare {
        server_name: "198.51.100.62:11483".to_string(),
        share_name: "public".to_string(),
        protocol: "smb".to_string(),
        last_connected_at: "2026-10-06T00:00:00Z".to_string(),
        last_connection_mode: ConnectionMode::Guest,
        last_known_auth_options: AuthOptions::GuestOrCredentials,
        username: None,
        address: Some("198.51.100.62".to_string()),
        port: Some(11483),
        volume_id: Some(volume_id.to_string()),
        mount_path: Some("/Volumes/public-bridge-test".to_string()),
        pinned: true,
        server_guid: None,
        server_guid_proof: cmdr_network::server_guid::GuidProof::Unauthenticated,
    });
    let dir = TestDir::new("bridge_not_connected");
    let (conn, reporting, group_id) = trash_group_on(&dir, volume_id);

    let outcome = approve(&conn, reporting, group_id).await;

    assert!(
        matches!(
            outcome,
            ApprovalOutcome::Refused(ApprovalRefusal::SourceUnavailable(
                cmdr_operations::WriteOperationError::SourceNotConnected { .. }
            ))
        ),
        "{outcome:?}"
    );
    assert_eq!(group_status(&conn, group_id), ProposalStatus::Pending);
}

/// An id nothing lists or saves is a drive that LEFT, worded as no longer connected.
#[tokio::test]
async fn approving_a_group_on_a_volume_that_left_is_refused_as_no_longer_connected() {
    let dir = TestDir::new("bridge_volume_left");
    let (conn, reporting, group_id) = trash_group_on(&dir, "mtp-nothing-lists-this-bridge-test");

    let outcome = approve(&conn, reporting, group_id).await;

    assert!(
        matches!(
            outcome,
            ApprovalOutcome::Refused(ApprovalRefusal::SourceUnavailable(
                cmdr_operations::WriteOperationError::SourceNoLongerConnected { .. }
            ))
        ),
        "{outcome:?}"
    );
    assert_eq!(group_status(&conn, group_id), ProposalStatus::Pending);
}

/// The whole hand-off for a named move: approved, it lands each file under its name in ONE
/// operation, and the file that kept its name keeps it.
#[tokio::test]
async fn an_approved_named_move_lands_each_file_under_its_name() {
    ensure_root_volume();
    let dir = TestDir::new("bridge_named_move_runs");
    let inbox = dir.join("inbox");
    let paid = dir.join("paid");
    std::fs::create_dir_all(&inbox).expect("inbox");
    std::fs::create_dir_all(&paid).expect("paid");
    std::fs::write(inbox.join("Invoice-X.pdf"), b"invoice").expect("seed");
    std::fs::write(inbox.join("receipt.pdf"), b"receipt").expect("seed");

    let db_path = dir.join("main.db");
    let conn = open_write_connection(&db_path).expect("open");
    let set_id = create_sweep(&conn, &NewSweep::default(), 100).expect("sweep");
    let transfer = |file: &str, name: Option<&str>| cmdr_main_db::proposals::TransferOp {
        source_path: stored_text(&inbox.join(file)),
        new_name: name.map(str::to_string),
        snapshot: None,
    };
    let group_id = create_group(
        &conn,
        set_id,
        &NewGroup {
            proposer: cmdr_operation_log::types::Initiator::Agent,
            intent: GroupIntent::Move {
                destination: cmdr_main_db::proposals::WritableDestination::new(
                    crate::location::Location {
                        volume_id: root_volume_id(),
                        path: AppPathBuf::from_native(&paid)
                            .expect("a scratch dir is an app path")
                            .wire()
                            .into_owned(),
                    },
                    |_| false,
                )
                .expect("an ordinary folder"),
                sources: vec![
                    transfer("Invoice-X.pdf", Some("2026-09-27 OpenAI invoice Testco.pdf")),
                    transfer("receipt.pdf", None),
                ],
            },
            source_volume_id: root_volume_id(),
            display_name: "two invoices".to_string(),
            rationale: None,
            selector: None,
        },
        100,
    )
    .expect("group");
    let reporting = open_write_connection(&db_path).expect("second connection");

    let outcome = approve(&conn, reporting, group_id).await;

    assert!(matches!(outcome, ApprovalOutcome::Started(_)), "{outcome:?}");
    let named = paid.join("2026-09-27 OpenAI invoice Testco.pdf");
    let kept = paid.join("receipt.pdf");
    wait_until_async(Duration::from_secs(5), "both files land", || {
        named.exists() && kept.exists()
    })
    .await;
    assert!(!inbox.join("Invoice-X.pdf").exists(), "moved, not copied");
    assert!(!paid.join("Invoice-X.pdf").exists(), "landed under its new name only");
}

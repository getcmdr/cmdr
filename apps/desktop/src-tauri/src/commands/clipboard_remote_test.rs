//! Files on a server or a phone over the clipboard, through the command bodies: a clipboard in
//! memory stands in for the OS one, and the app's own engine moves the files.

use super::*;
use crate::clipboard::cut_paste::MoveEnding;
use crate::commands::file_system::volume_copy::move_between_volumes_on;
use crate::operations_host::app_engine;
use crate::volume_registry::get_volume_manager;
use cmdr_agent_tools::place::{IndexSources, VolumeFact, VolumeKind};
use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use cmdr_operation_log::types::{Initiator, OperationId};
use cmdr_operations::testing::CollectorEventSink;
use cmdr_operations::{ConflictResolution, OperationEventSink, VolumeCopyConfig};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const SETTLE_BUDGET: Duration = Duration::from_secs(5);

/// The clipboard, its cut state, and the cut ledger are one per process: cells take turns.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The clipboard: an entry and the text beside it, the newest write only, and how many writes it saw.
mod store {
    use crate::clipboard::RestIsOn;
    use crate::clipboard::remote::{CarriedFiles, EntryMark};
    use crate::clipboard::{HeldEntry, WriteCount};
    use cmdr_fs::ignore_poison::IgnorePoison;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    type EntryAndText = (Vec<u8>, String);

    static HELD: Mutex<(Option<EntryAndText>, isize)> = Mutex::new((None, 0));

    pub(super) fn write_remote(entry: &[u8], text: String) -> WriteCount {
        let mut held = HELD.lock_ignore_poison();
        *held = (Some((entry.to_vec(), text)), held.1 + 1);
        Some(held.1)
    }

    pub(super) fn read_remote() -> Option<Vec<u8>> {
        read_held().map(|held| held.bytes)
    }

    pub(super) fn read_held() -> Option<HeldEntry> {
        let held = HELD.lock_ignore_poison();
        held.0.as_ref().map(|(entry, _)| HeldEntry {
            bytes: entry.clone(),
            write_count: Some(held.1),
        })
    }

    pub(super) fn read_text() -> Option<String> {
        HELD.lock_ignore_poison().0.as_ref().map(|(_, text)| text.clone())
    }

    /// How many cuts' ends reached it.
    static ENDS: AtomicUsize = AtomicUsize::new(0);

    pub(super) fn ends() -> usize {
        ENDS.load(Ordering::SeqCst)
    }

    /// As each OS's `end_remote_cut`.
    pub(super) fn end_remote(mark: EntryMark, left: Option<CarriedFiles>, rest_is_on: RestIsOn) {
        let mut held = HELD.lock_ignore_poison();
        if held.0.as_ref().is_some_and(|(entry, _)| EntryMark::of(entry) == mark) {
            let (before, now) = (held.1, held.1 + 1);
            let rest = left.as_ref().map(|files| EntryMark::of(&files.entry));
            *held = (left.map(|files| (files.entry, files.names.join("\n"))), now);
            if let Some(rest) = rest {
                crate::clipboard::entry_rewritten(&rest, Some(before), Some(now));
                rest_is_on();
            }
        }
        ENDS.fetch_add(1, Ordering::SeqCst);
    }
}

const SFTP_ID: &str = "sftp-testnas-local-22-clip-0123456789abcdef";
const SFTP_ROOT: &str = "sftp://test_user_1@testnas.local:22/clip";

fn sftp(live: bool) -> VolumeFacts {
    VolumeFacts {
        volumes: vec![VolumeFact {
            id: test_volume_id(SFTP_ID),
            name: "photos".to_string(),
            kind: VolumeKind::Sftp,
            root: SFTP_ROOT.to_string(),
            live,
            connection_state: None,
            earlier_roots: Vec::new(),
            index: IndexSources::none(&test_volume_id(SFTP_ID)),
            share: None,
        }],
        mount_areas: Vec::new(),
    }
}

fn row(name: &str) -> String {
    format!("{SFTP_ROOT}/{name}")
}

fn key() -> EntryKey {
    EntryKey::for_test("this-installation")
}

/// ⌘C or ⌘X on `names` of the SFTP pane.
async fn press(intent: ClipboardIntent, names: &[&str]) -> usize {
    let rows = names.iter().map(|name| row(name)).collect();
    write_remote(key, sftp(true), test_volume_id(SFTP_ID), rows, intent, |files| {
        Ok(store::write_remote(&files.entry, files.names.join("\n")))
    })
    .await
    .expect("on the clipboard")
}

/// The moves the windows were told left a rest on the clipboard.
static TOLD: std::sync::Mutex<Vec<OperationId>> = std::sync::Mutex::new(Vec::new());

/// How often the windows were told that a paste checks a phone.
static CHECKED_A_PHONE: AtomicUsize = AtomicUsize::new(0);

/// ⌘V's read of the entry on the clipboard.
async fn paste_read(facts: VolumeFacts) -> Result<ClipboardReadResult, ClipboardFilesError> {
    let held = store::read_held().expect("an entry on the clipboard");
    let tell = Box::new(|operation_id| TOLD.lock_ignore_poison().push(operation_id));
    let checks_phone = Box::new(|| {
        CHECKED_A_PHONE.fetch_add(1, Ordering::SeqCst);
    });
    read_remote_for_paste(key, facts, held, store::end_remote, (tell, checks_phone)).await
}

/// Why a move of what was read asks first, if it does.
fn doubt(read: &ClipboardReadResult) -> Option<MoveDoubt> {
    read.remote_source.as_ref().expect("a remote source").move_doubt
}

#[tokio::test]
async fn a_copy_reads_back_with_its_volume_and_replaces_an_earlier_local_cut() {
    let _turn = TURN.lock().await;
    let earlier = crate::test_support::AppTestDir::new("clipboard_remote_earlier");
    clipboard::set_cut_state(vec![earlier.app_path().to_native().expect("native").join("a")], None);

    assert_eq!(press(ClipboardIntent::Copy, &["a.jpg", "b"]).await, 2);

    assert_eq!(clipboard::get_cut_state(), None, "the local cut is off the clipboard");
    assert_eq!(
        store::read_text().as_deref(),
        Some("a.jpg\nb"),
        "names only for other apps"
    );
    let read = paste_read(sftp(true)).await.expect("a read");
    assert_eq!(read.paths, [row("a.jpg"), row("b")]);
    assert!(!read.is_cut);
    assert_eq!(read.is_directory, [None, None]);
    assert_eq!(
        read.remote_source,
        Some(RemoteClipboardSource {
            volume_id: test_volume_id(SFTP_ID),
            move_doubt: None,
        })
    );
}

/// After a restart, Cmdr's own cut reads as an earlier run's, a cut of local files since or not.
#[tokio::test]
async fn a_cut_this_run_did_not_write_says_so() {
    let _turn = TURN.lock().await;
    press(ClipboardIntent::Cut, &["a.jpg"]).await;
    assert_eq!(doubt(&paste_read(sftp(true)).await.expect("a read")), None);

    // A restart starts with no memory of its last write.
    clipboard::forget_as_a_restart_does();
    let read = paste_read(sftp(true)).await.expect("a read");
    assert!(read.is_cut && doubt(&read) == Some(MoveDoubt::EarlierRun));

    clipboard::set_cut_state(vec!["/elsewhere".into()], None);
    let read = paste_read(sftp(true)).await.expect("a read");
    assert_eq!(doubt(&read), Some(MoveDoubt::EarlierRun));
}

/// The same cut's bytes turning up after something else was copied are a replay, and another
/// entry than the last one written never counts as it.
#[tokio::test]
async fn only_the_last_entry_written_counts_as_this_runs() {
    let _turn = TURN.lock().await;
    press(ClipboardIntent::Cut, &["a.jpg"]).await;
    let first = store::read_remote().expect("an entry");
    press(ClipboardIntent::Cut, &["a.jpg"]).await;
    store::write_remote(&first, String::new());
    assert_eq!(
        doubt(&paste_read(sftp(true)).await.expect("a read")),
        Some(MoveDoubt::NotLatest)
    );

    press(ClipboardIntent::Cut, &["a.jpg"]).await;
    // What `read_clipboard_files` does when the clipboard holds no entry.
    clipboard::doubt_about_entry(None);
    assert_eq!(
        doubt(&paste_read(sftp(true)).await.expect("a read")),
        Some(MoveDoubt::NotLatest)
    );
}

/// Another entry on the clipboard at a paste, readable or not, ends this run's: its bytes put back
/// later are a replay too.
#[tokio::test]
async fn another_entry_on_the_clipboard_ends_this_runs() {
    let _turn = TURN.lock().await;
    press(ClipboardIntent::Cut, &["a.jpg"]).await;
    let earlier_run = store::read_remote().expect("an entry");
    for other in [earlier_run, b"made up".to_vec()] {
        press(ClipboardIntent::Cut, &["a.jpg"]).await;
        let ours = store::read_remote().expect("an entry");

        store::write_remote(&other, String::new());
        let _ = paste_read(sftp(true)).await;

        store::write_remote(&ours, String::new());
        assert_eq!(
            doubt(&paste_read(sftp(true)).await.expect("a read")),
            Some(MoveDoubt::NotLatest)
        );
    }
}

#[tokio::test]
async fn a_cut_another_app_put_back_asks_before_it_moves() {
    let _turn = TURN.lock().await;
    press(ClipboardIntent::Cut, &["a.jpg"]).await;
    let ours = store::read_remote().expect("an entry");
    // A clipboard manager writes the very same bytes again, whatever was there in between.
    store::write_remote(&ours, String::new());
    let read = paste_read(sftp(true)).await.expect("a read");
    assert!(read.is_cut && doubt(&read) == Some(MoveDoubt::NotLatest));
}

#[tokio::test]
async fn a_paste_while_the_server_is_away_is_refused_and_works_once_it_is_back() {
    let _turn = TURN.lock().await;
    press(ClipboardIntent::Cut, &["a.jpg"]).await;
    assert_eq!(
        paste_read(sftp(false)).await.err(),
        Some(ClipboardFilesError::SourceNotConnected {
            name: Some("photos".to_string())
        })
    );
    let read = paste_read(sftp(true)).await.expect("a read");
    assert!(read.is_cut && doubt(&read).is_none(), "the cut waited");
}

/// A cut that couldn't be made leaves none before it armed either, as for local files.
#[tokio::test]
async fn a_refused_cut_disarms_the_earlier_one() {
    let _turn = TURN.lock().await;
    press(ClipboardIntent::Cut, &["a.jpg"]).await;
    let refused = write_remote(
        key,
        sftp(true),
        test_volume_id(SFTP_ID),
        vec![row("b")],
        ClipboardIntent::Cut,
        |_| Err(ClipboardFilesError::Busy),
    )
    .await;
    assert_eq!(refused, Err(ClipboardFilesError::Busy));
    assert_eq!(
        doubt(&paste_read(sftp(true)).await.expect("a read")),
        Some(MoveDoubt::NotLatest)
    );
}

/// A move a paste started, ended but not yet settled on the clipboard.
struct Ended {
    operation_id: OperationId,
    events: Arc<CollectorEventSink>,
}

/// Starts the move of what the paste read to `folder` on `dest`, through the window's move door.
async fn start_move(read: &ClipboardReadResult, dest: &VolumeId, folder: &str, policy: ConflictResolution) -> Ended {
    let events = Arc::new(CollectorEventSink::new());
    let source = &read.remote_source.as_ref().expect("a remote source").volume_id;
    let started = move_between_volumes_on(
        Ok(app_engine()),
        Arc::clone(&events) as Arc<dyn OperationEventSink>,
        source.clone(),
        read.paths.clone(),
        dest.clone(),
        folder.to_string(),
        Some(VolumeCopyConfig {
            conflict_resolution: policy,
            ..VolumeCopyConfig::default()
        }),
        Initiator::User,
    )
    .await
    .expect("the move starts");
    Ended {
        operation_id: OperationId::from_wire(started.operation_id.as_str()),
        events,
    }
}

impl Ended {
    async fn wait(&self) {
        crate::test_support::wait_until_async(SETTLE_BUDGET, "the move settles", || {
            !self.events.settled.lock_ignore_poison().is_empty()
        })
        .await;
    }

    /// Settles the clipboard's cut as the app's terminal effects do. Whether everything moved.
    fn settle(&self) -> bool {
        let moved_all = self
            .events
            .complete
            .lock_ignore_poison()
            .iter()
            .any(|complete| complete.files_skipped == 0);
        for item in self.events.source_items_done.lock_ignore_poison().iter() {
            if item.source_removed {
                clipboard::cut_paste::note_gone(&self.operation_id, &item.source_path);
            }
        }
        let ending = if moved_all {
            MoveEnding::TookEverything
        } else {
            MoveEnding::LeftSome
        };
        clipboard::cut_paste::settle_for_operation(&self.operation_id, ending);
        moved_all
    }
}

/// The whole paste: the move, and the clipboard's settle. Whether everything moved.
async fn move_read(read: &ClipboardReadResult, dest: &VolumeId) -> bool {
    let ended = start_move(read, dest, "/", ConflictResolution::Stop).await;
    ended.wait().await;
    ended.settle()
}

/// Waits for the clipboard to hold another entry than `cut`, and answers what the next paste reads.
async fn next_paste_after(cut: &[u8]) -> ClipboardReadResult {
    crate::test_support::wait_until_async(SETTLE_BUDGET, "the clipboard holds the rest", || {
        store::read_remote().is_some_and(|held| held != cut)
    })
    .await;
    paste_read(sftp(true)).await.expect("a read")
}

/// A volume's own path, POSIX-shaped on every host.
fn at(path: &str) -> AppPathBuf {
    AppPathBuf::parse(path, cmdr_fs::app_path::PathFlavor::Posix).expect("an app path")
}

async fn exists(volume: &InMemoryVolume, path: &str) -> bool {
    volume.exists(&at(path)).await
}

/// The server's volume holding `a.jpg` and `b.jpg`, and an empty destination, both registered.
async fn volumes(dest: InMemoryVolume, dest_id: &str) -> (Arc<InMemoryVolume>, Arc<InMemoryVolume>, VolumeId) {
    let source = Arc::new(InMemoryVolume::new("photos").with_root(SFTP_ROOT));
    for name in ["a.jpg", "b.jpg"] {
        source.create_file(&at(&row(name)), b"photo").await.expect("a source");
    }
    let (dest, dest_id) = (Arc::new(dest), test_volume_id(dest_id));
    get_volume_manager().force_register(&test_volume_id(SFTP_ID), Arc::clone(&source) as Arc<dyn Volume>);
    get_volume_manager().force_register(&dest_id, Arc::clone(&dest) as Arc<dyn Volume>);
    (source, dest, dest_id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_that_moved_everything_leaves_the_clipboard() {
    let _turn = TURN.lock().await;
    let (source, dest, dest_id) = volumes(InMemoryVolume::new("inbox"), "clip-dest-all").await;
    press(ClipboardIntent::Cut, &["a.jpg", "b.jpg"]).await;

    let read = paste_read(sftp(true)).await.expect("a read");
    let cut = store::read_remote().expect("reading it uses nothing up");
    assert!(move_read(&read, &dest_id).await);

    assert!(exists(&dest, "/a.jpg").await && exists(&dest, "/b.jpg").await);
    assert!(!exists(&source, &row("a.jpg")).await && !exists(&source, &row("b.jpg")).await);
    assert_eq!(store::read_remote(), None, "the cut is used up");

    store::write_remote(&cut, String::new());
    let replay = paste_read(sftp(true)).await.expect("a read");
    assert_eq!(
        doubt(&replay),
        Some(MoveDoubt::AlreadyMoved),
        "put back, it asks before it moves whatever has those names now"
    );
}

/// The person copied something else while the move ran: that copy is theirs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cut_that_moved_everything_leaves_a_newer_clipboard_alone() {
    let _turn = TURN.lock().await;
    let (_source, _dest, dest_id) = volumes(InMemoryVolume::new("inbox"), "clip-dest-newer").await;
    press(ClipboardIntent::Cut, &["a.jpg", "b.jpg"]).await;
    let read = paste_read(sftp(true)).await.expect("a read");
    press(ClipboardIntent::Copy, &["a.jpg", "b.jpg"]).await;
    let newer = store::read_remote();

    assert!(move_read(&read, &dest_id).await);
    assert_eq!(store::read_remote(), newer);
}

/// The destination takes the first file and refuses the second. Whatever didn't land is still on
/// the server, and the cut stays on the clipboard for another go.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_fails_halfway_keeps_the_originals_and_their_cut() {
    let _turn = TURN.lock().await;
    let dest = InMemoryVolume::new("inbox");
    dest.set_rename_to_failing(&at("/b.jpg"));
    let (source, dest, dest_id) = volumes(dest, "clip-dest-halfway").await;
    press(ClipboardIntent::Cut, &["a.jpg", "b.jpg"]).await;

    let cut = store::read_remote().expect("the cut");
    let read = paste_read(sftp(true)).await.expect("a read");
    assert!(!move_read(&read, &dest_id).await, "the move didn't finish");

    assert!(!exists(&dest, "/b.jpg").await, "the second file didn't land");
    assert!(exists(&source, &row("b.jpg")).await, "so its original stays");
    assert!(
        exists(&source, &row("a.jpg")).await || exists(&dest, "/a.jpg").await,
        "the first is somewhere whole"
    );
    let next = next_paste_after(&cut).await;
    let mut stayed = Vec::new();
    for name in ["a.jpg", "b.jpg"] {
        if exists(&source, &row(name)).await {
            stayed.push(row(name));
        }
    }
    assert_eq!(next.paths, stayed, "the next paste takes what stayed");
    assert!(next.is_cut && doubt(&next).is_none(), "as this run's cut");
}

/// "Skip" on a clash: the next paste moves the skipped file, wherever it goes then.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_skipped_file_stays_cut() {
    let _turn = TURN.lock().await;
    let (_source, dest, dest_id) = volumes(InMemoryVolume::new("inbox"), "clip-dest-skip").await;
    dest.create_file(&at("/a.jpg"), b"theirs").await.expect("a clash");
    press(ClipboardIntent::Cut, &["a.jpg", "b.jpg"]).await;
    let cut = store::read_remote().expect("the cut");

    let read = paste_read(sftp(true)).await.expect("a read");
    let ended = start_move(&read, &dest_id, "/", ConflictResolution::Skip).await;
    ended.wait().await;
    assert!(!ended.settle(), "one was left out");

    let next = next_paste_after(&cut).await;
    assert_eq!(next.paths, [row("a.jpg")]);
    assert!(next.is_cut && doubt(&next).is_none());
    assert_eq!(TOLD.lock_ignore_poison().last(), Some(&ended.operation_id));
}

/// Cancel within one server while the last file waits on its clash: the two that moved are off the clipboard, ❗ even
/// when a file of the same name turned up at an old place since. Nobody cut that one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_canceled_cut_keeps_what_stayed_and_no_newcomer() {
    let _turn = TURN.lock().await;
    let (source, _, _) = volumes(InMemoryVolume::new("unused"), "clip-dest-cancel").await;
    source.create_directory(&at(&row("inbox"))).await.expect("a folder");
    source
        .create_file(&at(&row("c.jpg")), b"photo")
        .await
        .expect("a source");
    source
        .create_file(&at(&row("inbox/c.jpg")), b"theirs")
        .await
        .expect("a clash");
    press(ClipboardIntent::Cut, &["a.jpg", "b.jpg", "c.jpg"]).await;
    let cut = store::read_remote().expect("the cut");

    let read = paste_read(sftp(true)).await.expect("a read");
    let ended = start_move(&read, &test_volume_id(SFTP_ID), &row("inbox"), ConflictResolution::Stop).await;
    crate::test_support::wait_until_async(SETTLE_BUDGET, "two moved, one asked", || {
        let gone = ended.events.source_items_done.lock_ignore_poison();
        gone.iter().filter(|item| item.source_removed).count() == 2
            && !ended.events.conflicts.lock_ignore_poison().is_empty()
    })
    .await;
    app_engine().cancel_write_operation(&ended.operation_id, false);
    ended.wait().await;
    source
        .create_file(&at(&row("a.jpg")), b"new")
        .await
        .expect("a newcomer");
    assert!(!ended.settle());

    let next = next_paste_after(&cut).await;
    assert_eq!(next.paths, [row("c.jpg")]);
    assert!(next.is_cut && doubt(&next).is_none());
}

/// An earlier run's cut asked before it moved, and so does its rest: ❌ a stopped move never makes it
/// this run's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_rest_of_an_earlier_runs_cut_still_asks() {
    let _turn = TURN.lock().await;
    let (_source, dest, dest_id) = volumes(InMemoryVolume::new("inbox"), "clip-dest-earlier").await;
    dest.create_file(&at("/a.jpg"), b"theirs").await.expect("a clash");
    press(ClipboardIntent::Cut, &["a.jpg", "b.jpg"]).await;
    let cut = store::read_remote().expect("the cut");
    clipboard::forget_as_a_restart_does();

    let read = paste_read(sftp(true)).await.expect("a read");
    assert_eq!(doubt(&read), Some(MoveDoubt::EarlierRun));
    let ended = start_move(&read, &dest_id, "/", ConflictResolution::Skip).await;
    ended.wait().await;
    ended.settle();

    let next = next_paste_after(&cut).await;
    assert_eq!(next.paths, [row("a.jpg")]);
    assert!(next.is_cut && doubt(&next) == Some(MoveDoubt::EarlierRun));
}

/// ⌘V in the moment between a move's end and the server's word on what stayed: the clipboard still
/// names everything, but ❌ never does the paste take a name the move already emptied.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paste_before_the_rest_is_known_leaves_a_newcomer_alone() {
    let _turn = TURN.lock().await;
    let (source, dest, dest_id) = volumes(InMemoryVolume::new("inbox"), "clip-dest-early").await;
    dest.create_file(&at("/a.jpg"), b"theirs").await.expect("a clash");
    press(ClipboardIntent::Cut, &["a.jpg", "b.jpg"]).await;
    let cut = store::read_remote().expect("the cut");

    let read = paste_read(sftp(true)).await.expect("a read");
    let ended = start_move(&read, &dest_id, "/", ConflictResolution::Skip).await;
    ended.wait().await;
    source
        .create_file(&at(&row("b.jpg")), b"new")
        .await
        .expect("a newcomer");
    ended.settle();
    next_paste_after(&cut).await;

    // The old entry again, as the clipboard has it until the answer is in.
    store::write_remote(&cut, "a.jpg\nb.jpg".to_string());
    let early = paste_read(sftp(true)).await.expect("a read");
    assert_eq!(early.paths, [row("a.jpg")]);
}

/// Two pastes of one cut: the first is canceled, the second takes the rest. ❗ The clipboard then
/// holds nothing, though the first one's end changed the entry the second was read from.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_paste_of_the_same_cut_uses_up_what_the_first_left() {
    let _turn = TURN.lock().await;
    let (_source, _dest, _) = volumes(InMemoryVolume::new("inbox"), "clip-dest-twice").await;
    press(ClipboardIntent::Cut, &["a.jpg", "b.jpg"]).await;
    let cut = store::read_remote().expect("the cut");
    let (first, second) = (
        OperationId::from_wire("op-twice-1"),
        OperationId::from_wire("op-twice-2"),
    );
    let mut sources = Vec::new();
    for operation_id in [&first, &second] {
        let read = paste_read(sftp(true)).await.expect("a read");
        sources = read.paths.iter().map(|path| at(path)).collect();
        assert!(clipboard::cut_paste::claim_for_operation(operation_id, &sources));
    }
    clipboard::cut_paste::note_gone(&first, &sources[0].wire());
    clipboard::cut_paste::settle_for_operation(&first, MoveEnding::LeftSome);
    assert_eq!(next_paste_after(&cut).await.paths, [row("b.jpg")]);

    clipboard::cut_paste::settle_for_operation(&second, MoveEnding::TookEverything);
    assert_eq!(store::read_remote(), None, "nothing is left to paste");
}

/// As the app's sink tells it, for an operation other than the paste's own.
fn took(operation_id: &str, path: &str) {
    let operation_id = OperationId::from_wire(operation_id);
    clipboard::cut_paste::note_gone(&operation_id, path);
    clipboard::cut_paste::settle_for_operation(&operation_id, MoveEnding::TookEverything);
}

/// F6 or F8 on one of the cut files: ⌘V leaves whatever has its name now where it is.
#[tokio::test]
async fn a_remote_file_another_operation_took_is_off_the_cut() {
    let _turn = TURN.lock().await;
    press(ClipboardIntent::Cut, &["a.jpg", "b.jpg"]).await;
    took("op-remote-f6", &row("a.jpg"));
    let read = paste_read(sftp(true)).await.expect("a read");
    assert_eq!(read.paths, [row("b.jpg")]);
    assert!(read.is_cut && doubt(&read).is_none(), "the other one still moves");

    took("op-remote-f8", &row("b.jpg"));
    let read = paste_read(sftp(true)).await.expect("a read");
    assert!(read.paths.is_empty() && !read.is_cut);
    assert_eq!(store::read_remote(), None, "nothing is left on the clipboard");
}

/// Retry moves the rest while the server is still being asked what stayed: the rest that lands on the
/// clipboard then is less what Retry took.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_takes_its_remote_files_off_the_rest() {
    let _turn = TURN.lock().await;
    let (_source, _dest, _) = volumes(InMemoryVolume::new("inbox"), "clip-dest-retry").await;
    press(ClipboardIntent::Cut, &["a.jpg", "b.jpg"]).await;
    let cut = store::read_remote().expect("the cut");
    let read = paste_read(sftp(true)).await.expect("a read");
    let sources: Vec<_> = read.paths.iter().map(|path| at(path)).collect();
    let paste = OperationId::from_wire("op-remote-paste");
    assert!(clipboard::cut_paste::claim_for_operation(&paste, &sources));
    clipboard::cut_paste::note_gone(&paste, &row("a.jpg"));
    took("op-remote-retry", &row("b.jpg"));
    clipboard::cut_paste::settle_for_operation(&paste, MoveEnding::LeftSome);

    let next = next_paste_after(&cut).await;
    assert!(
        next.paths.is_empty(),
        "b.jpg is there, and somebody else's: {:?}",
        next.paths
    );
}

/// The server or phone went away in the middle: whatever it can't say stays cut, and the next paste
/// asks it, then the person, ❌ never moves it unasked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn items_nobody_could_ask_about_stay_and_ask_at_the_next_paste() {
    let _turn = TURN.lock().await;
    for reported in [true, false] {
        let (source, _dest, _) = volumes(InMemoryVolume::new("inbox"), "clip-dest-unplugged").await;
        press(ClipboardIntent::Cut, &["a.jpg", "b.jpg", "c.jpg"]).await;
        let read = paste_read(sftp(true)).await.expect("a read");
        let sources: Vec<_> = read.paths.iter().map(|path| at(path)).collect();
        let paste = OperationId::from_wire(if reported { "op-unplugged-1" } else { "op-unplugged-0" });
        assert!(clipboard::cut_paste::claim_for_operation(&paste, &sources));
        if reported {
            clipboard::cut_paste::note_gone(&paste, &row("a.jpg"));
        }
        let mark = EntryMark::of(&store::read_remote().expect("the cut"));
        get_volume_manager().unregister(&test_volume_id(SFTP_ID));
        clipboard::cut_paste::settle_for_operation(&paste, MoveEnding::LeftSome);
        crate::test_support::wait_until_async(SETTLE_BUDGET, "the end is settled", || {
            !clipboard::cut_paste::unsure_of(&mark, &[row("b.jpg")]).is_empty()
                && (!reported || store::read_remote().is_some_and(|held| EntryMark::of(&held) != mark))
        })
        .await;

        // Still silent: they stay, and the paste asks.
        let silent = paste_read(sftp(true)).await.expect("a read");
        assert!(silent.is_cut && doubt(&silent) == Some(MoveDoubt::LastMoveUnclear));
        assert_eq!(silent.paths.len(), if reported { 2 } else { 3 });

        // Back again, and it knows: `c.jpg` was never there, so it had moved.
        get_volume_manager().force_register(&test_volume_id(SFTP_ID), Arc::clone(&source) as Arc<dyn Volume>);
        let back = paste_read(sftp(true)).await.expect("a read");
        assert!(back.is_cut && doubt(&back) == Some(MoveDoubt::LastMoveUnclear));
        let expected = if reported {
            vec![row("b.jpg")]
        } else {
            vec![row("a.jpg"), row("b.jpg")]
        };
        assert_eq!(back.paths, expected, "reported: {reported}");
    }
}

/// While it asks a phone what's still there, the paste says so, ❌ never for a server or for this
/// computer's drives.
#[tokio::test]
async fn a_paste_that_asks_a_phone_says_so() {
    let _turn = TURN.lock().await;
    let of_kind = |kind: VolumeKind| {
        let mut facts = sftp(true);
        facts.volumes[0].kind = kind;
        facts
    };
    let checked = || CHECKED_A_PHONE.load(Ordering::SeqCst);
    let before = checked();
    press(ClipboardIntent::Cut, &["a.jpg"]).await;
    paste_read(of_kind(VolumeKind::Adb)).await.expect("a read");
    assert_eq!(checked(), before, "nothing is unclear, so nothing is asked");

    let mark = EntryMark::of(&store::read_remote().expect("the cut"));
    clipboard::cut_paste::note_unsure(&mark, vec![row("a.jpg")]);
    paste_read(sftp(true)).await.expect("a read");
    assert_eq!(checked(), before, "a server is no phone");
    paste_read(of_kind(VolumeKind::Adb)).await.expect("a read");
    assert_eq!(checked(), before + 1);

    for (kind, is_a_phone) in [
        (VolumeKind::Mtp, true),
        (VolumeKind::Local, false),
        (VolumeKind::Smb, false),
    ] {
        let asked = clipboard_rest::is_a_phone(&of_kind(kind), &test_volume_id(SFTP_ID));
        assert_eq!(asked, is_a_phone, "{kind:?}");
    }
}

/// A phone can take minutes to say what a stopped move left. ⌘V until then asks the person.
#[tokio::test]
async fn a_paste_asks_while_the_source_hasnt_answered() {
    let _turn = TURN.lock().await;
    press(ClipboardIntent::Cut, &["a.jpg", "b.jpg"]).await;
    let mark = EntryMark::of(&store::read_remote().expect("the cut"));
    // Two moves of it stopped, and each asks.
    for _ in 0..2 {
        clipboard::entry_is_asked_about(&mark);
    }
    clipboard::entry_is_known(&mark);
    assert_eq!(
        doubt(&paste_read(sftp(true)).await.expect("a read")),
        Some(MoveDoubt::LastMoveUnclear)
    );
    clipboard::entry_is_known(&mark);
    assert_eq!(doubt(&paste_read(sftp(true)).await.expect("a read")), None);
}

/// What a finished end told the windows about `operation_id`.
fn times_told(operation_id: &OperationId) -> usize {
    TOLD.lock_ignore_poison()
        .iter()
        .filter(|told| *told == operation_id)
        .count()
}

/// The clipboard holds an entry, and ❌ none of what's on it is the cut's: another operation took the rest, or
/// nobody knows whether it moved. So nobody says that pasting again moves it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_rest_that_isnt_surely_there_isnt_spoken_of() {
    let _turn = TURN.lock().await;
    for (id, unplugged, retried) in [
        ("op-rest-there", false, false),
        ("op-rest-retried", false, true),
        ("op-rest-unplugged", true, false),
    ] {
        let (_source, _dest, _) = volumes(InMemoryVolume::new("inbox"), "clip-dest-told").await;
        press(ClipboardIntent::Cut, &["a.jpg", "b.jpg"]).await;
        let cut = store::read_remote().expect("the cut");
        let read = paste_read(sftp(true)).await.expect("a read");
        let sources: Vec<_> = read.paths.iter().map(|path| at(path)).collect();
        let paste = OperationId::from_wire(id);
        assert!(clipboard::cut_paste::claim_for_operation(&paste, &sources));
        clipboard::cut_paste::note_gone(&paste, &row("a.jpg"));
        if retried {
            took("op-rest-retry", &row("b.jpg"));
        }
        if unplugged {
            get_volume_manager().unregister(&test_volume_id(SFTP_ID));
        }
        clipboard::cut_paste::settle_for_operation(&paste, MoveEnding::LeftSome);
        next_paste_after(&cut).await;
        assert_eq!(times_told(&paste), usize::from(!unplugged && !retried), "{id}");
    }
}

/// Both cut items are still in their place whole, a folder that arrived in part among them: that's a rest too, and
/// ❗ not where the move brought nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remote_cut_that_arrived_in_part_is_spoken_of_as_a_rest() {
    let _turn = TURN.lock().await;
    for (id, ending, told) in [
        ("op-part-arrived", MoveEnding::SomeArrived, 1),
        ("op-none-arrived", MoveEnding::LeftSome, 0),
    ] {
        let (_source, _dest, _) = volumes(InMemoryVolume::new("inbox"), "clip-dest-part").await;
        press(ClipboardIntent::Cut, &["a.jpg", "b.jpg"]).await;
        let read = paste_read(sftp(true)).await.expect("a read");
        let sources: Vec<_> = read.paths.iter().map(|path| at(path)).collect();
        let paste = OperationId::from_wire(id);
        assert!(clipboard::cut_paste::claim_for_operation(&paste, &sources));
        clipboard::cut_paste::settle_for_operation(&paste, ending);
        crate::test_support::wait_until_async(SETTLE_BUDGET, "the source answered", || {
            let held = store::read_held().expect("the cut stays on the clipboard");
            let mark = EntryMark::of(&held.bytes);
            let is_known = clipboard::doubt_about_entry(Some((&mark, held.write_count))).is_none();
            is_known && times_told(&paste) == told
        })
        .await;

        let again = paste_read(sftp(true)).await.expect("a read");
        assert_eq!(
            (again.is_cut, again.paths),
            (true, read.paths),
            "{id}: all of it stays cut"
        );
        assert_eq!(doubt(&paste_read(sftp(true)).await.expect("a read")), None, "{id}");
        assert_eq!(times_told(&paste), told, "❗ {id}");
    }
}

/// A newer copy took the clipboard while the move ran: there's no rest on it to speak of.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_newer_copy_leaves_no_remote_rest_to_tell_of() {
    let _turn = TURN.lock().await;
    let (_source, _dest, _) = volumes(InMemoryVolume::new("inbox"), "clip-dest-moved-on").await;
    press(ClipboardIntent::Cut, &["a.jpg", "b.jpg"]).await;
    let mark = EntryMark::of(&store::read_remote().expect("the cut"));
    let read = paste_read(sftp(true)).await.expect("a read");
    let sources: Vec<_> = read.paths.iter().map(|path| at(path)).collect();
    let paste = OperationId::from_wire("op-rest-moved-on");
    assert!(clipboard::cut_paste::claim_for_operation(&paste, &sources));
    clipboard::cut_paste::note_gone(&paste, &row("a.jpg"));
    press(ClipboardIntent::Copy, &["a.jpg", "b.jpg"]).await;
    let newer = store::read_remote();
    let ends = store::ends();
    clipboard::cut_paste::settle_for_operation(&paste, MoveEnding::LeftSome);
    crate::test_support::wait_until_async(SETTLE_BUDGET, "the end reaches the clipboard", || store::ends() > ends)
        .await;
    assert_ne!(clipboard::cut_paste::entry_now(&mark), Some(mark), "the cut's end came");
    assert_eq!(store::read_remote(), newer);
    assert_eq!(times_told(&paste), 0);
}

#[path = "clipboard_remote_again_test.rs"]
mod clipboard_remote_again_test;

// A phone as the app meets it: its rows are `/Documents/x`, and the cut names them `mtp://…`.
#[cfg(all(any(target_os = "macos", target_os = "linux"), feature = "virtual-mtp"))]
#[path = "clipboard_phone_cut_test.rs"]
mod clipboard_phone_cut_test;

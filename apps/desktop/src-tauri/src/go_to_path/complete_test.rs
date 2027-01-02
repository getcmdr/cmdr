//! Tab over a real scratch disk, a server that isn't there, and drives that never answer. The rules
//! themselves are a table in `cmdr_fs::path_completion`.

use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering as Atomic};
use std::time::{Duration, Instant};

use cmdr_fs::app_path::{AppPathBuf, PathFlavor};
use cmdr_fs::volume::{InMemoryVolume, Volume};

use super::super::over;
use super::super::tests::disk;
use super::*;
use crate::test_support::{AppTestDir, WedgedVolume};

fn asked(input: &str, base_dir: &str, ask: CompletionAsk, question: &str) -> Asked {
    Asked {
        input: input.to_owned(),
        base_dir: base_dir.to_owned(),
        ask,
        question: question.to_owned(),
    }
}

async fn ignores_case(_path: String) -> Folding {
    Folding::Folded
}

/// One Tab, over `host`, from a pane on `base`.
async fn tab(input: &str, base: &str, host: &AppHost) -> PathCompletion {
    let ask = asked(input, base, CompletionAsk::Fill, "one");
    Completions::default().answer(ask, host, ignores_case, str::cmp).await
}

fn filled(text: &str) -> PathCompletion {
    PathCompletion::Filled { text: text.to_owned() }
}

/// The listed paths, and how many there are.
fn listed(answer: PathCompletion) -> (Vec<String>, u32) {
    let PathCompletion::Several { folders, total, .. } = answer else {
        panic!("not a list: {answer:?}");
    };
    (folders.into_iter().map(|folder| folder.path).collect(), total)
}

/// A pane's folder that's a path on every OS: `/x` is none on Windows.
const ON_A_SERVER: &str = "sftp://testnas.local:22/srv";

/// Any path is on `volume`, within `budget`.
fn host_on(volume: Arc<dyn Volume>, budget: Duration) -> AppHost {
    over(move |_| Some(Arc::clone(&volume)), budget)
}

#[tokio::test]
async fn the_folders_on_the_disk_complete_and_files_dont() {
    let dir = AppTestDir::new("tab-disk");
    fs::create_dir_all(dir.native().join("Photos/2026")).expect("folders");
    fs::create_dir(dir.native().join(".cache")).expect("a folder");
    fs::write(dir.native().join("phone.txt"), b"hi").expect("a file");
    let base = dir.app_path().wire().into_owned();

    assert_eq!(tab("./ph", &base, &disk()).await, filled("./Photos/"));
    assert_eq!(tab("Photos/2", &base, &disk()).await, filled("Photos/2026/"));
    assert_eq!(tab("Photos/../ph", &base, &disk()).await, filled("Photos/../Photos/"));
    assert_eq!(
        tab(&format!("{base}/ph"), "/", &disk()).await,
        filled(&format!("{base}/Photos/"))
    );
    assert_eq!(tab("./.", &base, &disk()).await, filled("./.cache/"));
    for nothing in ["./x", "nope/x", "phone.txt/x", "plain", ""] {
        assert_eq!(
            tab(nothing, &base, &disk()).await,
            PathCompletion::Nothing,
            "{nothing:?}"
        );
    }
}

/// The dialog on a Mac opens on a pane that can stand on `~` as such.
#[tokio::test]
async fn the_home_folder_completes_as_a_tilde() {
    let separator = std::path::MAIN_SEPARATOR;
    assert_eq!(tab("~", "~", &disk()).await, filled(&format!("~{separator}")));
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_to_a_folder_is_a_folder() {
    let dir = AppTestDir::new("tab-link");
    fs::create_dir(dir.native().join("target")).expect("a folder");
    std::os::unix::fs::symlink(dir.native().join("target"), dir.native().join("shortcut")).expect("a link");
    let base = dir.app_path().wire().into_owned();
    assert_eq!(tab("./sh", &base, &disk()).await, filled("./shortcut/"));
}

#[tokio::test]
async fn a_folder_on_a_server_completes_from_its_pane() {
    let server = InMemoryVolume::new("Test server").with_root("sftp://testnas.local:22");
    for folder in ["srv", "srv/media", "srv/meetings", "srv/music"] {
        let path = AppPathBuf::from_wire(&format!("sftp://testnas.local:22/{folder}")).expect("a path");
        server.create_directory(&path).await.expect("a folder");
    }
    let host = host_on(Arc::new(server), Duration::from_secs(10));
    let base = ON_A_SERVER;
    assert_eq!(tab("./mu", base, &host).await, filled("./music/"));
    let (paths, total) = listed(tab("./me", base, &host).await);
    assert_eq!(total, 2);
    assert_eq!(paths, [format!("{base}/media"), format!("{base}/meetings")]);
}

/// A server nobody is connected to is never dialed for a Tab.
#[tokio::test]
async fn a_server_that_isnt_connected_has_nothing_to_offer() {
    let host = over(|_| None, Duration::from_secs(10));
    assert_eq!(tab("./a", ON_A_SERVER, &host).await, PathCompletion::Nothing);
}

/// ❗ "No answer" is not "nothing": the dialog moves on from the second, and says the first.
#[tokio::test]
async fn a_hung_drive_answers_in_time_that_it_didnt() {
    let host = host_on(Arc::new(WedgedVolume::new("Hung share")), Duration::from_millis(50));
    let started = Instant::now();
    assert_eq!(tab("./a", ON_A_SERVER, &host).await, PathCompletion::NoAnswer);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?}",
        started.elapsed()
    );
}

/// Typing on, closing the dialog, and a newer Tab each end the read before its deadline.
#[tokio::test]
async fn a_read_nobody_waits_for_ends_at_once() {
    let hung = || host_on(Arc::new(WedgedVolume::new("Hung share")), Duration::from_mins(1));
    let completions = Completions::default();
    let started = Instant::now();
    let (first, second, ()) = tokio::join!(
        async {
            let ask = asked("./a", ON_A_SERVER, CompletionAsk::Fill, "first");
            completions.answer(ask, &hung(), ignores_case, str::cmp).await
        },
        async {
            let ask = asked("./ab", ON_A_SERVER, CompletionAsk::Fill, "second");
            completions.answer(ask, &hung(), ignores_case, str::cmp).await
        },
        async {
            // Both reads are under way by now: `join!` starts them in order.
            // Not the newest: a no-op.
            completions.stop("first");
            completions.stop("second");
        }
    );
    assert_eq!((first, second), (PathCompletion::NoAnswer, PathCompletion::NoAnswer));
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "took {:?}",
        started.elapsed()
    );
}

/// A phone would list its whole folder again for every letter.
#[tokio::test]
async fn letters_narrow_the_list_from_memory_and_tab_reads_anew() {
    let dir = AppTestDir::new("tab-narrow");
    for name in ["Documents", "Downloads", "Music"] {
        fs::create_dir(dir.native().join(name)).expect("a folder");
    }
    let base = dir.app_path().wire().into_owned();
    let reads = AtomicUsize::new(0);
    let counting = |_path: String| {
        reads.fetch_add(1, Atomic::Relaxed);
        async { Folding::Folded }
    };
    let completions = Completions::default();
    let ask = async |input: &str, ask, question: &str| {
        completions
            .answer(asked(input, &base, ask, question), &disk(), counting, str::cmp)
            .await
    };

    assert_eq!(listed(ask("./", CompletionAsk::Fill, "1").await).1, 3);
    fs::create_dir(dir.native().join("Dormant")).expect("a folder");
    assert_eq!(listed(ask("./do", CompletionAsk::Narrow, "2").await).1, 2);
    assert_eq!(listed(ask("./doc", CompletionAsk::Narrow, "3").await).1, 1);
    assert_eq!(reads.load(Atomic::Relaxed), 1);

    // Tab sees what came since, and a folder nobody lists any more is read again.
    assert_eq!(listed(ask("./do", CompletionAsk::Fill, "4").await).1, 3);
    assert_eq!(reads.load(Atomic::Relaxed), 2);
    completions.stop("4");
    assert_eq!(listed(ask("./do", CompletionAsk::Narrow, "5").await).1, 3);
    assert_eq!(reads.load(Atomic::Relaxed), 3);
}

/// A phone's rows count from its storage, and a same-named sibling's keeps the segment that says
/// which of them it is: without it, both rows would name neither folder.
#[test]
fn a_phones_row_goes_under_the_folder_it_was_listed_in() {
    let folder = AppPathBuf::from_wire("mtp://test-phone/65537/DCIM").expect("a folder");
    let pick = twin_path::pick_segment(42);
    for (row, expected) in [
        (
            "/DCIM/Camera".to_owned(),
            "mtp://test-phone/65537/DCIM/Camera".to_owned(),
        ),
        (
            format!("/DCIM/{pick}/Camera"),
            format!("mtp://test-phone/65537/DCIM/{pick}/Camera"),
        ),
    ] {
        let row = AppPathBuf::parse(&row, PathFlavor::Posix).expect("a row");
        let placed = row_under(&folder, &row).expect("a path");
        assert_eq!(placed.wire(), expected);
    }
}

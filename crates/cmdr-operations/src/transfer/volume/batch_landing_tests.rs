//! One batch whose items land on the same name: two sources whose names differ
//! only in Unicode form (`café` composed and decomposed, which a byte-exact
//! share or phone holds side by side), or one name selected from two folders.
//!
//! ❗ Regression anchor (#1691, found by the generated-sequences harness): a
//! cross-volume move of the two twins into an empty folder under Overwrite
//! landed the first, swept its source, and then let the second overwrite it as
//! a look-alike clash. The first file's bytes were on neither side. An
//! Overwrite consents to replacing what was at the destination BEFORE the
//! operation, ❌ never an item the same operation just put there, so the later
//! item is skipped (its source stays) and Rename keeps both. Every cell ends by
//! checking that each source's bytes are still somewhere the user can find.
//! The rule: `../DETAILS.md` § "An item the batch itself placed".

use super::super::conflict_responder_test_support::{ConflictResponderSink, file_conflict_count};
use super::move_same::move_within_same_volume_with_progress;
use super::{copy_volumes_with_progress, move_volumes_with_progress};
use crate::state::WriteOperationState;
use crate::testing::TestOperations;
use crate::types::{ConflictResolution, VolumeCopyConfig};
use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::volume::{InMemoryVolume, Volume};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const CAFE_NFC: &str = "caf\u{e9}.txt";
const CAFE_NFD: &str = "cafe\u{301}.txt";
const FOTOK_NFC: &str = "fot\u{f3}k";
const FOTOK_NFD: &str = "foto\u{301}k";
/// Longer than its twin, which lands first (its bytes sort first), so
/// "Overwrite all smaller" holds for the clash.
const COMPOSED: &str = "THE COMPOSED TWIN, THE LONGER ONE";
const DECOMPOSED: &str = "DECOMPOSED";
const THE_USERS: &str = "THE USER'S FILE";

fn volume(name: &str) -> Arc<InMemoryVolume> {
    Arc::new(InMemoryVolume::new(name).with_space_info(10_000_000, 10_000_000))
}

fn app(path: &str) -> &AppPath {
    AppPath::from_normalized(path).expect("a canonical path")
}

async fn put(volume: &InMemoryVolume, path: &str, content: &str) {
    volume.create_file(app(path), content.as_bytes()).await.unwrap();
}

async fn mkdir(volume: &InMemoryVolume, path: &str) {
    volume.create_directory(app(path)).await.unwrap();
}

/// Every file `volume` holds under `dir`, by content.
async fn contents_under(volume: &InMemoryVolume, dir: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![dir.to_owned()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = volume.list_directory(app(&folder), None).await else {
            continue;
        };
        for entry in entries {
            if entry.is_directory {
                folders.push(entry.path.wire().into_owned());
                continue;
            }
            let mut stream = volume.open_read_stream(app(&entry.path.wire())).await.unwrap();
            let mut bytes = Vec::new();
            while let Some(Ok(chunk)) = stream.next_chunk().await {
                bytes.extend_from_slice(&chunk);
            }
            found.push(String::from_utf8(bytes).unwrap());
        }
    }
    found.sort();
    found
}

/// Both twins' bytes, wherever they ended up across `volumes`.
async fn survivors(volumes: &[&InMemoryVolume]) -> BTreeSet<String> {
    let mut all = BTreeSet::new();
    for volume in volumes {
        all.extend(contents_under(volume, "/").await);
    }
    all
}

fn both_twins() -> BTreeSet<String> {
    BTreeSet::from([COMPOSED.to_owned(), DECOMPOSED.to_owned()])
}

fn config(policy: ConflictResolution) -> VolumeCopyConfig {
    VolumeCopyConfig {
        conflict_resolution: policy,
        progress_interval_ms: 0,
        ..VolumeCopyConfig::default()
    }
}

fn state(engine: &TestOperations) -> Arc<WriteOperationState> {
    Arc::new(engine.new_operation_state(Duration::from_millis(0)))
}

#[derive(Clone, Copy)]
enum Kind {
    Copy,
    MoveAcross,
}

/// Runs `kind` from `source` to `dest`'s `/inbox` under `policy`, answering any
/// prompt with `answer` (apply to all off). Hands back the sink and the state.
async fn run(
    kind: Kind,
    source: &Arc<InMemoryVolume>,
    sources: &[&str],
    dest: &Arc<InMemoryVolume>,
    policy: ConflictResolution,
    answer: ConflictResolution,
) -> (Arc<ConflictResponderSink>, Arc<WriteOperationState>) {
    let engine = TestOperations::new();
    let state = state(&engine);
    let events = Arc::new(ConflictResponderSink::new(&state, answer, false));
    let paths: Vec<AppPathBuf> = sources.iter().map(|source| app(source).to_owned()).collect();
    let (source_dyn, dest_dyn) = (
        Arc::clone(source) as Arc<dyn Volume>,
        Arc::clone(dest) as Arc<dyn Volume>,
    );
    let outcome = match kind {
        Kind::Copy => {
            copy_volumes_with_progress(
                events.clone(),
                "op-batch-landing",
                &state,
                source_dyn,
                &paths,
                dest_dyn,
                app("/inbox"),
                &config(policy),
            )
            .await
        }
        Kind::MoveAcross => {
            move_volumes_with_progress(
                events.clone(),
                "op-batch-landing",
                &state,
                source_dyn,
                &paths,
                dest_dyn,
                app("/inbox"),
                &config(policy),
            )
            .await
        }
    };
    if let Err(failure) = outcome {
        panic!(
            "{policy:?}: the batch must settle its own clash, got {:?}",
            failure.error
        );
    }
    (events, state)
}

/// The two form twins at the source's root, and an empty `/inbox` to land in.
async fn twins() -> (Arc<InMemoryVolume>, Arc<InMemoryVolume>) {
    let source = volume("Source");
    put(&source, &format!("/{CAFE_NFC}"), COMPOSED).await;
    put(&source, &format!("/{CAFE_NFD}"), DECOMPOSED).await;
    let dest = volume("Dest");
    mkdir(&dest, "/inbox").await;
    (source, dest)
}

fn twin_sources() -> [String; 2] {
    [format!("/{CAFE_NFC}"), format!("/{CAFE_NFD}")]
}

async fn move_twins_across(policy: ConflictResolution, answer: ConflictResolution) -> BTreeSet<String> {
    let (source, dest) = twins().await;
    let sources = twin_sources();
    let sources: Vec<&str> = sources.iter().map(String::as_str).collect();
    run(Kind::MoveAcross, &source, &sources, &dest, policy, answer).await;
    survivors(&[&source, &dest]).await
}

/// The finding itself: under Overwrite the first twin used to be on neither side.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_of_two_form_twins_under_overwrite_keeps_both() {
    let (source, dest) = twins().await;
    let sources = twin_sources();
    let sources: Vec<&str> = sources.iter().map(String::as_str).collect();

    let (events, state) = run(
        Kind::MoveAcross,
        &source,
        &sources,
        &dest,
        ConflictResolution::Overwrite,
        ConflictResolution::Skip,
    )
    .await;

    assert_eq!(
        survivors(&[&source, &dest]).await,
        both_twins(),
        "no twin's bytes are lost"
    );
    assert_eq!(contents_under(&dest, "/inbox").await.len(), 1, "one entry at the name");
    assert_eq!(
        contents_under(&source, "/").await.len(),
        1,
        "the twin that didn't land keeps its source"
    );
    assert_eq!(
        file_conflict_count(&events.inner),
        0,
        "nobody is asked about the batch's own item"
    );
    let complete = events.inner.complete.lock_ignore_poison();
    assert_eq!(complete[0].files_skipped, 1, "the twin that stayed is reported skipped");
    drop(complete);
    assert_eq!(state.skipped_totals().0, 1);
}

/// A Stop prompt can't be answered with an Overwrite that destroys the batch's
/// own landing: the clash is settled without asking.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_of_two_form_twins_under_stop_answered_overwrite_keeps_both() {
    assert_eq!(
        move_twins_across(ConflictResolution::Stop, ConflictResolution::Overwrite).await,
        both_twins()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_of_two_form_twins_under_overwrite_smaller_keeps_both() {
    assert_eq!(
        move_twins_across(ConflictResolution::OverwriteSmaller, ConflictResolution::Skip).await,
        both_twins()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_of_two_form_twins_under_skip_keeps_both() {
    assert_eq!(
        move_twins_across(ConflictResolution::Skip, ConflictResolution::Skip).await,
        both_twins()
    );
}

/// Rename lands both, the later under a ` (1)` name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_of_two_form_twins_under_rename_lands_both() {
    let (source, dest) = twins().await;
    let sources = twin_sources();
    let sources: Vec<&str> = sources.iter().map(String::as_str).collect();

    run(
        Kind::MoveAcross,
        &source,
        &sources,
        &dest,
        ConflictResolution::Rename,
        ConflictResolution::Skip,
    )
    .await;

    assert_eq!(contents_under(&dest, "/inbox").await.len(), 2, "both landed");
    assert_eq!(survivors(&[&dest]).await, both_twins());
    assert!(contents_under(&source, "/").await.is_empty(), "both moved");
}

/// A copy never loses bytes here (its sources stay), but it follows the same
/// rule: the later twin doesn't replace the one the copy just put there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_of_two_form_twins_under_overwrite_keeps_the_first_landing() {
    let (source, dest) = twins().await;
    let sources = twin_sources();
    let sources: Vec<&str> = sources.iter().map(String::as_str).collect();

    let (events, _state) = run(
        Kind::Copy,
        &source,
        &sources,
        &dest,
        ConflictResolution::Overwrite,
        ConflictResolution::Skip,
    )
    .await;

    let landed = contents_under(&dest, "/inbox").await;
    assert_eq!(landed.len(), 1, "one entry at the name, got {landed:?}");
    assert_eq!(contents_under(&source, "/").await.len(), 2, "a copy keeps its sources");
    assert_eq!(events.inner.complete.lock_ignore_poison()[0].files_skipped, 1);
}

/// One name selected from two folders (a search result, an agent's list).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_of_one_name_from_two_folders_under_overwrite_keeps_both() {
    let source = volume("Source");
    mkdir(&source, "/a").await;
    mkdir(&source, "/b").await;
    put(&source, "/a/x.txt", COMPOSED).await;
    put(&source, "/b/x.txt", DECOMPOSED).await;
    let dest = volume("Dest");
    mkdir(&dest, "/inbox").await;

    run(
        Kind::MoveAcross,
        &source,
        &["/a/x.txt", "/b/x.txt"],
        &dest,
        ConflictResolution::Overwrite,
        ConflictResolution::Skip,
    )
    .await;

    assert_eq!(survivors(&[&source, &dest]).await, both_twins());
}

/// Two twin FOLDERS merge (dir-vs-dir is never a conflict), and the files
/// inside them clash one level down: the batch's own landing is safe there too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_of_two_form_twin_folders_under_overwrite_keeps_both_files_inside() {
    let source = volume("Source");
    mkdir(&source, &format!("/{FOTOK_NFC}")).await;
    mkdir(&source, &format!("/{FOTOK_NFD}")).await;
    put(&source, &format!("/{FOTOK_NFC}/x.txt"), COMPOSED).await;
    put(&source, &format!("/{FOTOK_NFD}/x.txt"), DECOMPOSED).await;
    let dest = volume("Dest");
    mkdir(&dest, "/inbox").await;

    run(
        Kind::MoveAcross,
        &source,
        &[&format!("/{FOTOK_NFC}"), &format!("/{FOTOK_NFD}")],
        &dest,
        ConflictResolution::Overwrite,
        ConflictResolution::Skip,
    )
    .await;

    assert_eq!(survivors(&[&source, &dest]).await, both_twins());
}

/// The rule is about the batch's OWN landings: a file the user had at the
/// destination is still replaced under Overwrite, in the same batch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_users_file_is_still_overwritten_beside_the_twins() {
    let (source, dest) = twins().await;
    put(&source, "/report.txt", "NEW REPORT").await;
    put(&dest, "/inbox/report.txt", THE_USERS).await;
    let sources = twin_sources();
    let mut sources: Vec<&str> = sources.iter().map(String::as_str).collect();
    sources.push("/report.txt");

    run(
        Kind::MoveAcross,
        &source,
        &sources,
        &dest,
        ConflictResolution::Overwrite,
        ConflictResolution::Skip,
    )
    .await;

    let landed = contents_under(&dest, "/inbox").await;
    assert!(landed.contains(&"NEW REPORT".to_owned()), "{landed:?}");
    assert!(
        !landed.contains(&THE_USERS.to_owned()),
        "the user's file was replaced, as asked"
    );
    assert_eq!(survivors(&[&source, &dest]).await, {
        let mut expected = both_twins();
        expected.insert("NEW REPORT".to_owned());
        expected
    });
}

/// A same-volume move renames each source in, so the first twin's source is
/// gone the moment it lands: the later one must not replace it either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_same_volume_move_of_two_form_twins_under_overwrite_keeps_both() {
    for policy in [ConflictResolution::Overwrite, ConflictResolution::Stop] {
        let volume = volume("Share");
        put(&volume, &format!("/{CAFE_NFC}"), COMPOSED).await;
        put(&volume, &format!("/{CAFE_NFD}"), DECOMPOSED).await;
        mkdir(&volume, "/inbox").await;
        let engine = TestOperations::new();
        let state = state(&engine);
        let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Overwrite, false));

        move_within_same_volume_with_progress(
            events.clone(),
            "op-batch-landing-same",
            &state,
            Arc::clone(&volume) as Arc<dyn Volume>,
            &crate::testing::app_paths_of(&[
                PathBuf::from(format!("/{CAFE_NFC}")),
                PathBuf::from(format!("/{CAFE_NFD}")),
            ]),
            &crate::testing::app_path_of(Path::new("/inbox")),
            &config(policy),
        )
        .await
        .unwrap_or_else(|e| panic!("{policy:?}: {e:?}"));

        assert_eq!(survivors(&[&volume]).await, both_twins(), "{policy:?}");
    }
}

/// The same with one name from two folders, and with twin folders merging.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_same_volume_move_of_one_name_twice_under_overwrite_keeps_both() {
    let volume = volume("Share");
    for dir in ["/a", "/b", "/inbox"] {
        mkdir(&volume, dir).await;
    }
    put(&volume, "/a/x.txt", COMPOSED).await;
    put(&volume, "/b/x.txt", DECOMPOSED).await;
    let engine = TestOperations::new();
    let state = state(&engine);
    let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Skip, false));

    move_within_same_volume_with_progress(
        events.clone(),
        "op-batch-landing-same-dup",
        &state,
        Arc::clone(&volume) as Arc<dyn Volume>,
        &crate::testing::app_paths_of(&[PathBuf::from("/a/x.txt"), PathBuf::from("/b/x.txt")]),
        &crate::testing::app_path_of(Path::new("/inbox")),
        &config(ConflictResolution::Overwrite),
    )
    .await
    .unwrap();

    assert_eq!(survivors(&[&volume]).await, both_twins());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_same_volume_move_of_twin_folders_under_overwrite_keeps_both_files_inside() {
    let volume = volume("Share");
    for dir in [format!("/{FOTOK_NFC}"), format!("/{FOTOK_NFD}"), "/inbox".to_owned()] {
        mkdir(&volume, &dir).await;
    }
    put(&volume, &format!("/{FOTOK_NFC}/x.txt"), COMPOSED).await;
    put(&volume, &format!("/{FOTOK_NFD}/x.txt"), DECOMPOSED).await;
    let engine = TestOperations::new();
    let state = state(&engine);
    let events = Arc::new(ConflictResponderSink::new(&state, ConflictResolution::Skip, false));

    move_within_same_volume_with_progress(
        events.clone(),
        "op-batch-landing-same-folders",
        &state,
        Arc::clone(&volume) as Arc<dyn Volume>,
        &crate::testing::app_paths_of(&[
            PathBuf::from(format!("/{FOTOK_NFC}")),
            PathBuf::from(format!("/{FOTOK_NFD}")),
        ]),
        &crate::testing::app_path_of(Path::new("/inbox")),
        &config(ConflictResolution::Overwrite),
    )
    .await
    .unwrap();

    assert_eq!(survivors(&[&volume]).await, both_twins());
}

/// Both twins inside ONE source folder, onto a share that composes new names:
/// each is spelled NFC there, so the second lands on the first's name.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_of_a_folder_holding_both_form_twins_onto_a_composing_share_keeps_both() {
    for policy in [
        ConflictResolution::Overwrite,
        ConflictResolution::Skip,
        ConflictResolution::Rename,
    ] {
        let source = volume("Source");
        mkdir(&source, "/album").await;
        put(&source, &format!("/album/{CAFE_NFC}"), COMPOSED).await;
        put(&source, &format!("/album/{CAFE_NFD}"), DECOMPOSED).await;
        let dest = Arc::new(
            InMemoryVolume::new("Share")
                .with_space_info(10_000_000, 10_000_000)
                .with_composed_new_names(),
        );
        mkdir(&dest, "/inbox").await;

        run(
            Kind::MoveAcross,
            &source,
            &["/album"],
            &dest,
            policy,
            ConflictResolution::Skip,
        )
        .await;

        assert_eq!(survivors(&[&source, &dest]).await, both_twins(), "{policy:?}");
    }
}

/// Both twins selected, onto a share that composes new names: the second's
/// new name is the first's landing, exactly.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn both_form_twins_selected_onto_a_composing_share_keep_both() {
    for kind in [Kind::Copy, Kind::MoveAcross] {
        for policy in [
            ConflictResolution::Overwrite,
            ConflictResolution::Skip,
            ConflictResolution::Rename,
        ] {
            let (source, _) = twins().await;
            let dest = Arc::new(
                InMemoryVolume::new("Share")
                    .with_space_info(10_000_000, 10_000_000)
                    .with_composed_new_names(),
            );
            mkdir(&dest, "/inbox").await;
            let sources = twin_sources();
            let sources: Vec<&str> = sources.iter().map(String::as_str).collect();

            run(kind, &source, &sources, &dest, policy, ConflictResolution::Skip).await;

            assert_eq!(survivors(&[&source, &dest]).await, both_twins(), "{policy:?}");
        }
    }
}

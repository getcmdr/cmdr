//! A copy or move between two volumes that spell names differently (#1244): one in raw
//! bytes, one in UTF-16 units. A name holding an escape-range code point as TEXT is a name
//! both can hold, so it lands as that same text; one that isn't text (a raw byte, a lone
//! surrogate) is refused typed and its source stays, ❌ never a look-alike.
//!
//! Every ordered pair of backend kinds runs, over names generated from the edges of both
//! escape ranges. Each volume here refuses the other alphabet's escapes at its own boundary
//! (`InMemoryVolume::with_own_alphabet_only`), as the real ones do. The rule itself, over
//! arbitrary names: `cmdr_fs`'s `app_path/respell_test.rs`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::{AppNameBuf, AppPath, AppPathBuf, Namer, PathArithmetic};
use cmdr_fs::volume::{BackendKind, InMemoryVolume, Volume};
use cmdr_fs::{app_path, testing::AppTestDir};

use super::super::conflict_responder_test_support::ConflictResponderSink;
use super::{copy_volumes_with_progress, move_volumes_with_progress};
use crate::testing::TestOperations;
use crate::types::{ConflictResolution, VolumeCopyConfig, WriteOperationError};
use cmdr_fs::ignore_poison::IgnorePoison;

/// Every backend kind a file can be copied onto or off, both alphabets several times over.
const KINDS: [BackendKind; 9] = [
    BackendKind::Local,
    BackendKind::Smb,
    BackendKind::Mtp,
    BackendKind::Sftp,
    BackendKind::Webdav,
    BackendKind::S3,
    BackendKind::Nfs,
    BackendKind::Adb,
    BackendKind::Archive,
];

fn volume(kind: BackendKind) -> Arc<InMemoryVolume> {
    let volume = InMemoryVolume::new("v")
        .with_space_info(10_000_000, 10_000_000)
        .with_backend_kind(kind)
        .with_own_alphabet_only();
    Arc::new(volume)
}

/// Names from every pairing of the pieces that matter, all different as text: each escape
/// range's ends, the text an escape could be mistaken for, and ordinary text around them.
fn text_names() -> BTreeSet<String> {
    const PIECES: [&str; 9] = [
        "",
        "a",
        "\u{e9}",
        "\u{1F600}",
        "\u{10FE80}",
        "\u{10FEFF}",
        "\u{10E800}",
        "\u{10EFFF}",
        // The byte escapes of `é`'s UTF-8, as text.
        "\u{10FEC3}\u{10FEA9}",
    ];
    let pairs = PIECES.iter().flat_map(|a| PIECES.iter().map(move |b| (a, b)));
    pairs.map(|(a, b)| format!("n{a}{b}.txt")).collect()
}

fn spelled(text: &str, namer: Namer) -> AppNameBuf {
    AppNameBuf::from_native_text(text, namer).expect("a plain name")
}

fn under(dir: &AppPath, text: &str, volume: &InMemoryVolume) -> AppPathBuf {
    dir.join(&spelled(text, volume.namer())).expect("joins")
}

async fn read(volume: &dyn Volume, path: &AppPath) -> Option<Vec<u8>> {
    let mut stream = volume.open_read_stream(path).await.ok()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next_chunk().await {
        bytes.extend(chunk.expect("a chunk"));
    }
    Some(bytes)
}

/// What `dir` holds: each entry's native text and its bytes, a folder's as `None`.
async fn holds(volume: &InMemoryVolume, dir: &AppPath) -> BTreeMap<String, Option<Vec<u8>>> {
    let mut found = BTreeMap::new();
    for entry in volume.list_directory(dir, None).await.expect("lists") {
        let text = entry.name.native_text_in(volume.namer());
        let text = text.expect("a name this volume holds as text").into_owned();
        let bytes = read(volume, &entry.path).await.filter(|_| !entry.is_directory);
        assert!(found.insert(text, bytes).is_none(), "two entries of one name");
    }
    found
}

fn config(policy: ConflictResolution) -> VolumeCopyConfig {
    VolumeCopyConfig {
        conflict_resolution: policy,
        progress_interval_ms: 0,
        ..VolumeCopyConfig::default()
    }
}

/// Copies or moves `sources` into `dest_dir`, a prompt answered Skip. Hands back how many
/// prompts were about a name the destination refuses, and how many weren't.
async fn transfer(
    moving: bool,
    source: &Arc<InMemoryVolume>,
    sources: &[AppPathBuf],
    dest: Arc<dyn Volume>,
    dest_dir: &AppPath,
    policy: ConflictResolution,
) -> Result<(usize, usize), WriteOperationError> {
    let engine = TestOperations::new();
    let state = Arc::new(engine.new_operation_state(Duration::ZERO));
    let answering = ConflictResponderSink::new(&state, ConflictResolution::Skip, false);
    let events = Arc::new(answering);
    let sink = Arc::clone(&events);
    let source = Arc::clone(source) as Arc<dyn Volume>;
    let config = config(policy);
    let outcome = if moving {
        move_volumes_with_progress(sink, "op-alphabet", &state, source, sources, dest, dest_dir, &config).await
    } else {
        copy_volumes_with_progress(sink, "op-alphabet", &state, source, sources, dest, dest_dir, &config).await
    };
    outcome.map_err(|failure| failure.error)?;
    let prompts = events.inner.conflicts.lock_ignore_poison();
    let refusals = prompts.iter().filter(|prompt| prompt.refused_name.is_some()).count();
    Ok((refusals, prompts.len() - refusals))
}

/// Every text name lands as itself between every pair of kinds, copied and moved, at the
/// top level and inside a folder that has such a name too; a move leaves nothing behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_text_name_lands_as_itself_between_every_pair_of_kinds() {
    const FOLDER: &str = "folder\u{10FEFF}\u{10E800}";
    let every_name = text_names();
    let mut alphabets_done = HashSet::new();
    for from in KINDS {
        for to in KINDS {
            // Every name once per pair of alphabets, a slice of them for the other kinds.
            let step = if alphabets_done.insert((from.namer(), to.namer())) {
                1
            } else {
                20
            };
            let names: Vec<&String> = every_name.iter().step_by(step).collect();
            let expected: BTreeMap<String, Option<Vec<u8>>> = names
                .iter()
                .map(|name| (name.to_string(), Some(name.as_bytes().to_vec())))
                .collect();
            for moving in [false, true] {
                let what = format!("{from:?} to {to:?}, moving: {moving}");
                let (source, dest) = (volume(from), volume(to));
                source.create_directory(app_path!("/src")).await.expect("/src");
                dest.create_directory(app_path!("/dst")).await.expect("/dst");
                let folder = under(app_path!("/src"), FOLDER, &source);
                source.create_directory(&folder).await.expect("the folder");
                let mut sources = vec![folder.clone()];
                for name in &names {
                    let top = under(app_path!("/src"), name, &source);
                    source.create_file(&top, name.as_bytes()).await.expect("a source");
                    sources.push(top);
                    let deep = under(&folder, name, &source);
                    source.create_file(&deep, name.as_bytes()).await.expect("a source");
                }

                let policy = ConflictResolution::Stop;
                let done = transfer(moving, &source, &sources, dest.clone(), app_path!("/dst"), policy).await;

                assert!(matches!(done, Ok((0, 0))), "{what}: {done:?}");
                let mut top = holds(&dest, app_path!("/dst")).await;
                assert_eq!(top.remove(FOLDER), Some(None), "{what}");
                assert_eq!(top, expected, "{what}");
                let deep = under(app_path!("/dst"), FOLDER, &dest);
                assert_eq!(holds(&dest, &deep).await, expected, "{what}");
                assert_eq!(holds(&source, app_path!("/src")).await.is_empty(), moving, "{what}");
            }
        }
    }
}

/// A name that isn't text goes only to a volume of its own alphabet. Anywhere else it's
/// refused typed (the per-item question a refused name asks), nothing lands, and a move keeps
/// the source.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_that_isnt_text_is_refused_between_alphabets_and_its_source_stays() {
    let raw = |namer| match namer {
        // A raw byte, alone and beside a code point both could hold.
        Namer::Bytes => vec![
            AppNameBuf::from_native_bytes(b"x\xff.txt"),
            AppNameBuf::from_native_bytes(b"\xf4\x8f\xbb\xbf\xff"),
        ],
        Namer::Units => vec![
            AppNameBuf::from_native_units(&[0x78, 0xD800]),
            AppNameBuf::from_native_units(&[0xDBFF, 0xDEFF, 0xDC00]),
        ],
    };
    for from in KINDS {
        for to in KINDS {
            for name in raw(from.namer()) {
                let name = name.expect("a plain name");
                let (source, dest) = (volume(from), volume(to));
                source.create_directory(app_path!("/src")).await.expect("/src");
                dest.create_directory(app_path!("/dst")).await.expect("/dst");
                let path = app_path!("/src").join(&name).expect("joins");
                source.create_file(&path, b"mine").await.expect("the source");
                let sources = std::slice::from_ref(&path);

                let policy = ConflictResolution::Stop;
                let done = transfer(true, &source, sources, dest.clone(), app_path!("/dst"), policy).await;

                let what = format!("{name:?}, {from:?} to {to:?}");
                let landed = dest.list_directory(app_path!("/dst"), None).await.expect("lists");
                if from.namer() == to.namer() {
                    assert!(matches!(done, Ok((0, 0))), "{what}: {done:?}");
                    assert_eq!(landed.len(), 1, "{what}");
                    assert_eq!(landed[0].name.as_app_name(), name.as_app_name(), "{what}");
                } else {
                    assert!(matches!(done, Ok((1, 0))), "{what}: {done:?}");
                    assert!(landed.is_empty(), "{what}: {landed:?}");
                    assert_eq!(read(&*source, &path).await.as_deref(), Some(&b"mine"[..]), "{what}");
                }
            }
        }
    }
}

/// The destination already holds the name: it's that entry, whatever each side spells it
/// as, so the policy decides, at the top level and in a merged folder, ❌ never a write over
/// a name believed free.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_name_the_destination_holds_is_a_clash_across_alphabets() {
    const NAME: &str = "x\u{10FEFF}.txt";
    for from in KINDS {
        for to in KINDS {
            for (policy, expected) in [
                (ConflictResolution::Skip, vec![(NAME, "theirs")]),
                (ConflictResolution::Overwrite, vec![(NAME, "mine")]),
                (
                    ConflictResolution::Rename,
                    vec![(NAME, "theirs"), ("x\u{10FEFF} (1).txt", "mine")],
                ),
            ] {
                for deep in [false, true] {
                    let what = format!("{from:?} to {to:?}, {policy:?}, deep: {deep}");
                    let (source, dest) = (volume(from), volume(to));
                    let mut dirs = Vec::new();
                    for (volume, bytes) in [(&source, &b"mine"[..]), (&dest, &b"theirs"[..])] {
                        volume.create_directory(app_path!("/root")).await.expect("/root");
                        volume.create_directory(app_path!("/root/d")).await.expect("/root/d");
                        let dir = if deep { app_path!("/root/d") } else { app_path!("/root") };
                        let file = under(dir, NAME, volume);
                        volume.create_file(&file, bytes).await.expect("a file");
                        dirs.push((dir, file));
                    }
                    let picked = if deep {
                        app_path!("/root/d").to_owned()
                    } else {
                        dirs[0].1.clone()
                    };

                    let done = transfer(false, &source, &[picked], dest.clone(), app_path!("/root"), policy).await;

                    assert!(matches!(done, Ok((0, 0))), "{what}: {done:?}");
                    let mut held = holds(&dest, dirs[1].0).await;
                    held.remove("d");
                    let expected: BTreeMap<String, Option<Vec<u8>>> = expected
                        .iter()
                        .map(|(name, bytes)| (name.to_string(), Some(bytes.as_bytes().to_vec())))
                        .collect();
                    assert_eq!(held, expected, "{what}");
                }
            }
        }
    }
}

/// A destination that composes new names composes the text around an escaped code point, and
/// the code point stays itself, ❌ never read as a live escape of another byte or unit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_composed_name_keeps_its_escape_range_code_point() {
    for from in KINDS {
        for to in [BackendKind::Smb, BackendKind::Sftp] {
            let source = volume(from);
            let dest = InMemoryVolume::new("dest")
                .with_space_info(10_000_000, 10_000_000)
                .with_backend_kind(to)
                .with_own_alphabet_only()
                .with_composed_new_names();
            let dest = Arc::new(dest);
            source.create_directory(app_path!("/src")).await.expect("/src");
            dest.create_directory(app_path!("/dst")).await.expect("/dst");
            let top = under(app_path!("/src"), "cafe\u{301}\u{10FEFF}", &source);
            source.create_file(&top, b"x").await.expect("a source");

            let policy = ConflictResolution::Stop;
            let done = transfer(false, &source, &[top], dest.clone(), app_path!("/dst"), policy).await;

            assert!(matches!(done, Ok((0, 0))), "{from:?} to {to:?}: {done:?}");
            let held: Vec<String> = holds(&dest, app_path!("/dst")).await.into_keys().collect();
            assert_eq!(held, ["caf\u{e9}\u{10FEFF}"], "{from:?} to {to:?}");
        }
    }
}

/// The same onto this computer's real disk, off a volume of each alphabet: the file is there
/// under its native text.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_text_name_lands_on_the_local_disk_under_its_native_name() {
    let text = "disk\u{10FEFF}\u{10E800}.txt";
    for from in [BackendKind::Smb, BackendKind::Sftp] {
        let source = volume(from);
        source.create_directory(app_path!("/src")).await.expect("/src");
        let path = under(app_path!("/src"), text, &source);
        source.create_file(&path, b"bytes").await.expect("a source");
        let dir = AppTestDir::new("cross_alphabet_disk");

        let disk = crate::host::testing::scratch_disk_root();
        let done = transfer(true, &source, &[path], disk, dir.app_path(), ConflictResolution::Stop).await;

        assert!(matches!(done, Ok((0, 0))), "{from:?}: {done:?}");
        assert_eq!(std::fs::read(dir.native().join(text)).expect("the file"), b"bytes");
        assert!(holds(&source, app_path!("/src")).await.is_empty(), "{from:?}");
    }
}

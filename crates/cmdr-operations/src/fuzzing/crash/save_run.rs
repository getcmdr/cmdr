//! A save of an edited file (`save_back.rs`) on a drawn world, with the states the app could have
//! died in: no program step starts one, so it runs by itself.

use std::sync::Arc;

use cmdr_archive::{ArchiveFormat, ArchiveVolume};
use cmdr_fs::app_path::{AppPathBuf, PathFlavor};
use cmdr_fs::testing::TestDir;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{RoutedKind, Volume, VolumeId};

use super::capture::{CrashWatch, Keep};
use super::check::{CrashedStep, Undone};
use super::recover::notices;
use crate::fuzzing::judge;
use crate::fuzzing::personality::{Backend, Pair};
use crate::fuzzing::picks::user_entries;
use crate::fuzzing::program::{Barriers, Layout, World, ZipOn};
use crate::fuzzing::scripted_volume::{CallTrace, Side};
use crate::fuzzing::world::{self, ZIP, app};
use crate::in_flight_temps::LogTape;
use crate::save_back::{OriginalLook, SaveBack, SaveOutcome};
use crate::testing::TestOperations;
use crate::transfer::volume::{CrashedAct, entry_path};

/// Where a save goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SaveTo {
    /// Over the file it was made from.
    Over,
    /// Beside it, under a new name.
    Beside,
    /// Over a file inside the world's zip.
    OverInZip,
}

/// What the editor saved: longer than a small file of the world's, and like none of them.
const EDITED: &[u8] = b"edited|the version from the person's own editor, which nothing else holds, and longer";

/// Runs one save on a server playing `backend`, whole, and answers what it kept.
pub(super) fn save(backend: Backend, to: SaveTo) -> (Pair, Vec<CrashedStep>) {
    let pair = Pair::normalize(backend as u16, 0, true);
    let world = World {
        carries_on: false,
        layout: Layout::Nested,
        pair,
        zip: ZipOn::A,
        files: 4,
        barriers: Barriers::EveryNote,
        agent: false,
        seed: 1,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a current-thread runtime");
    let steps = runtime.block_on(run(&world, to));
    (pair, steps)
}

async fn run(world: &World, to: SaveTo) -> Vec<CrashedStep> {
    let host = VolumeHost::builder().runtime(tokio::runtime::Handle::current()).build();
    let engine = TestOperations::with(|builder| builder.volume_host(host.clone()));
    let tape = LogTape::default();
    engine.keep_ledger_on(tape.clone());
    let trace = Arc::new(CallTrace::default());
    let sides = world::build(world, &trace, host.clone()).await;
    let id = VolumeId::from_wire(sides.id(Side::A));
    let volume = Arc::clone(&sides.get(Side::A).volume) as Arc<dyn Volume>;
    engine.volumes().register(&id, Arc::clone(&volume));

    let events = Arc::clone(engine.events());
    let watched = CrashWatch::sides_of(&sides, |side| world.pair.personality(side).backend().row());
    let told = Box::new(move || notices(&events));
    let watch = Arc::new(CrashWatch::new(watched, tape, told, Keep::Every).on_this_thread());
    trace.watch_with(Arc::clone(&watch) as _);

    let before = judge::snapshot(&sides).await;
    let zip = AppPathBuf::parse(ZIP, PathFlavor::Posix).expect("the archive's path");
    let archive = Arc::new(ArchiveVolume::new_at(
        Arc::clone(&volume),
        zip,
        ArchiveFormat::Zip,
        host,
    )) as Arc<dyn Volume>;
    let (path, serving) = match to {
        SaveTo::Over | SaveTo::Beside => {
            let mut files = user_entries(sides.get(Side::A)).into_iter();
            let (path, _) = files
                .find(|(path, is_dir)| !is_dir && *path.wire() != *ZIP)
                .expect("the world has a file");
            (path, volume)
        }
        SaveTo::OverInZip => {
            engine
                .volumes()
                .route(app(ZIP), RoutedKind::Archive, Arc::clone(&archive));
            let rows = archive.list_directory(app(ZIP), None).await.expect("the zip lists");
            let file = rows
                .into_iter()
                .find(|row| !row.is_directory)
                .expect("the zip has a file");
            (file.path.as_app_path().to_owned(), archive)
        }
    };
    let (look, _) = OriginalLook::at(&*serving, &path).await.expect("the file is there");
    let dir = TestDir::new("crash-save");
    // allowed-std-join: the test's own scratch folder
    let snapshot = dir.join("snapshot");
    std::fs::write(&snapshot, EDITED).expect("the snapshot writes");

    watch.step_starts(trace.len());
    let started = match to {
        SaveTo::Beside => engine.save_beside(id, path.clone(), None, None, snapshot, Arc::new(|_| {})),
        SaveTo::Over | SaveTo::OverInZip => engine.save_back(
            SaveBack {
                volume_id: id,
                path: path.clone(),
                snapshot,
                over: look,
                place: None,
                entry: None,
            },
            Arc::new(|_| {}),
        ),
    };
    let ended = started.ended().await.expect("nothing quits");
    let states = watch.step_ends().states;
    let SaveOutcome::Landed(_) = &ended else {
        panic!("the save lands: {ended:?}");
    };
    // By its bytes: a save beside picks its own name.
    let after = judge::snapshot(&sides).await;
    let landed = after
        .files()
        .find(|(_, _, bytes)| *bytes == EDITED)
        .map(|(_, path, _)| path.to_owned());
    let landed = landed.expect("the saved bytes are there");
    if to == SaveTo::OverInZip {
        let inner = path.wire().trim_start_matches(ZIP).trim_start_matches('/').to_owned();
        assert_eq!(landed, entry_path(ZIP, &inner));
    }
    vec![CrashedStep {
        at: 0,
        before,
        without_the_newcomer: None,
        undone: Undone::default(),
        act: CrashedAct::Save {
            volume: sides.id(Side::A).to_owned(),
            path: landed,
            bytes: EDITED.to_vec(),
            rewrites: (to == SaveTo::OverInZip).then(|| ZIP.to_owned()),
        },
        states,
    }]
}

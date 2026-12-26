//! The switch, falling on every step of an operation that changes what's already there: an
//! overwrite, a delete, a batch rename, a zip edit, "Move into the archive", and an undo.
//!
//! One promise for all of them: whatever step it cuts off, on whichever side of the server
//! doing it, every file is still somewhere, whole, and the person can find it. And the same
//! operation started again, once the share is served again, finishes.
//!
//! The setup is `smb_switched_off_test.rs`'s, with the share kept inside Cmdr only: nothing
//! serves it until the person opens it again, which is when what a cut-off step left behind
//! gets settled. (A plain folder standing in for the system mount doesn't hold it.)

use super::*;
use cmdr_fs::testing::test_volume_id;
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};

use cmdr_operations::{BulkRenameRow, ConflictResolution, SourceFingerprint};

const OLD: &[u8] = b"what was there before";
const SIDES: [HoldAt; 2] = [HoldAt::BeforeItHappens, HoldAt::BeforeTheAnswer];

impl Share {
    /// The direct connections switched back on and the share opened again, as "Switch on and
    /// open" does.
    async fn back_on(&mut self) {
        self.switch_on(Switch::EveryShare);
        let answer = self.opened_again("back-on").await;
        assert!(matches!(answer, ServerConnectOutcome::Connected { .. }), "{answer:?}");
        self.direct = crate::network_host::network()
            .live
            .registry
            .get(&self.id)
            .expect("it's registered");
    }

    /// Every file on the server, a transfer's own names included.
    fn everything(&self) -> BTreeMap<String, Vec<u8>> {
        self.server
            .paths(DOCS)
            .into_iter()
            .filter_map(|path| Some((path.clone(), self.server.file(DOCS, &path)?)))
            .collect()
    }
}

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, bytes) in entries {
        writer.start_file(*name, options).expect("an entry");
        writer.write_all(bytes).expect("its bytes");
    }
    writer.finish().expect("a zip").into_inner()
}

/// The zip's files, or `None` when it doesn't read.
fn unzipped(bytes: &[u8]) -> Option<BTreeMap<String, Vec<u8>>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
    let mut files = BTreeMap::new();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).ok()?;
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).ok()?;
        files.insert(entry.name().ok()?.into_owned(), bytes);
    }
    Some(files)
}

/// Lets an operation run until the server holds its request or it ends without one, and
/// answers which: a case past the last request of its kind has nothing to cut off.
async fn held(hold: &Hold, events: &Arc<CollectorEventSink>) -> bool {
    tokio::select! {
        biased;
        () = hold.reached() => true,
        () = settled(events) => false,
    }
}

/// How the operation ended, whichever wrapper it says it in.
fn ending(events: &CollectorEventSink) -> String {
    format!(
        "{:?}",
        events
            .errors
            .lock_ignore_poison()
            .iter()
            .map(|e| &e.error)
            .collect::<Vec<_>>()
    )
}

// ── An overwrite ─────────────────────────────────────────────────────────────

/// A file written over another, cut off at each of its requests: its name holds the old file
/// or the new one, whole, and a second try finishes and leaves nothing else behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_overwrite_holds_the_old_file_or_the_new_one_and_a_second_try_finishes() {
    let whole = big();
    let mut cut_off = 0;
    for new in [&whole[..], SMALL] {
        for request in [
            HeldRequest::Open,
            HeldRequest::Write,
            HeldRequest::Rename,
            HeldRequest::Close,
        ] {
            for at in SIDES {
                let case = format!("{} bytes, {request:?} {at:?}", new.len());
                let mut share = Share::kept_in_app("off-overwrite").await;
                share.server.put_file(DOCS, "report.bin", OLD);
                let local = Local::with("off-overwrite-src", &[("report.bin", new)]);
                let events = collector();
                let engine = crate::operations_host::test_engine();
                let hold = share.server.hold(request, "report.bin", 0, at);
                overwrite(&share, &local, &events, &engine).await;
                if !held(&hold, &events).await {
                    continue;
                }
                cut_off += 1;
                share.switch_off(Switch::EveryShare).await;
                settled(&events).await;

                assert!(stopped_by_the_switch(&events), "{case}");
                let there = share.server.file(DOCS, "report.bin");
                assert!(
                    there.as_deref() == Some(OLD) || there.as_deref() == Some(new),
                    "{case}: {:?}",
                    share
                        .everything()
                        .iter()
                        .map(|(name, bytes)| (name.clone(), bytes.len()))
                        .collect::<Vec<_>>()
                );
                assert_eq!(
                    local.read("report.bin").as_deref(),
                    Some(new),
                    "{case}: the source stays"
                );

                drop(hold);
                share.back_on().await;
                let again = collector();
                overwrite(&share, &local, &again, &engine).await;
                settled(&again).await;
                assert_eq!(ending(&again), "[]", "{case}: the second try");
                assert_eq!(share.server.file(DOCS, "report.bin").as_deref(), Some(new), "{case}");
                wait_until_async(WAIT, "the first try's leftovers to go", || {
                    share.everything().len() == 1
                })
                .await;
            }
        }
    }
    assert!(cut_off >= 12, "the request was reached in {cut_off} of them");
}

async fn overwrite(share: &Share, local: &Local, events: &Arc<CollectorEventSink>, engine: &Operations) {
    copy_between_volumes(
        engine,
        Arc::clone(events) as Arc<dyn OperationEventSink>,
        test_volume_id(&local.id),
        Arc::clone(&local.volume),
        vec![app_path_of(&local.dir.join("report.bin"))],
        test_volume_id(&share.id),
        Arc::clone(&share.direct),
        share.direct.root().to_owned(),
        VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Overwrite,
            ..VolumeCopyConfig::default()
        },
        Initiator::User,
        None,
    )
    .await
    .expect("it starts");
}

// ── A delete ─────────────────────────────────────────────────────────────────

/// A delete stops where it was: nothing it hadn't come to goes, and it says why it stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delete_stops_where_it_was() {
    for skip in [0, 1] {
        for at in SIDES {
            let case = format!("delete {skip}, {at:?}");
            let share = Share::kept_in_app("off-delete").await;
            for name in ["a.txt", "b.txt", "c.txt"] {
                share.server.put_file(DOCS, name, name.as_bytes());
            }
            let events = collector();
            let engine = crate::operations_host::test_engine();
            let hold = share.server.hold(HeldRequest::Delete, "", skip, at);
            engine
                .delete_files_start(
                    Arc::clone(&events) as Arc<dyn OperationEventSink>,
                    ["a.txt", "b.txt", "c.txt"].map(|name| share.at(name)).to_vec(),
                    WriteOperationConfig::default(),
                    Some(test_volume_id(&share.id)),
                    Initiator::User,
                    None,
                )
                .await
                .expect("it starts");
            hold.reached().await;
            let opened = share.server.connections_opened();
            share.switch_off(Switch::EveryShare).await;
            settled(&events).await;

            assert!(stopped_by_the_switch(&events), "{case}");
            let gone = skip + usize::from(at == HoldAt::BeforeTheAnswer);
            assert_eq!(share.named().len(), 3 - gone, "{case}: {:?}", share.named());
            share.assert_over(opened).await;
            share.switch_on(Switch::EveryShare);
        }
    }
}

// ── A batch rename ───────────────────────────────────────────────────────────

/// Two files trading names go through a name of Cmdr's own. Cut off anywhere, both files are
/// still there, and once the share is open again neither is left under Cmdr's name, which
/// starts with a dot and which nobody would look for.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_batch_rename_that_trades_names_strands_no_file() {
    for skip in 0..3 {
        for at in SIDES {
            let case = format!("rename {skip}, {at:?}");
            let engine = crate::operations_host::test_engine();
            let mut share = Share::kept_in_app("off-trade").await;
            share.server.put_file(DOCS, "a.txt", b"first");
            share.server.put_file(DOCS, "b.txt", b"second one");
            let mut rows = Vec::new();
            for (id, from, to) in [("1", "a.txt", "b.txt"), ("2", "b.txt", "a.txt")] {
                rows.push(BulkRenameRow {
                    row_id: id.to_string(),
                    expected_fingerprint: SourceFingerprint::capture_remote(share.direct.as_ref(), &share.at(from))
                        .await
                        .expect("it's there"),
                    source: share.at(from),
                    destination: share.at(to),
                });
            }
            let events = collector();
            let hold = share.server.hold(HeldRequest::Rename, "", skip, at);
            cmdr_operations::testing::start_bulk_rename(
                &engine,
                Arc::clone(&events) as Arc<dyn OperationEventSink>,
                test_volume_id(&share.id),
                rows,
                Initiator::User,
            )
            .expect("it starts");
            hold.reached().await;
            share.switch_off(Switch::EveryShare).await;
            settled(&events).await;
            assert!(stopped_by_the_switch(&events), "{case}");
            let mut contents: Vec<Vec<u8>> = share.everything().into_values().collect();
            contents.sort();
            assert_eq!(contents, [b"first".to_vec(), b"second one".to_vec()], "{case}");

            drop(hold);
            share.back_on().await;
            wait_until_async(WAIT, "both files to have a name people see", || {
                share.everything().keys().all(|name| !name.starts_with('.'))
            })
            .await;
            let mut contents: Vec<Vec<u8>> = share.everything().into_values().collect();
            contents.sort();
            assert_eq!(contents, [b"first".to_vec(), b"second one".to_vec()], "{case}");
        }
    }
}

// ── A zip edit ───────────────────────────────────────────────────────────────

/// A file deleted out of a zip on the share, cut off at each request that writes: the zip is
/// the old one or the new one, never half of either, and a second try finishes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_zip_edit_leaves_a_whole_zip_and_a_second_try_finishes() {
    let whole = big();
    let zip = zip_of(&[("stays.bin", &whole), ("goes.txt", SMALL)]);
    let mut cut_off = Vec::new();
    for request in [
        HeldRequest::Read,
        HeldRequest::Open,
        HeldRequest::Write,
        HeldRequest::Rename,
        HeldRequest::Delete,
    ] {
        for skip in [0, 1, 2] {
            for at in SIDES {
                let case = format!("{request:?} {skip} {at:?}");
                let mut share = Share::kept_in_app("off-zip-edit").await;
                share.server.put_file(DOCS, "box.zip", &zip);
                let engine = crate::operations_host::test_engine();
                let events = collector();
                let hold = share.server.hold(request, "box.zip", skip, at);
                if !delete_from_zip(&share, &hold, &events, &engine).await {
                    continue;
                }
                cut_off.push((request, at));
                settled(&events).await;
                assert!(stopped_by_the_switch(&events), "{case}");
                let there = share.server.file(DOCS, "box.zip");
                let files = there
                    .as_deref()
                    .and_then(unzipped)
                    .unwrap_or_else(|| panic!("{case}: no whole zip: {:?}", share.server.paths(DOCS)));
                assert_eq!(files.get("stays.bin").map(Vec::len), Some(whole.len()), "{case}");

                drop(hold);
                share.back_on().await;
                if files.contains_key("goes.txt") {
                    let again = collector();
                    cmdr_operations::testing::route_archive_delete(
                        &engine,
                        Arc::clone(&again) as Arc<dyn OperationEventSink>,
                        &[share.at("box.zip/goes.txt")],
                        &test_volume_id(&share.id),
                        0,
                        None,
                    )
                    .await
                    .expect("it starts");
                    settled(&again).await;
                    assert_eq!(ending(&again), "[]", "{case}: the second try");
                }
                let files = share
                    .server
                    .file(DOCS, "box.zip")
                    .as_deref()
                    .and_then(unzipped)
                    .expect("a whole zip");
                assert_eq!(files.keys().collect::<Vec<_>>(), ["stays.bin"], "{case}");
                wait_until_async(WAIT, "the first try's leftovers to go", || {
                    share.everything().len() == 1
                })
                .await;
            }
        }
    }
    // The upload, and the rename that puts it in the old zip's place, each on both sides.
    for request in [HeldRequest::Write, HeldRequest::Rename] {
        for at in SIDES {
            assert!(cut_off.contains(&(request, at)), "{cut_off:?}");
        }
    }
}

/// Starts the zip edit and switches off at the held request, if it comes to one.
async fn delete_from_zip(share: &Share, hold: &Hold, events: &Arc<CollectorEventSink>, engine: &Operations) -> bool {
    let sources = [share.at("box.zip/goes.txt")];
    let id = test_volume_id(&share.id);
    let start = cmdr_operations::testing::route_archive_delete(
        engine,
        Arc::clone(events) as Arc<dyn OperationEventSink>,
        &sources,
        &id,
        0,
        None,
    );
    tokio::pin!(start);
    // The start itself reads the zip, so the held request can be one of its own.
    let started = tokio::select! {
        biased;
        () = hold.reached() => None,
        started = &mut start => Some(started),
    };
    match started {
        None => {
            // The start hadn't answered yet, so nothing has begun: nothing to settle.
            hold.release();
            let _ = start.await;
            settled(events).await;
            false
        }
        Some(started) => {
            started.expect("it starts");
            if !held(hold, events).await {
                return false;
            }
            share.switch_off(Switch::EveryShare).await;
            true
        }
    }
}

// ── Move into the archive ────────────────────────────────────────────────────

/// "Move into the archive": the compress, then the delete of what it packed. Cut off in either
/// half, wherever the zip goes, no original is gone unless the zip holds it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_move_into_an_archive_never_loses_an_original() {
    let whole = big();
    let files: [(&str, &[u8]); 2] = [("a.txt", SMALL), ("b.bin", &whole)];
    let mut cut_off = 0;
    for zip_on_share in [true, false] {
        for (request, skip, at) in [
            (HeldRequest::Read, 1, HoldAt::BeforeItHappens),
            (HeldRequest::Write, 1, HoldAt::BeforeItHappens),
            (HeldRequest::Rename, 0, HoldAt::BeforeItHappens),
            (HeldRequest::Rename, 0, HoldAt::BeforeTheAnswer),
            (HeldRequest::Delete, 0, HoldAt::BeforeItHappens),
            (HeldRequest::Delete, 0, HoldAt::BeforeTheAnswer),
            (HeldRequest::Delete, 1, HoldAt::BeforeItHappens),
        ] {
            let case = format!("zip on the share: {zip_on_share}, {request:?} {skip} {at:?}");
            let share = Share::kept_in_app("off-pack").await;
            for (name, bytes) in files {
                share.server.put_file(DOCS, name, bytes);
            }
            let local = Local::with("off-pack-dest", &[]);
            let (dest, dest_id) = match zip_on_share {
                true => (share.at("packed.zip"), share.id.clone()),
                false => (app_path_of(&local.dir.join("packed.zip")), local.id.clone()),
            };
            let engine = crate::operations_host::test_engine();
            let hold = share.server.hold(request, "", skip, at);
            let compress = collector();
            let started = engine
                .start_volume_compress(
                    Arc::clone(&compress) as Arc<dyn OperationEventSink>,
                    test_volume_id(&share.id),
                    files.iter().map(|(name, _)| share.at(name)).collect(),
                    test_volume_id(&dest_id),
                    dest.wire().into_owned(),
                    VolumeCopyConfig {
                        remember_originals: true,
                        ..VolumeCopyConfig::default()
                    },
                    None,
                    Initiator::User,
                )
                .await
                .expect("it starts");
            let mut events = Arc::clone(&compress);
            let mut reached = held(&hold, &compress).await;
            if !reached {
                assert_eq!(ending(&compress), "[]", "{case}: the compress");
                events = collector();
                engine
                    .delete_files_start(
                        Arc::clone(&events) as Arc<dyn OperationEventSink>,
                        files.iter().map(|(name, _)| share.at(name)).collect(),
                        WriteOperationConfig {
                            packed_by: Some(started.operation_id),
                            ..WriteOperationConfig::default()
                        },
                        Some(test_volume_id(&share.id)),
                        Initiator::User,
                        None,
                    )
                    .await
                    .expect("it starts");
                reached = held(&hold, &events).await;
            }
            if !reached {
                continue;
            }
            cut_off += 1;
            share.switch_off(Switch::EveryShare).await;
            settled(&events).await;

            assert!(!events.errors.lock_ignore_poison().is_empty(), "{case}: it says why");
            assert!(
                ending(&events).contains("DirectConnectionOff"),
                "{case}: {}",
                ending(&events)
            );
            let zip = match zip_on_share {
                true => share.server.file(DOCS, "packed.zip"),
                false => local.read("packed.zip"),
            };
            let packed =
                zip.map(|zip| unzipped(&zip).unwrap_or_else(|| panic!("{case}: half a zip under its real name")));
            for (name, bytes) in files {
                let kept = share.server.file(DOCS, name);
                let in_zip = packed
                    .as_ref()
                    .is_some_and(|zip| zip.get(name).map(Vec::as_slice) == Some(bytes));
                assert!(kept.as_deref() == Some(bytes) || in_zip, "{case}: {name} is gone");
            }
            share.switch_on(Switch::EveryShare);
        }
    }
    assert!(cut_off >= 9, "the request was reached in {cut_off} of them");
}

// ── An undo ──────────────────────────────────────────────────────────────────

/// Undoing a move puts the files back on the share. Cut off in the middle, every file is on
/// one side or the other, and the undo can be asked for again and finishes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_undo_cut_off_loses_nothing_and_can_be_asked_for_again() {
    let whole = big();
    let files: [(&str, &[u8]); 3] = [("a.txt", SMALL), ("b.bin", &whole), ("c.txt", b"third")];
    for (request, part, skip, at) in [
        (HeldRequest::Write, "a.txt", 0, HoldAt::BeforeItHappens),
        (HeldRequest::Write, "b.bin", 2, HoldAt::BeforeItHappens),
        (HeldRequest::Rename, "b.bin", 0, HoldAt::BeforeItHappens),
        (HeldRequest::Rename, "b.bin", 0, HoldAt::BeforeTheAnswer),
    ] {
        let case = format!("{part}, {request:?} {skip} {at:?}");
        let log = TestOperationLog::opened("off-undo-move");
        let engine = crate::operations_host::test_engine_journaling_into(&log);
        let mut share = Share::kept_in_app("off-undo-move").await;
        for (name, bytes) in files {
            share.server.put_file(DOCS, name, bytes);
        }
        let local = Local::with("off-undo-move-dest", &[]);
        let moved = collector();
        let id = start_move_off(&share, &local, &["a.txt", "b.bin", "c.txt"], &moved, &engine).await;
        settled(&moved).await;
        assert_eq!(ending(&moved), "[]", "{case}: the move");
        log.writer().flush_blocking().expect("the journal flushes");

        let hold = share.server.hold(request, part, skip, at);
        let ids = [OperationId::from_wire(id)];
        let (undoing, undone) = (Operations::clone(&engine), ids.clone());
        let undo = tokio::spawn(async move { undoing.undo_operations(&undone, Initiator::User, collector()).await });
        hold.reached().await;
        share.switch_off(Switch::EveryShare).await;
        let report = undo.await.expect("the undo ends");
        assert!(report.restored < 3, "{case}: {report:?}");
        for (name, bytes) in files {
            let (back, here) = (share.server.file(DOCS, name), local.read(name));
            assert!(
                back.as_deref() == Some(bytes) || here.as_deref() == Some(bytes),
                "{case}: {name} is gone"
            );
            assert!(
                back.is_none_or(|back| back == bytes),
                "{case}: half of {name} under its real name"
            );
        }

        drop(hold);
        share.back_on().await;
        log.writer().flush_blocking().expect("the journal flushes");
        let report = engine.undo_operations(&ids, Initiator::User, collector()).await;
        for (name, bytes) in files {
            assert_eq!(
                share.server.file(DOCS, name).as_deref(),
                Some(bytes),
                "{case}: {name} is back, {report:?}"
            );
        }
        // ❗ Unlike a copy's, an undo's own half file stays on the share under a staging name:
        // nothing records it for the share's return, whatever cut it off.
        let leftover = |name: &String| !files.iter().any(|(own, _)| own == name);
        assert!(
            share
                .everything()
                .keys()
                .filter(|name| leftover(name))
                .all(|name| name.contains(".cmdr-tmp-")),
            "{case}: {:?}",
            share.server.paths(DOCS)
        );
    }
}

async fn start_move_off(
    share: &Share,
    local: &Local,
    names: &[&str],
    events: &Arc<CollectorEventSink>,
    engine: &Operations,
) -> String {
    engine
        .start_volume_move(
            Arc::clone(events) as Arc<dyn OperationEventSink>,
            test_volume_id(&share.id),
            names.iter().map(|name| share.at(name)).collect(),
            test_volume_id(&local.id),
            app_path_of(&local.dir).wire().into_owned(),
            VolumeCopyConfig::default(),
            Initiator::User,
            None,
        )
        .await
        .expect("it starts")
        .operation_id
}

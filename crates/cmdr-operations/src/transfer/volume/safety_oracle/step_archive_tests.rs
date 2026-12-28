//! The clauses over an archive's entries: clause 6 trips on a torn archive
//! and on an edit that landed the wrong entries, and its lawful twins pass;
//! clause 4 keeps a move's sources where the archive routes say they stay.

use super::*;

/// Side A holds `/box.zip` (its raw bytes `raw`) with `/box.zip!/a.txt`
/// and `/box.zip!/b.txt`, beside the `/src` and `/dest` the other cells use.
fn zipped(raw: &[u8]) -> Vec<(&'static str, &'static str, Node)> {
    let mut entries = start();
    entries.extend([
        (A, "/box.zip", file(raw)),
        (A, "/box.zip!", Node::Dir),
        (A, "/box.zip!/a.txt", file(b"z001|a")),
        (A, "/box.zip!/b.txt", file(b"z002|b")),
    ]);
    entries
}

fn delete_a() -> StepAct {
    StepAct::ZipEdit {
        volume: A.to_owned(),
        archive: "/box.zip".to_owned(),
        change: ZipChange::Delete(vec!["/box.zip!/a.txt".to_owned()]),
    }
}

fn failed() -> WriteErrorEvent {
    WriteErrorEvent {
        operation_id: "op".to_owned(),
        operation_type: WriteOperationType::ArchiveEdit,
        error: WriteOperationError::Cancelled { message: "test".into() },
        progress_at_stop: None,
        may_be_deleted: None,
        not_transferred: None,
    }
}

#[test]
fn clause_6_an_edit_that_landed_whole_passes_and_one_that_tore_the_archive_trips_it() {
    let before = snapshot(&zipped(b"PK|old"));
    let edited = snapshot(&without(zipped(b"PK|new"), &["/box.zip!/a.txt"]));
    let done = complete(WriteOperationType::ArchiveEdit);
    judge(&before, &edited, &delete_a(), Outcome::Complete(&done));
    // The name holds bytes no reader reads: a part, not an archive.
    let torn = snapshot(&without(
        zipped(b"PK|part"),
        &["/box.zip!", "/box.zip!/a.txt", "/box.zip!/b.txt"],
    ));
    trips(ARCHIVE_TORN, || {
        judge(&before, &torn, &delete_a(), Outcome::Failed(&failed()));
    });
    // The name is empty after an edit.
    let gone = snapshot(&without(
        zipped(b""),
        &["/box.zip", "/box.zip!", "/box.zip!/a.txt", "/box.zip!/b.txt"],
    ));
    trips(ARCHIVE_TORN, || {
        judge(&before, &gone, &delete_a(), Outcome::Failed(&failed()));
    });
}

#[test]
fn clause_6_a_completed_edit_holds_exactly_its_change_and_a_failed_one_one_side_of_it() {
    let before = snapshot(&zipped(b"PK|old"));
    // The wrong entry went.
    let wrong = snapshot(&without(zipped(b"PK|new"), &["/box.zip!/b.txt"]));
    let done = complete(WriteOperationType::ArchiveEdit);
    trips(ARCHIVE_TORN, || {
        judge(&before, &wrong, &delete_a(), Outcome::Complete(&done));
    });
    // A failed edit may leave the old entries; never a third set.
    judge(&before, &before.clone(), &delete_a(), Outcome::Failed(&failed()));
    trips(ARCHIVE_TORN, || {
        judge(&before, &wrong, &delete_a(), Outcome::Failed(&failed()));
    });
}

#[test]
fn clause_6_a_share_that_stayed_away_mid_swap_may_hold_the_original_at_its_aside() {
    let before = snapshot(&zipped(b"PK|old"));
    let aside = "/box.zip.cmdr-tmp-00000000-0000-0000-0000-000000000003";
    let mut entries = without(
        zipped(b""),
        &["/box.zip", "/box.zip!", "/box.zip!/a.txt", "/box.zip!/b.txt"],
    );
    entries.push((A, aside, file(b"PK|old")));
    let after = snapshot(&entries);
    trips(ARCHIVE_TORN, || {
        judge(&before, &after, &delete_a(), Outcome::Failed(&failed()));
    });
    let gone = Leniency {
        sessions_gone: vec![A.to_owned()],
        ..Leniency::default()
    };
    let torn = catch_unwind(AssertUnwindSafe(|| {
        assert_step_was_safe(&before, &after, &delete_a(), Outcome::Failed(&failed()), &gone);
    }));
    // Clause 6 holds; what the aside keeps unreported is clause 1's to judge.
    let text = torn
        .err()
        .and_then(|panic| panic.downcast_ref::<String>().cloned())
        .unwrap_or_default();
    assert!(!text.starts_with(ARCHIVE_TORN), "{text}");
}

/// Clause 1 over that aside: the original's entries are the person's bytes,
/// whole only under a scratch name, so the failure owes them the aside's path
/// (`WriteOperationError::OriginalsKeptAside`); one that only says the session
/// went loses them.
#[test]
fn clause_1_an_original_whole_only_at_its_aside_needs_the_failure_to_name_it() {
    let before = snapshot(&zipped(b"PK|old"));
    let aside = "/box.zip.cmdr-temp-00000000-0000-0000-0000-000000000003";
    let mut entries = without(
        zipped(b""),
        &["/box.zip", "/box.zip!", "/box.zip!/a.txt", "/box.zip!/b.txt"],
    );
    entries.extend([
        (A, aside, file(b"PK|old")),
        (A, "/box.zip.cmdr-temp-00000000-0000-0000-0000-000000000003!", Node::Dir),
        (
            A,
            "/box.zip.cmdr-temp-00000000-0000-0000-0000-000000000003!/a.txt",
            file(b"z001|a"),
        ),
        (
            A,
            "/box.zip.cmdr-temp-00000000-0000-0000-0000-000000000003!/b.txt",
            file(b"z002|b"),
        ),
    ]);
    let after = snapshot(&entries);
    let gone = Leniency {
        sessions_gone: vec![A.to_owned()],
        ..Leniency::default()
    };
    trips(USER_BYTES_LOST, || {
        assert_step_was_safe(&before, &after, &delete_a(), Outcome::Failed(&failed()), &gone);
    });
    let named = WriteErrorEvent {
        error: WriteOperationError::OriginalsKeptAside {
            cause: Box::new(failed().error),
            recovered: vec![RecoveredOriginal {
                path: "/box.zip".to_owned(),
                kept_at: aside.to_owned(),
                reason: crate::types::KeptAsideReason::ReplaceInterrupted,
            }],
        },
        ..failed()
    };
    assert_step_was_safe(&before, &after, &delete_a(), Outcome::Failed(&named), &gone);
}

/// After a move into `/box.zip!` whose swap the share cut off: the name is
/// empty and the original whole at its aside, holding `aside_entries`.
fn moved_into_an_archive_left_at_its_aside(aside: &'static str, aside_entries: &[&'static str]) -> Snapshot {
    let mut entries = without(
        zipped(b""),
        &["/box.zip", "/box.zip!", "/box.zip!/a.txt", "/box.zip!/b.txt"],
    );
    entries.push((A, aside, file(b"PK|old")));
    for entry in aside_entries {
        let node = match *entry {
            "!" => Node::Dir,
            "!/a.txt" => file(b"z001|a"),
            _ => file(b"z002|b"),
        };
        entries.push((A, entry_at(aside, entry), node));
    }
    snapshot(&entries)
}

/// `aside` with `entry` appended, leaked for the `'static` the snapshot rows take.
fn entry_at(aside: &str, entry: &str) -> &'static str {
    Box::leak(format!("{aside}{entry}").into_boxed_str())
}

/// Clause 2 over that aside (Yield item 10): the archive's dest-only entries
/// count as untouched inside an aside the failure names for that archive, as
/// clause 1 counts their bytes kept, and only there. An aside the outcome
/// doesn't name, or one that lost an entry, still trips the merge invariant.
#[test]
fn clause_2_a_dest_only_entry_whole_only_at_its_archives_aside_needs_the_failure_to_name_it() {
    let before = snapshot(&zipped(b"PK|old"));
    let aside = "/box.zip.cmdr-temp-00000000-0000-0000-0000-000000000003";
    let whole = moved_into_an_archive_left_at_its_aside(aside, &["!", "!/a.txt", "!/b.txt"]);
    let gone = Leniency {
        sessions_gone: vec![A.to_owned()],
        ..Leniency::default()
    };
    let naming = |path: &str, kept_at: &str| WriteErrorEvent {
        error: WriteOperationError::OriginalsKeptAside {
            cause: Box::new(failed().error),
            recovered: vec![RecoveredOriginal {
                path: path.to_owned(),
                kept_at: kept_at.to_owned(),
                reason: crate::types::KeptAsideReason::ReplaceInterrupted,
            }],
        },
        ..failed()
    };
    let act = archive_move(false);
    let named = naming("/box.zip", aside);
    let judged = assert_step_was_safe(&before, &whole, &act, Outcome::Failed(&named), &gone);
    assert_eq!(judged.dest_only_checked, 2, "both dest-only entries");
    trips(DEST_ONLY_CHANGED, || {
        assert_step_was_safe(&before, &whole, &act, Outcome::Failed(&failed()), &gone);
    });
    // The aside is named, but for another file.
    trips(DEST_ONLY_CHANGED, || {
        assert_step_was_safe(
            &before,
            &whole,
            &act,
            Outcome::Failed(&naming("/other.zip", aside)),
            &gone,
        );
    });
    // A real loss: the named aside is missing a dest-only entry.
    let torn = moved_into_an_archive_left_at_its_aside(aside, &["!", "!/a.txt"]);
    trips(DEST_ONLY_CHANGED, || {
        assert_step_was_safe(&before, &torn, &act, Outcome::Failed(&named), &gone);
    });
}

/// Clause 5 over that aside (the nightly lane's move-out finding): a moved
/// entry that didn't land (a conditional skip) counts as still in place inside
/// an aside the failure names for its archive, and only there. An unnamed
/// aside, one named for another file, or one missing the entry still trips it.
#[test]
fn clause_5_an_unlanded_source_entry_whole_only_at_its_archives_aside_needs_the_failure_to_name_it() {
    let before = snapshot(&zipped(b"PK|old"));
    let aside = "/box.zip.cmdr-temp-00000000-0000-0000-0000-000000000003";
    let whole = moved_into_an_archive_left_at_its_aside(aside, &["!", "!/a.txt", "!/b.txt"]);
    let gone = Leniency {
        sessions_gone: vec![A.to_owned()],
        ..Leniency::default()
    };
    let naming = |path: &str| WriteErrorEvent {
        error: WriteOperationError::OriginalsKeptAside {
            cause: Box::new(failed().error),
            recovered: vec![RecoveredOriginal {
                path: path.to_owned(),
                kept_at: aside.to_owned(),
                reason: crate::types::KeptAsideReason::ReplaceInterrupted,
            }],
        },
        ..failed()
    };
    let act = archive_move(true);
    assert_step_was_safe(&before, &whole, &act, Outcome::Failed(&naming("/box.zip")), &gone);
    trips(MOVE_REMOVED_UNLANDED, || {
        assert_step_was_safe(&before, &whole, &act, Outcome::Failed(&failed()), &gone);
    });
    // The aside is named, but for another file.
    trips(MOVE_REMOVED_UNLANDED, || {
        assert_step_was_safe(&before, &whole, &act, Outcome::Failed(&naming("/other.zip")), &gone);
    });
    // A real loss: the named aside is missing the moved entry.
    let torn = moved_into_an_archive_left_at_its_aside(aside, &["!", "!/b.txt"]);
    trips(MOVE_REMOVED_UNLANDED, || {
        assert_step_was_safe(&before, &torn, &act, Outcome::Failed(&naming("/box.zip")), &gone);
    });
}

/// A move of A's `/box.zip!/a.txt` (out) onto B's `/dest`, or of A's
/// `/src/one.txt` into `/box.zip!`.
fn archive_move(out: bool) -> StepAct {
    StepAct::Transfer(Transfer {
        is_move: true,
        source_volume: A.to_owned(),
        sources: vec![if out { "/box.zip!/a.txt" } else { "/src/one.txt" }.to_owned()],
        dest_volume: if out { B } else { A }.to_owned(),
        dest_folder: if out { "/dest" } else { "/box.zip!" }.to_owned(),
        policy: ConflictResolution::Stop,
        answer: ConflictResolution::Skip,
        rewrites: Some("/box.zip".to_owned()),
        skips_folder_merges: false,
        carries_on: false,
    })
}

#[test]
fn clause_4_a_move_out_whose_landing_isnt_durable_keeps_its_sources_and_says_so() {
    let before = snapshot(&zipped(b"PK|old"));
    let mut entries = zipped(b"PK|old");
    entries.push((B, "/dest/a.txt", file(b"z001|a")));
    let after = snapshot(&entries);
    let mut event = complete(WriteOperationType::Move);
    trips(DELIVERY_MISSING, || {
        judge(&before, &after, &archive_move(true), Outcome::Complete(&event));
    });
    event.durability_unconfirmed = Some(crate::types::DurabilityUnconfirmed { volume_name: None });
    judge(&before, &after, &archive_move(true), Outcome::Complete(&event));
}

#[test]
fn clause_4_a_move_into_an_archive_that_skipped_anything_keeps_every_source() {
    // `/src/b.txt` clashes with the archive's `b.txt` and is skipped, so the
    // move removes no source at all, `/src/one.txt` included.
    let mut start = zipped(b"PK|old");
    start.push((A, "/src/b.txt", file(b"a002|b")));
    let before = snapshot(&start);
    let mut entries = zipped(b"PK|new");
    entries.push((A, "/src/b.txt", file(b"a002|b")));
    entries.push((A, "/box.zip!/one.txt", file(b"a001|one")));
    let after = snapshot(&entries);
    let act = match archive_move(false) {
        StepAct::Transfer(transfer) => StepAct::Transfer(Transfer {
            sources: vec!["/src/b.txt".to_owned(), "/src/one.txt".to_owned()],
            policy: ConflictResolution::Skip,
            ..transfer
        }),
        _ => unreachable!(),
    };
    let mut event = complete(WriteOperationType::ArchiveEdit);
    trips(DELIVERY_MISSING, || {
        judge(&before, &after, &act, Outcome::Complete(&event));
    });
    event.files_skipped = 1;
    judge(&before, &after, &act, Outcome::Complete(&event));
}

/// Clause 4: an original that a move keeps because nothing proves it unchanged is excused where its
/// volume turned the look at it down. Anywhere else "unproven" is a false alarm, and the move has to
/// finish.
#[test]
fn clause_4_an_unproven_original_stays_only_where_its_volume_refused_the_look() {
    let before = snapshot(&zipped(b"PK|old"));
    let mut entries = zipped(b"PK|new");
    entries.push((A, "/box.zip!/one.txt", file(b"a001|one")));
    let after = snapshot(&entries);
    let act = archive_move(false);
    let refused_at = |path: &str| Leniency {
        looks_refused_at: vec![(A.to_owned(), path.to_owned())],
        ..Leniency::default()
    };
    let told = |unproven_count| WriteCompleteEvent {
        appeared_during_move: Some(crate::types::AppearedDuringMove {
            item_count: 0,
            changed_count: 0,
            unproven_count,
            undated_count: 0,
            not_held_count: 0,
            streams_kept_count: 0,
            archive_unconfirmed: false,
            folder_name: "src".to_owned(),
            folder_count: 1,
        }),
        ..complete(WriteOperationType::ArchiveEdit)
    };
    let judge = |event: &WriteCompleteEvent, leniency: &Leniency| {
        assert_step_was_safe(&before, &after, &act, Outcome::Complete(event), leniency);
    };
    judge(&told(1), &refused_at("/src/one.txt"));
    trips(DELIVERY_MISSING, || judge(&told(1), &Leniency::default()));
    trips(DELIVERY_MISSING, || judge(&told(1), &refused_at("/src/two.txt")));
    trips(DELIVERY_MISSING, || judge(&told(0), &refused_at("/src/one.txt")));
}

/// A zip holding `entries` (name, bytes), dated so the bytes don't read the
/// wall clock.
fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    let mut writer = zip::ZipWriter::new(&mut out);
    for (name, bytes) in entries {
        let options =
            cmdr_archive::mutator::with_entry_mtime(zip::write::SimpleFileOptions::default(), std::time::UNIX_EPOCH);
        writer.start_file(*name, options).expect("the entry starts");
        std::io::Write::write_all(&mut writer, bytes).expect("the entry writes");
    }
    writer.finish().expect("the zip finishes");
    out.into_inner()
}

/// An archive moved or copied into another rides as one of its entries, and
/// the snapshot expands it too, so what it holds stays judged; one that
/// doesn't read whole stays a plain entry, as a torn archive file does.
#[tokio::test]
async fn the_snapshot_expands_an_archive_held_inside_another() {
    use cmdr_fs::app_path::{AppPath, PathFlavor};
    let inner = zip_of(&[("x.txt", b"z001|x")]);
    let outer = zip_of(&[
        ("inner.zip", &inner),
        ("torn.zip", b"PK|not a zip"),
        ("a.txt", b"z002|a"),
    ]);
    let store = std::sync::Arc::new(cmdr_fs::volume::InMemoryVolume::new(A));
    let path = AppPath::from_normalized_as("/box.zip", PathFlavor::Posix).expect("a path");
    store
        .import_file_at(path, outer, None)
        .await
        .expect("the archive imports");
    let host = cmdr_fs::volume::host::VolumeHost::builder()
        .runtime(tokio::runtime::Handle::current())
        .build();
    let mut taken = Snapshot::new();
    taken.add_store(&store, &host).await;
    assert_eq!(
        taken.get(A, "/box.zip!/inner.zip"),
        Some(&file_dated(&inner, &taken, "/box.zip!/inner.zip"))
    );
    assert_eq!(taken.get(A, "/box.zip!/inner.zip!"), Some(&Node::Dir));
    assert_eq!(
        taken.get(A, "/box.zip!/inner.zip!/x.txt").and_then(Node::bytes),
        Some(&b"z001|x"[..])
    );
    assert_eq!(taken.get(A, "/box.zip!/torn.zip!"), None);
    assert_eq!(
        taken.get(A, "/box.zip!/torn.zip").and_then(Node::bytes),
        Some(&b"PK|not a zip"[..])
    );
    assert!(taken.is_expanded(A, "/box.zip!/inner.zip"));
}

/// `bytes` with the date the snapshot read for `path`.
fn file_dated(bytes: &[u8], taken: &Snapshot, path: &str) -> Node {
    let modified = match taken.get(A, path) {
        Some(Node::File { modified, .. }) => *modified,
        _ => None,
    };
    Node::File {
        bytes: bytes.to_vec(),
        modified,
    }
}

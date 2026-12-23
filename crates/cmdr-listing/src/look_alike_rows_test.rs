//! A change that names a row in another Unicode form: one file is one row, two files are two.
//!
//! The pane once showed a copied `árvíz.txt` twice over a mounted share, because the folder read
//! spelled it decomposed and the copy's own report composed, and rows matched by exact spelling.
//! Deleting the "duplicate" would have deleted the only copy (#2229). ❗ The opposite mistake
//! is worse: a byte-exact server holds both forms as two files, and hiding either leads a person
//! to overwrite or delete what they can't see. So each case here runs per answer a volume gives
//! about its two forms.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::entry::{FileEntry, TagRef};
use cmdr_fs::testing::wait_until;
use cmdr_fs::volume::{DirectoryChange, InMemoryVolume, UnicodeForms, Volume};

use crate::diff::DiffChangeType;
use crate::pipeline::{OverlayRows, Prepared};
use crate::testing::{
    ScriptedListVolume, TestEngine, TestListing, TestListingGuard, app_text, hold_diffs, pending_changes,
    replace_entries,
};

/// The copy's report: composed.
const NFC: &str = "file 1 \u{2013} \u{e1}rv\u{ed}z.txt";
/// The folder read over the mount: decomposed.
const NFD: &str = "file 1 \u{2013} a\u{301}rvi\u{301}z.txt";
const VOLUME: &str = "share";
const DIR: &str = "/share";

fn dir() -> AppPathBuf {
    app_text(DIR)
}

fn row(name: &str, inode: u64, size: u64) -> FileEntry {
    let mut entry = FileEntry::test_row(name, format!("{DIR}/{name}"), false, false);
    entry.inode = Some(inode);
    entry.size = Some(size);
    entry
}

/// The disk a re-read sees: exactly `on_disk`, on a volume that says `forms`.
fn engine(forms: UnicodeForms, on_disk: &[&str]) -> TestEngine {
    let volume = InMemoryVolume::with_entries("share", on_disk.iter().map(|name| row(name, 1, 1)).collect())
        .with_unicode_forms(forms);
    TestEngine::builder()
        .volume(VOLUME, Arc::new(volume) as Arc<dyn Volume>)
        .build()
}

fn shows(engine: &TestEngine, forms: UnicodeForms, entries: Vec<FileEntry>) -> TestListingGuard {
    let listing = TestListing::new()
        .volume(VOLUME)
        .path(DIR)
        .unicode_forms(forms)
        .entries(entries)
        .insert(engine, "look-alike");
    hold_diffs(engine, listing.id());
    listing
}

fn change(engine: &TestEngine, change: DirectoryChange) {
    engine.directory_changed(VOLUME, &dir(), change);
}

/// The rows by name, in byte order, so an assertion doesn't rest on how twins sort.
fn names(listing: &TestListingGuard) -> Vec<String> {
    let mut names = listing.entry_names();
    names.sort();
    names
}

/// Waits for the re-read a change called for to land `expected`.
fn settles_on(listing: &TestListingGuard, expected: &[&str]) {
    let mut expected: Vec<&str> = expected.to_vec();
    expected.sort_unstable();
    wait_until(Duration::from_secs(5), "the re-read to land", || {
        names(listing) == expected
    });
}

const EVERY_ANSWER: [UnicodeForms; 4] = [
    UnicodeForms::OneName,
    UnicodeForms::FoundByEither,
    UnicodeForms::TwoNames,
    UnicodeForms::CantTell,
];

// ── One file never shows as two ──────────────────────────────────────

#[test]
fn a_copy_reported_after_the_folder_read_updates_the_row_the_read_gave() {
    for (read, reported) in [(NFD, NFC), (NFC, NFD)] {
        for forms in [UnicodeForms::OneName, UnicodeForms::FoundByEither] {
            let engine = engine(forms, &[read]);
            let listing = shows(&engine, forms, vec![row(read, 7, 10), row("z.txt", 8, 1)]);
            change(&engine, DirectoryChange::Added(row(reported, 7, 20)));

            assert_eq!(
                names(&listing),
                names_of(&[read, "z.txt"]),
                "{forms:?}: the read's spelling stays"
            );
            let held = &listing.entries()[0];
            assert_eq!(held.size, Some(20), "{forms:?}: the newer facts land");
            assert_eq!(held.path.wire(), format!("{DIR}/{read}"), "{forms:?}");
            let changes = pending_changes(&engine, listing.id());
            assert_eq!(changes.len(), 1);
            assert_eq!(
                changes[0].change_type,
                DiffChangeType::Modify,
                "{forms:?}: no row came or went"
            );
        }
    }
}

fn names_of(names: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = names.iter().map(ToString::to_string).collect();
    names.sort();
    names
}

#[test]
fn a_folder_read_after_the_copys_report_leaves_one_row_and_keeps_the_cursor_on_it() {
    for forms in [UnicodeForms::OneName, UnicodeForms::FoundByEither] {
        let engine = engine(forms, &[NFD]);
        let listing = shows(&engine, forms, vec![row("a.txt", 1, 1)]);
        change(&engine, DirectoryChange::Added(row(NFC, 7, 10)));
        let heard = pending_changes(&engine, listing.id()).len();

        let read = vec![row("a.txt", 1, 1), row(NFD, 7, 10)];
        let read = Prepared::for_test(read, OverlayRows::Recounted(0)).claiming_forms(forms);
        replace_entries(&engine, listing.id(), read);

        assert_eq!(names(&listing), names_of(&["a.txt", NFD]));
        // The pane maps the cursor and the selection through these: a remove and an add would
        // drop the file from the selection and slide the cursor to its neighbor.
        let changes = pending_changes(&engine, listing.id()).split_off(heard);
        assert_eq!(changes.len(), 1, "{forms:?}: {changes:?}");
        assert_eq!(changes[0].change_type, DiffChangeType::Modify);
        assert_eq!(changes[0].index, 1);
        assert_eq!(changes[0].entry.name.wire(), NFD, "the pane hears the new spelling");
    }
}

#[test]
fn an_update_under_the_other_form_lands_on_the_row() {
    for forms in [UnicodeForms::OneName, UnicodeForms::FoundByEither] {
        let engine = engine(forms, &[NFD]);
        let mut held = row(NFD, 7, 10);
        held.tags = vec![TagRef {
            name: "Red".to_string(),
            color: 6,
        }];
        let listing = shows(&engine, forms, vec![held]);
        change(&engine, DirectoryChange::Modified(row(NFC, 7, 30)));

        let entries = listing.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(
            (entries[0].size, entries[0].tags.len()),
            (Some(30), 1),
            "tags carry over too"
        );
    }
}

#[test]
fn a_removal_under_the_other_form_takes_the_row_with_it() {
    let engine = engine(UnicodeForms::OneName, &[]);
    let listing = shows(
        &engine,
        UnicodeForms::OneName,
        vec![row(NFD, 7, 10), row("z.txt", 8, 1)],
    );
    change(&engine, DirectoryChange::Removed(NFC.to_string()));
    assert_eq!(names(&listing), ["z.txt"]);
}

#[test]
fn a_removal_nobody_can_place_reads_the_folder_and_takes_no_row_on_a_guess() {
    for forms in [UnicodeForms::FoundByEither, UnicodeForms::CantTell] {
        // The other file is what went: the decomposed one is still there.
        let engine = engine(forms, &[NFD, "z.txt"]);
        let listing = shows(&engine, forms, vec![row(NFD, 7, 10), row("old.txt", 8, 1)]);
        change(&engine, DirectoryChange::Removed(NFC.to_string()));
        assert!(names(&listing).contains(&NFD.to_string()), "{forms:?}");
        settles_on(&listing, &[NFD, "z.txt"]);

        // And here it was the row's own file, so the read takes the row away.
        let engine = self::engine(forms, &["z.txt"]);
        let listing = shows(&engine, forms, vec![row(NFD, 7, 10), row("z.txt", 1, 1)]);
        change(&engine, DirectoryChange::Removed(NFC.to_string()));
        settles_on(&listing, &["z.txt"]);
    }
}

#[test]
fn a_rename_reported_under_the_other_form_moves_the_one_row() {
    let forms = UnicodeForms::OneName;
    let engine = engine(forms, &["new.txt"]);
    let listing = shows(&engine, forms, vec![row(NFD, 7, 10)]);
    change(
        &engine,
        DirectoryChange::Renamed {
            old_name: NFC.to_string(),
            new_entry: row("new.txt", 7, 10),
        },
    );
    assert_eq!(names(&listing), ["new.txt"]);
}

#[test]
fn a_rename_that_only_respells_a_name_shows_the_new_spelling_once() {
    for forms in EVERY_ANSWER {
        let engine = engine(forms, &[NFC]);
        let listing = shows(&engine, forms, vec![row(NFD, 7, 10)]);
        let renamed = DirectoryChange::Renamed {
            old_name: NFD.to_string(),
            new_entry: row(NFC, 7, 10),
        };
        change(&engine, renamed.clone());
        assert_eq!(names(&listing), [NFC], "{forms:?}");
        change(&engine, renamed);
        settles_on(&listing, &[NFC]);
    }
}

#[test]
fn a_watchers_batch_naming_the_other_form_patches_the_one_row() {
    let forms = UnicodeForms::OneName;
    let engine = engine(forms, &[NFD]);
    let listing = shows(&engine, forms, vec![row(NFD, 7, 10), row("gone.txt", 8, 1)]);
    let at = |name: &str| PathBuf::from(format!("{DIR}/{name}"));
    engine.observe_children(
        &listing.listing_id(),
        vec![(at(NFC), Some(row(NFC, 7, 40))), (at(NFD), Some(row(NFD, 7, 40)))],
    );
    assert_eq!(names(&listing), names_of(&[NFD, "gone.txt"]));

    engine.observe_children(&listing.listing_id(), vec![(at(NFC), None), (at("gone.txt"), None)]);
    assert!(
        names(&listing).is_empty(),
        "the removal finds the row under either form"
    );
}

// ── Two files always show as two ─────────────────────────────────────

#[test]
fn a_byte_exact_volume_keeps_both_rows() {
    for (held, arriving) in [(NFD, NFC), (NFC, NFD)] {
        let forms = UnicodeForms::TwoNames;
        let engine = engine(forms, &[held, arriving]);
        let listing = shows(&engine, forms, vec![row(held, 7, 10)]);
        // One inode on purpose: two hard links are still two names.
        change(&engine, DirectoryChange::Added(row(arriving, 7, 20)));
        assert_eq!(names(&listing), names_of(&[held, arriving]));

        change(&engine, DirectoryChange::Modified(row(arriving, 7, 21)));
        let sizes: Vec<_> = listing
            .entries()
            .iter()
            .map(|e| (e.name.wire().into_owned(), e.size))
            .collect();
        assert!(
            sizes.contains(&(held.to_string(), Some(10))),
            "the other file's row is untouched"
        );
        assert!(sizes.contains(&(arriving.to_string(), Some(21))));

        change(&engine, DirectoryChange::Removed(arriving.to_string()));
        assert_eq!(names(&listing), [held], "and only the named one goes");
        change(&engine, DirectoryChange::Removed(arriving.to_string()));
        assert_eq!(names(&listing), [held], "a second report can't take its look-alike");
    }
}

#[test]
fn a_volume_that_cant_tell_shows_what_the_folder_holds() {
    for forms in [UnicodeForms::FoundByEither, UnicodeForms::CantTell] {
        // Two files: the second came from a copy, with an inode of its own.
        let engine = engine(forms, &[NFD, NFC]);
        let listing = shows(&engine, forms, vec![row(NFD, 7, 10)]);
        change(&engine, DirectoryChange::Added(row(NFC, 9, 20)));
        assert_eq!(
            names(&listing),
            [NFD],
            "{forms:?}: nothing merged and nothing doubled meanwhile"
        );
        assert_eq!(
            listing.entries()[0].size,
            Some(10),
            "{forms:?}: the held row keeps its own facts"
        );
        settles_on(&listing, &[NFD, NFC]);

        // One file, replaced, so its inode moved.
        let engine = self::engine(forms, &[NFD]);
        let listing = shows(&engine, forms, vec![row(NFD, 7, 10)]);
        change(&engine, DirectoryChange::Modified(row(NFC, 9, 20)));
        wait_until(Duration::from_secs(5), "the re-read to land", || {
            listing.entries()[0].size != Some(10)
        });
        assert_eq!(names(&listing), [NFD]);
    }
}

#[test]
fn one_inode_proves_nothing_where_lookups_were_never_tried() {
    // An NFS server's ext4: two hard links, two names, one inode.
    let engine = engine(UnicodeForms::CantTell, &[NFD, NFC]);
    let listing = shows(&engine, UnicodeForms::CantTell, vec![row(NFD, 7, 10)]);
    change(&engine, DirectoryChange::Added(row(NFC, 7, 10)));
    settles_on(&listing, &[NFD, NFC]);
}

#[test]
fn a_reread_never_hands_a_selection_from_one_file_to_its_look_alike() {
    // Between two reads the composed file went and a decomposed one came. Reported as one row
    // that changed, a selected `NFC` would leave its look-alike selected, and F8 would take it.
    for forms in [
        UnicodeForms::TwoNames,
        UnicodeForms::CantTell,
        UnicodeForms::FoundByEither,
    ] {
        let engine = engine(forms, &[NFD]);
        let listing = shows(&engine, forms, vec![row(NFC, 7, 10)]);
        let read = Prepared::for_test(vec![row(NFD, 9, 10)], OverlayRows::Recounted(0)).claiming_forms(forms);
        replace_entries(&engine, listing.id(), read);
        let mut kinds: Vec<_> = pending_changes(&engine, listing.id())
            .iter()
            .map(|change| format!("{:?}", change.change_type))
            .collect();
        kinds.sort();
        assert_eq!(kinds, ["Add", "Remove"], "{forms:?}");
    }
}

#[test]
fn two_rows_that_become_one_leave_the_survivor_where_it_was() {
    // What a listing that already showed both looks like when the read finds one: the row that
    // went takes its own selection along, and the one that stayed keeps its own.
    for forms in EVERY_ANSWER {
        let engine = engine(forms, &[NFD]);
        let listing = shows(
            &engine,
            forms,
            vec![row("a.txt", 1, 1), row(NFD, 7, 10), row(NFC, 7, 10)],
        );
        let gone = listing
            .entries()
            .iter()
            .position(|e| e.name == NFC)
            .expect("both are held");
        let read = vec![row("a.txt", 1, 1), row(NFD, 7, 10)];
        let read = Prepared::for_test(read, OverlayRows::Recounted(0)).claiming_forms(forms);
        replace_entries(&engine, listing.id(), read);
        let changes = pending_changes(&engine, listing.id());
        assert_eq!(changes.len(), 1, "{forms:?}: {changes:?}");
        assert_eq!(
            (changes[0].change_type, changes[0].index),
            (DiffChangeType::Remove, gone)
        );
    }
}

#[test]
fn two_files_the_mount_lists_under_one_spelling_are_two_rows_in_the_diff_too() {
    // macOS spells every SMB name decomposed, so a server's two files arrive as two rows with
    // ONE path. The pane has to hear about the second, or every selected row below it is off
    // by one and names its neighbor.
    let forms = UnicodeForms::FoundByEither;
    let engine = engine(forms, &[NFD]);
    let listing = shows(&engine, forms, vec![row(NFD, 7, 10), row("z.txt", 8, 1)]);
    let twins = vec![row(NFD, 9, 20), row(NFD, 7, 10), row("z.txt", 8, 1)];
    let read = Prepared::for_test(twins.clone(), OverlayRows::Recounted(0)).claiming_forms(forms);
    replace_entries(&engine, listing.id(), read);
    let changes = pending_changes(&engine, listing.id());
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0].change_type, DiffChangeType::Add);
    assert_eq!(
        changes[0].entry.inode,
        Some(9),
        "the one that came, told apart by its inode"
    );

    let read = Prepared::for_test(twins, OverlayRows::Recounted(0)).claiming_forms(forms);
    replace_entries(&engine, listing.id(), read);
    assert_eq!(
        pending_changes(&engine, listing.id()).len(),
        1,
        "an unchanged folder reports nothing more"
    );

    let read = vec![row(NFD, 9, 20), row("z.txt", 8, 1)];
    let read = Prepared::for_test(read, OverlayRows::Recounted(0)).claiming_forms(forms);
    replace_entries(&engine, listing.id(), read);
    let changes = pending_changes(&engine, listing.id()).split_off(1);
    assert_eq!(changes.len(), 1, "{changes:?}");
    assert_eq!(changes[0].change_type, DiffChangeType::Remove);
    assert_eq!(changes[0].entry.inode, Some(7));
}

#[test]
fn a_folder_that_gained_a_row_since_it_was_read_still_finds_its_look_alike() {
    // The index of composed names is built by the first question and then has to learn each row
    // a patch adds, or the row a copy just added is the one its look-alike doubles.
    let forms = UnicodeForms::OneName;
    let engine = engine(forms, &[]);
    let listing = shows(&engine, forms, vec![row("caf\u{e9}", 1, 1)]);
    change(&engine, DirectoryChange::Added(row("na\u{ef}ve", 2, 1)));
    change(&engine, DirectoryChange::Added(row("nai\u{308}ve", 2, 5)));
    assert_eq!(names(&listing), names_of(&["caf\u{e9}", "na\u{ef}ve"]));

    change(&engine, DirectoryChange::Removed("nai\u{308}ve".to_string()));
    change(&engine, DirectoryChange::Added(row("nai\u{308}ve", 3, 1)));
    assert_eq!(
        names(&listing),
        names_of(&["caf\u{e9}", "nai\u{308}ve"]),
        "a removed row's name is free again"
    );
}

#[test]
fn one_file_stays_one_row_whatever_order_a_read_and_a_patch_land_in() {
    // A re-read is under way when the copy reports the file. The read saw the file (decomposed)
    // or started before it was there, and the landing checks the patched name again.
    for forms in [UnicodeForms::OneName, UnicodeForms::FoundByEither] {
        for read_saw_it in [true, false] {
            let engine = engine(forms, &[NFC]);
            let listing = shows(&engine, forms, vec![row("a.txt", 1, 1)]);
            let read = engine.begin_read(&listing.listing_id()).expect("the listing is open");
            change(&engine, DirectoryChange::Added(row(NFC, 1, 10)));
            let mut found = vec![row("a.txt", 1, 1)];
            if read_saw_it {
                found.push(row(NFD, 1, 10));
            }
            let runtime = tokio::runtime::Runtime::new().expect("a runtime");
            runtime.block_on(engine.refresh_from_entries(read, found));
            let expected = if read_saw_it { NFD } else { NFC };
            assert_eq!(names(&listing), names_of(&["a.txt", expected]), "{forms:?}");
        }
    }
}

#[test]
fn a_file_removed_under_one_form_while_a_read_saw_the_other_stays_gone() {
    let forms = UnicodeForms::OneName;
    let engine = engine(forms, &["a.txt"]);
    let listing = shows(&engine, forms, vec![row("a.txt", 1, 1), row(NFC, 7, 10)]);
    let read = engine.begin_read(&listing.listing_id()).expect("the listing is open");
    change(&engine, DirectoryChange::Removed(NFC.to_string()));
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    runtime.block_on(engine.refresh_from_entries(read, vec![row("a.txt", 1, 1), row(NFD, 7, 10)]));
    assert_eq!(names(&listing), ["a.txt"]);
}

#[test]
fn a_burst_of_look_alikes_reads_the_folder_once() {
    // Copying many accented files over a share can ask per file. `ScriptedListVolume` hands out
    // one answer per read, so what's left in the script counts the reads.
    let on_disk = vec![row(NFD, 9, 5)];
    let script = (0..10).map(|_| (Duration::ZERO, on_disk.clone())).collect();
    let volume = Arc::new(ScriptedListVolume::new("share", script));
    let engine = TestEngine::builder()
        .volume(VOLUME, Arc::clone(&volume) as Arc<dyn Volume>)
        .build();
    let listing = shows(&engine, UnicodeForms::CantTell, vec![row(NFD, 7, 10)]);
    for size in 0..50 {
        change(&engine, DirectoryChange::Added(row(NFC, 9, size)));
    }
    wait_until(Duration::from_secs(5), "the re-read to land", || {
        listing.entries()[0].size == Some(5)
    });
    assert_eq!(volume.unread(), 9, "50 changes, one read");
}

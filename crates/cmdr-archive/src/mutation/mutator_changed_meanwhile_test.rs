//! Another app saves the zip while an edit runs: its version stays, byte for
//! byte, Cmdr's own build goes, and the edit says why. The other save comes at
//! every step the hooks can name, ❌ never by the clock, in every size, and both
//! ways apps save: a finished file renamed over the zip, and the zip written in
//! place.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use super::*;
use crate::test_fixtures::{build_zip, stored};

/// When the other app saves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Moment {
    /// After the zip was opened for planning, before the edit reads it.
    BeforeTheRead,
    /// Once the zip is read, before anything of the new one is written.
    BeforeTheBuild,
    /// As the build's temp is about to be made.
    AtTheTemp,
    /// With part of the new entries written.
    MidBuild,
    /// The last thing before the new zip takes the name.
    BeforeTheSwap,
}

const EVERY_MOMENT: [Moment; 5] = [
    Moment::BeforeTheRead,
    Moment::BeforeTheBuild,
    Moment::AtTheTemp,
    Moment::MidBuild,
    Moment::BeforeTheSwap,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum How {
    Renamed,
    InPlace,
}

/// Longer than one chunk of an add, so an edit has a middle.
const ADDED_LEN: usize = ADD_CHUNK_BYTES * 3;

fn original_bytes() -> Vec<u8> {
    zip_holding(b"the first version")
}

/// A zip whose entries differ from [`original_bytes`]' in what they hold, and
/// whose length follows `content`'s.
fn zip_holding(content: &[u8]) -> Vec<u8> {
    build_zip(&[
        stored("notes.txt", content.to_vec()),
        stored("gone.txt", b"a second entry".to_vec()),
    ])
}

/// The other app's version: shorter, longer, and exactly as long.
fn other_versions() -> [(&'static str, Vec<u8>); 3] {
    let same = zip_holding(b"THE NEXT VERSION!");
    assert_eq!(same.len(), original_bytes().len());
    [
        ("shorter", zip_holding(b"2nd")),
        ("longer", zip_holding(&[b'n'; 5_000])),
        ("the same size", same),
    ]
}

/// Appends only, so it takes the quick add.
fn an_add() -> Changeset {
    Changeset {
        adds: vec![AddEntry {
            inner_path: "added.bin".to_string(),
            source: AddSource::Bytes(vec![7; ADDED_LEN]),
        }],
        ..Changeset::default()
    }
}

/// Drops an entry too, so it takes the full rewrite.
fn a_delete_and_an_add() -> Changeset {
    Changeset {
        deletes: vec!["gone.txt".to_string()],
        ..an_add()
    }
}

/// A zip in a folder of its own, dated a day back, so any save moves its date.
struct Fixture {
    tmp: tempfile::TempDir,
    zip: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let zip = tmp.path().join("a.zip");
        std::fs::write(&zip, original_bytes()).expect("the zip");
        date(&zip, a_day_ago());
        Self { tmp, zip }
    }

    fn bytes(&self) -> Vec<u8> {
        std::fs::read(&self.zip).expect("the zip is there")
    }

    fn names(&self) -> Vec<String> {
        std::fs::read_dir(self.tmp.path())
            .expect("list")
            .map(|entry| entry.expect("an entry").file_name().to_string_lossy().into_owned())
            .collect()
    }
}

fn a_day_ago() -> SystemTime {
    SystemTime::now() - Duration::from_secs(24 * 60 * 60)
}

fn date(path: &Path, modified: SystemTime) {
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(modified))
        .expect("date the file");
}

/// What the other app does to the zip. `false`: Windows wouldn't let it, since
/// the zip is open, so the zip is still the one the edit read.
fn save(zip: &Path, bytes: &[u8], how: How) -> bool {
    let saved = match how {
        How::InPlace => std::fs::write(zip, bytes),
        How::Renamed => {
            let finished = zip.with_file_name("other-app.part");
            std::fs::write(&finished, bytes).expect("the other app's own file");
            let renamed = std::fs::rename(&finished, zip);
            if renamed.is_err() {
                std::fs::remove_file(&finished).expect("the other app gives up");
            }
            renamed
        }
    };
    assert!(saved.is_ok() || cfg!(windows), "{saved:?}");
    saved.is_ok()
}

/// Hooks that run `act` once, at `moment`.
struct At<'a> {
    moment: Moment,
    zip: &'a Path,
    act: &'a (dyn Fn() + Sync),
    done: AtomicBool,
}

impl<'a> At<'a> {
    fn new(moment: Moment, zip: &'a Path, act: &'a (dyn Fn() + Sync)) -> Self {
        Self {
            moment,
            zip,
            act,
            done: AtomicBool::new(false),
        }
    }

    fn once(&self, now: bool) {
        if now && !self.done.swap(true, Ordering::SeqCst) {
            (self.act)();
        }
    }
}

impl MutationHooks for At<'_> {
    fn on_progress(&self, progress: MutationProgress) {
        let started = progress.bytes_done > ADD_CHUNK_BYTES as u64;
        self.once(match self.moment {
            Moment::BeforeTheBuild => true,
            Moment::MidBuild => started,
            _ => false,
        });
    }

    fn note_pending(&self, path: &Path) {
        self.once(match self.moment {
            Moment::AtTheTemp => path != self.zip,
            Moment::BeforeTheSwap => path == self.zip,
            _ => false,
        });
    }
}

/// Runs `changeset` on `fixture`'s zip with `act` happening at `moment`.
fn edit(
    fixture: &Fixture,
    changeset: &Changeset,
    moment: Moment,
    act: &(dyn Fn() + Sync),
) -> Result<(), MutationError> {
    let original = OriginalZip::open(&fixture.zip).expect("the zip opens");
    if moment == Moment::BeforeTheRead {
        act();
    }
    let hooks = At::new(moment, &fixture.zip, act);
    let result = apply_to(original, changeset, &hooks);
    assert!(
        moment == Moment::BeforeTheRead || hooks.done.load(Ordering::SeqCst),
        "{moment:?} came"
    );
    result
}

#[test]
fn a_zip_another_app_saved_meanwhile_stays() {
    for (kind, changeset) in [("add", an_add()), ("delete and add", a_delete_and_an_add())] {
        for moment in EVERY_MOMENT {
            for (size, other) in other_versions() {
                for how in [How::Renamed, How::InPlace] {
                    let label = format!("{kind}, {moment:?}, {size}, {how:?}");
                    let fixture = Fixture::new();
                    let saved = AtomicBool::new(false);

                    let result = edit(&fixture, &changeset, moment, &|| {
                        saved.store(save(&fixture.zip, &other, how), Ordering::SeqCst);
                    });

                    if !saved.load(Ordering::SeqCst) {
                        assert!(result.is_ok(), "{label}: {result:?}");
                        continue;
                    }
                    assert!(
                        matches!(result, Err(MutationError::ChangedMeanwhile)),
                        "{label}: {result:?}"
                    );
                    assert_eq!(fixture.bytes(), other, "{label}: the other app's zip stays");
                    assert_eq!(fixture.names(), ["a.zip"], "{label}: nothing of ours is left");
                }
            }
        }
    }
}

/// A disk that numbers no files leaves it to size and date, both ways.
#[test]
fn without_file_numbers_the_size_and_date_decide() {
    for save_meanwhile in [true, false] {
        let fixture = Fixture::new();
        let _hidden = cmdr_fs::file_identity::hide_identity_of(&[&fixture.zip]);

        let result = edit(&fixture, &an_add(), Moment::MidBuild, &|| {
            if save_meanwhile {
                save(&fixture.zip, &zip_holding(b"THE NEXT VERSION!"), How::InPlace);
            }
        });

        let refused = matches!(result, Err(MutationError::ChangedMeanwhile));
        assert_eq!(refused, save_meanwhile, "{result:?}");
        assert_eq!(result.is_ok(), !save_meanwhile, "{result:?}");
    }
}

/// Windows keeps no zip open while an edit is planned, so another app can save it then. It's
/// looked at before the edit's first read, and an untouched one takes the edit.
#[test]
fn a_zip_nothing_holds_open_while_the_edit_is_planned_is_looked_at_first() {
    for how in [How::Renamed, How::InPlace] {
        for (size, other) in other_versions() {
            let fixture = Fixture::new();
            let original = OriginalZip::open_unpinned(&fixture.zip);
            assert!(save(&fixture.zip, &other, how), "nothing holds it open");

            let result = apply_to(original, &an_add(), &NoHooks);

            assert!(
                matches!(result, Err(MutationError::ChangedMeanwhile)),
                "{size}, {how:?}: {result:?}"
            );
            assert_eq!(fixture.bytes(), other, "{size}, {how:?}");
        }
    }
    let fixture = Fixture::new();
    let original = OriginalZip::open_unpinned(&fixture.zip);
    apply_to(original, &an_add(), &NoHooks).expect("nobody saved it");
}

/// A disk that numbers a file anew each time it's opened: the same, and an untouched zip
/// takes the edit.
#[test]
fn numbers_that_change_by_themselves_decide_nothing() {
    for save_meanwhile in [true, false] {
        let fixture = Fixture::new();
        let another = fixture.tmp.path().join("another.txt");
        std::fs::write(&another, b"another file").expect("another file");
        let original = OriginalZip::open(&fixture.zip).expect("open").renumbered_as(&another);
        if save_meanwhile {
            let saved = save(&fixture.zip, &zip_holding(b"THE NEXT VERSION!"), How::InPlace);
            assert!(saved, "nothing refuses a save in place");
        }

        let result = apply_to(original, &an_add(), &NoHooks);

        let refused = matches!(result, Err(MutationError::ChangedMeanwhile));
        assert_eq!(refused, save_meanwhile, "{result:?}");
        assert_eq!(result.is_ok(), !save_meanwhile, "{result:?}");
    }
}

/// No date is no proof, so the zip stays.
#[test]
fn a_zip_that_cant_be_told_apart_stays() {
    let fixture = Fixture::new();
    let original = OriginalZip::open(&fixture.zip).expect("open").without_a_date();

    let result = apply_to(original, &an_add(), &NoHooks);

    assert!(matches!(result, Err(MutationError::ChangedMeanwhile)), "{result:?}");
    assert_eq!(fixture.bytes(), original_bytes());
    assert_eq!(fixture.names(), ["a.zip"]);
}

/// A zip somebody deleted isn't made again.
#[test]
fn a_zip_deleted_meanwhile_stays_gone() {
    for changeset in [an_add(), a_delete_and_an_add()] {
        let fixture = Fixture::new();
        let deleted = AtomicBool::new(false);

        let result = edit(&fixture, &changeset, Moment::MidBuild, &|| {
            let removed = std::fs::remove_file(&fixture.zip);
            assert!(removed.is_ok() || cfg!(windows), "{removed:?}");
            deleted.store(removed.is_ok(), Ordering::SeqCst);
        });

        if deleted.load(Ordering::SeqCst) {
            assert!(matches!(result, Err(MutationError::ChangedMeanwhile)), "{result:?}");
            assert_eq!(fixture.names(), Vec::<String>::new());
        }
    }
}

/// A link put at the name is somebody's change too, even one that leads to the
/// very zip the edit read.
#[cfg(unix)]
#[test]
fn a_link_put_at_the_zips_name_stays() {
    let fixture = Fixture::new();
    let moved = fixture.tmp.path().join("moved.zip");

    let result = edit(&fixture, &an_add(), Moment::MidBuild, &|| {
        std::fs::rename(&fixture.zip, &moved).expect("move the zip");
        std::os::unix::fs::symlink(&moved, &fixture.zip).expect("link to it");
    });

    assert!(matches!(result, Err(MutationError::ChangedMeanwhile)), "{result:?}");
    assert_eq!(std::fs::read_link(&fixture.zip).expect("still the link"), moved);
    assert_eq!(std::fs::read(&moved).expect("the zip"), original_bytes());
}

/// Two edits in a row are two edits, not somebody else's save.
#[test]
fn an_edit_right_after_another_lands() {
    let fixture = Fixture::new();
    for name in ["one.txt", "two.txt"] {
        let changeset = Changeset {
            adds: vec![AddEntry {
                inner_path: name.to_string(),
                source: AddSource::Bytes(b"new".to_vec()),
            }],
            ..Changeset::default()
        };
        apply(&fixture.zip, &changeset, &NoHooks).expect("the edit lands");
    }
}

/// A cancel is still a cancel when the zip changed as well.
#[test]
fn a_cancel_stays_a_cancel() {
    struct Cancelled;
    impl MutationHooks for Cancelled {
        fn is_cancelled(&self) -> bool {
            true
        }
    }
    let fixture = Fixture::new();
    let original = OriginalZip::open(&fixture.zip).expect("open");
    let other = zip_holding(b"2nd");
    save(&fixture.zip, &other, How::InPlace);

    let result = apply_to(original, &an_add(), &Cancelled);

    assert!(matches!(result, Err(MutationError::Cancelled)), "{result:?}");
}

/// A date in the middle of a second, to the nanosecond.
fn an_exact_date() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::new(1_700_000_003, 123_456_789)
}

/// Nobody changed a zip whose date only got coarser: a sync app puts the date its server
/// keeps on the file once it uploaded it, which it may do right after Cmdr's own last edit.
#[test]
fn a_date_given_back_coarser_is_no_change() {
    let at = |seconds: u64, nanos: u32| SystemTime::UNIX_EPOCH + Duration::new(seconds, nanos);
    for coarser in [
        at(1_700_000_003, 123_456_700),
        at(1_700_000_003, 123_456_000),
        at(1_700_000_003, 123_000_000),
        at(1_700_000_003, 0),
        at(1_700_000_004, 0),
        // FAT's two seconds, cut (Linux) and rounded up (Windows).
        at(1_700_000_002, 0),
    ] {
        let fixture = Fixture::new();
        date(&fixture.zip, an_exact_date());

        let result = edit(&fixture, &an_add(), Moment::MidBuild, &|| date(&fixture.zip, coarser));

        assert!(result.is_ok(), "{coarser:?}: {result:?}");
    }
}

/// A date that moved is a save, on a disk that keeps whole seconds too.
#[test]
fn a_date_that_moved_is_a_change() {
    let whole = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_003);
    for (was, is) in [
        (whole, whole + Duration::from_secs(1)),
        (whole, whole - Duration::from_secs(1)),
        (whole, an_exact_date() + Duration::from_secs(1)),
        (an_exact_date(), an_exact_date() + Duration::from_millis(4)),
        (an_exact_date(), whole + Duration::from_secs(3)),
    ] {
        let fixture = Fixture::new();
        date(&fixture.zip, was);

        let result = edit(&fixture, &an_add(), Moment::MidBuild, &|| date(&fixture.zip, is));

        assert!(
            matches!(result, Err(MutationError::ChangedMeanwhile)),
            "{was:?} to {is:?}: {result:?}"
        );
    }
}

/// An edit that stops for a reason of its own says that one, unless the zip provably
/// changed: a drive that went away, or a disk that can't tell, is no word about the zip.
/// ❗ Not on Windows, which looks before the build too, and lets no open folder go.
#[cfg(unix)]
#[test]
fn a_build_that_stops_says_the_zip_changed_only_when_it_did() {
    #[derive(Debug, PartialEq)]
    enum Meanwhile {
        Saved,
        CantTell,
        DriveGone,
    }
    for meanwhile in [Meanwhile::Saved, Meanwhile::CantTell, Meanwhile::DriveGone] {
        let fixture = Fixture::new();
        let mut original = OriginalZip::open(&fixture.zip).expect("open");
        if meanwhile == Meanwhile::CantTell {
            original = original.without_a_date();
        }
        let changeset = Changeset {
            adds: vec![AddEntry {
                inner_path: "added.txt".to_string(),
                source: AddSource::LocalPath(fixture.tmp.path().join("nowhere.txt")),
            }],
            ..a_delete_and_an_add()
        };
        match meanwhile {
            Meanwhile::Saved => assert!(save(&fixture.zip, &zip_holding(b"2nd"), How::InPlace)),
            Meanwhile::CantTell => {}
            Meanwhile::DriveGone => std::fs::remove_dir_all(fixture.tmp.path()).expect("the drive goes"),
        }

        let result = apply_to(original, &changeset, &NoHooks);

        match meanwhile {
            Meanwhile::Saved => assert!(matches!(result, Err(MutationError::ChangedMeanwhile)), "{result:?}"),
            Meanwhile::CantTell => assert!(matches!(result, Err(MutationError::ReadSource { .. })), "{result:?}"),
            Meanwhile::DriveGone => assert!(matches!(result, Err(MutationError::Io(_))), "{result:?}"),
        }
    }
}

/// Windows renames onto an open file on NTFS alone, so by the swap nothing of the edit
/// may still hold the zip open.
#[cfg(target_os = "linux")]
#[test]
fn nothing_holds_the_zip_open_by_the_time_the_new_one_landed() {
    struct OpenZips<'a> {
        folder: &'a Path,
        at_the_end: std::sync::Mutex<Option<Vec<PathBuf>>>,
    }
    impl MutationHooks for OpenZips<'_> {
        fn on_landed(&self, _rewrite: Option<TailRewrite>) {
            let open = std::fs::read_dir("/proc/self/fd").expect("the open files");
            let open = open.filter_map(|fd| std::fs::read_link(fd.ok()?.path()).ok());
            let ours = open.filter(|path| path.starts_with(self.folder)).collect();
            *self.at_the_end.lock().expect("lock") = Some(ours);
        }
    }
    for changeset in [an_add(), a_delete_and_an_add()] {
        let fixture = Fixture::new();
        let hooks = OpenZips {
            folder: fixture.tmp.path(),
            at_the_end: std::sync::Mutex::new(None),
        };

        apply(&fixture.zip, &changeset, &hooks).expect("the edit lands");

        assert_eq!(hooks.at_the_end.into_inner().expect("lock"), Some(Vec::new()));
    }
}

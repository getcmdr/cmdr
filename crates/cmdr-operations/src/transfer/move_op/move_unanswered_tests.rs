//! A move on a share the OS mounted, whose rename gets no answer: the server did it, or didn't, and
//! the connection went before it could say. Whichever it was, the moved original and what it was to
//! replace are both still there, under names a person can find.

use std::collections::BTreeMap;
use std::fs;

use super::*;
use crate::mounted_dates::played::PlayedMount;
use crate::testing::TestOperations;
use crate::transfer::conflict_responder_test_support::ConflictResponderSink;
use crate::types::{ConflictResolution, KeptAsideReason, WriteOperationConfig};
use crate::unanswered_rename::lost::{LostAnswer, said_here};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::os_error::OsErrorClass;
use cmdr_fs::testing::TestDir;
use cmdr_operation_log::types::OperationId;

struct Share {
    /// `None` for a disk of this computer.
    _mount: Option<PlayedMount>,
    dir: TestDir,
    engine: TestOperations,
    state: Arc<WriteOperationState>,
}

impl Share {
    fn new() -> Self {
        let mut share = Self::a_disk();
        share._mount = Some(PlayedMount::at(&share.dir));
        share
    }

    /// [`Self::new`], for an engine told to go on past an item that fails.
    fn carrying_on() -> Self {
        let mut share = Self::new();
        let state = share
            .engine
            .new_operation_state(std::time::Duration::ZERO)
            .carrying_on();
        share.state = Arc::new(state);
        share
    }

    fn a_disk() -> Self {
        let dir = TestDir::new("move-unanswered");
        let engine = TestOperations::new();
        let state = test_support::make_state(&engine, 0);
        fs::create_dir_all(dir.join("from")).unwrap();
        fs::create_dir_all(dir.join("to")).unwrap();
        Self {
            _mount: None,
            dir,
            engine,
            state,
        }
    }

    /// `path` as a file that says `text`, its folders made.
    fn file(&self, path: &str, text: &str) {
        let path = self.dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// The answer to the rename onto `name` is lost, and `reads_as` comes instead. At the top a move
    /// first asks for a name as if it were free, and a server says at once when it's taken.
    fn loses(&self, name: &str, happened: bool, reads_as: OsErrorClass) {
        let to = self.dir.join(name);
        let mut finds_it_taken = !name.starts_with("to/both") && fs::symlink_metadata(&to).is_ok();
        self.state.scope().lost_answers().set(move |from, asked| {
            let puts_back = from.to_string_lossy().contains(cmdr_fs::staging::STAGING_ASIDE_MARKER);
            if asked != to || puts_back || std::mem::take(&mut finds_it_taken) {
                return None;
            }
            Some(LostAnswer { happened, reads_as })
        });
    }

    /// Moves `from/<name>` into `to`, each clash answered with `answer`.
    fn moves(&self, name: &str, answer: ConflictResolution) -> (WriteOperationError, ConflictResponderSink) {
        let events = ConflictResponderSink::new(&self.state, answer, false);
        let config = WriteOperationConfig {
            conflict_resolution: ConflictResolution::Stop,
            ..Default::default()
        };
        let failed = move_files_with_progress_inner(
            &events,
            &OperationId::from_wire("op-unanswered"),
            &self.state,
            &[self.dir.join("from").join(name)],
            &self.dir.join("to"),
            &config,
        );
        (failed.expect_err("a rename without an answer ends the move"), events)
    }

    /// Every file there is, by what it says.
    fn files(&self) -> BTreeMap<String, String> {
        fn walk(folder: &Path, under: &str, found: &mut BTreeMap<String, String>) {
            for entry in fs::read_dir(folder).unwrap() {
                let entry = entry.unwrap();
                let name = format!("{under}{}", entry.file_name().to_string_lossy());
                match entry.file_type().unwrap().is_dir() {
                    true => walk(&entry.path(), &format!("{name}/"), found),
                    false => {
                        found.insert(fs::read_to_string(entry.path()).unwrap(), name);
                    }
                }
            }
        }
        let mut found = BTreeMap::new();
        walk(&self.dir, "", &mut found);
        found
    }

    fn at(&self, says: &str) -> String {
        let files = self.files();
        files
            .get(says)
            .unwrap_or_else(|| panic!("{says:?} is lost: {files:?}"))
            .clone()
    }

    /// Where the failure says the replaced one is.
    fn told(&self) -> Vec<(String, KeptAsideReason)> {
        let kept = self.state.kept_originals.lock_ignore_poison();
        kept.iter().map(|kept| (kept.kept_at.clone(), kept.reason)).collect()
    }
}

/// The two ways to cross types, at the top and inside a folder that merges: what moves, the name it
/// goes to, and where the two files are named from.
const CROSSINGS: [Crossing; 4] = [
    Crossing {
        picked: "it",
        name: "it",
        moved_under: "",
        old_under: "/inside",
    },
    Crossing {
        picked: "it",
        name: "it",
        moved_under: "/inside",
        old_under: "",
    },
    Crossing {
        picked: "both",
        name: "both/it",
        moved_under: "",
        old_under: "/inside",
    },
    Crossing {
        picked: "both",
        name: "both/it",
        moved_under: "/inside",
        old_under: "",
    },
];

#[derive(Debug, Clone, Copy)]
struct Crossing {
    picked: &'static str,
    name: &'static str,
    moved_under: &'static str,
    old_under: &'static str,
}

impl Crossing {
    fn on_a_share(self) -> Share {
        self.on(Share::new())
    }

    fn on(self, share: Share) -> Share {
        share.file(&format!("from/{}{}", self.name, self.moved_under), "the moved");
        share.file(&format!("to/{}{}", self.name, self.old_under), "the old");
        share
    }

    fn at(self, side: &str) -> String {
        format!("{side}/{}{}", self.name, self.moved_under)
    }
}

/// ❗ The moved original is the only copy, and it can be what's at the name.
#[test]
fn a_file_and_a_folder_both_stay_when_the_replacing_rename_gets_no_answer() {
    for crossing in CROSSINGS {
        for happened in [true, false] {
            let what = format!("{crossing:?}, happened: {happened}");
            let share = crossing.on_a_share();
            share.loses(&format!("to/{}", crossing.name), happened, OsErrorClass::TimedOut);
            let (failed, _) = share.moves(crossing.picked, ConflictResolution::Overwrite);

            assert_eq!(
                share.at("the moved"),
                crossing.at(if happened { "to" } else { "from" }),
                "{what}"
            );
            assert_eq!(
                share.at("the old"),
                format!("to/{} (recovered){}", crossing.name, crossing.old_under),
                "{what}"
            );
            assert!(
                matches!(failed, WriteOperationError::ConnectionInterrupted { .. }),
                "{what}: {failed:?}"
            );
            let [(kept_at, KeptAsideReason::ReplaceUnanswered)] = &share.told()[..] else {
                panic!("{what}: {:?}", share.told());
            };
            assert!(kept_at.ends_with("it (recovered)"), "{what}: {kept_at}");
        }
    }
}

/// A server asked again after a drop finds the original gone and says so, though its first answer
/// would have been yes.
#[test]
fn whats_at_the_name_stays_whatever_the_replacing_rename_answers() {
    for crossing in CROSSINGS {
        for reads_as in [OsErrorClass::NotFound, OsErrorClass::Io, OsErrorClass::NoDevice] {
            let share = crossing.on_a_share();
            share.loses(&format!("to/{}", crossing.name), true, reads_as);
            share.moves(crossing.picked, ConflictResolution::Overwrite);
            assert_eq!(share.at("the moved"), crossing.at("to"), "{crossing:?}, {reads_as:?}");
            assert_eq!(
                share.at("the old"),
                format!("to/{} (recovered){}", crossing.name, crossing.old_under),
                "{crossing:?}, {reads_as:?}"
            );
        }
    }
}

/// A staged file that replaces a folder, its landing unanswered: the folder goes home when nothing has
/// the name, and beside the new file when it landed.
#[test]
fn a_folder_a_staged_file_replaces_is_kept_when_the_landing_gets_no_answer() {
    for happened in [true, false] {
        let share = Share::new();
        share.file("to/it/inside", "the old");
        let name = share.dir.join("to/it");
        let lands_on = name.clone();
        share.state.scope().lost_answers().set(move |from, to| {
            let lands = to == lands_on && from.to_string_lossy().contains(cmdr_fs::staging::STAGING_TEMP_MARKER);
            lands.then_some(LostAnswer {
                happened,
                reads_as: OsErrorClass::TimedOut,
            })
        });
        crate::overwrite::stage_and_land_file(
            &share.state,
            Announced::assumed(&name),
            true,
            crate::overwrite::PostLanding::Apply,
            |temp| {
                fs::write(temp, "the new").unwrap();
                Ok(crate::overwrite::Staged::bytes(7))
            },
        )
        .err()
        .expect("no answer");
        if happened {
            assert_eq!(share.at("the new"), "to/it");
            assert_eq!(share.at("the old"), "to/it (recovered)/inside");
            let told = share.told();
            assert!(
                matches!(&told[..], [(_, KeptAsideReason::ReplaceUnanswered)]),
                "{told:?}"
            );
        } else {
            assert_eq!(
                share.files(),
                BTreeMap::from([("the old".into(), "to/it/inside".into())])
            );
            assert_eq!(share.told(), []);
        }
    }
}

/// A refusal is an answer: the old one goes home, and nothing is told.
#[test]
fn a_refused_replacing_rename_puts_the_old_one_back() {
    for crossing in CROSSINGS {
        for (reads_as, share) in [
            (OsErrorClass::AccessDenied, Share::new()),
            (OsErrorClass::NoSpace, Share::new()),
            (OsErrorClass::Io, Share::a_disk()),
        ] {
            let share = crossing.on(share);
            let before = share.files();
            share.loses(&format!("to/{}", crossing.name), false, reads_as);
            share.moves(crossing.picked, ConflictResolution::Overwrite);
            assert_eq!(share.files(), before, "{crossing:?}, {reads_as:?}");
            assert_eq!(share.told(), [], "{crossing:?}, {reads_as:?}");
            assert!(!share.state.endings.has_unaccounted(), "{crossing:?}, {reads_as:?}");
        }
    }
}

/// With the server still gone nothing can be renamed: the old one waits where it was set aside, the
/// person reads where, and its record is there for the sweep.
#[test]
fn an_old_one_that_cant_be_renamed_either_is_named_where_it_waits() {
    for crossing in CROSSINGS {
        let share = crossing.on_a_share();
        let aside = cmdr_fs::staging::STAGING_ASIDE_MARKER;
        share.state.scope().lost_answers().set(move |_, to| {
            let sets_aside = to.to_string_lossy().contains(aside);
            let replaces = to.ends_with("to/it") || to.ends_with("to/both/it");
            (!sets_aside)
                .then_some(())
                .filter(|()| to.file_name().is_some_and(|name| name != "both"))?;
            Some(LostAnswer {
                happened: replaces,
                reads_as: OsErrorClass::NotConnected,
            })
        });
        share.moves(crossing.picked, ConflictResolution::Overwrite);
        assert_eq!(share.at("the moved"), crossing.at("to"), "{crossing:?}");
        assert!(share.at("the old").contains(aside), "{crossing:?}");
        let [(kept_at, KeptAsideReason::ReplaceInterrupted)] = &share.told()[..] else {
            panic!("{crossing:?}: {:?}", share.told());
        };
        assert!(kept_at.contains(aside), "{crossing:?}: {kept_at}");
        assert_eq!(share.engine.stores().ledger().live_paths().len(), 1, "{crossing:?}");
    }
}

/// The step before: whether the old one was set aside can't be told, so its record stays and the
/// person reads where it may be.
#[test]
fn an_old_one_set_aside_without_an_answer_keeps_its_record() {
    for crossing in CROSSINGS {
        let share = crossing.on_a_share();
        let aside = cmdr_fs::staging::STAGING_ASIDE_MARKER;
        share.state.scope().lost_answers().set(move |_, to| {
            let sets_aside = to.to_string_lossy().contains(aside);
            sets_aside.then_some(LostAnswer {
                happened: true,
                reads_as: OsErrorClass::TimedOut,
            })
        });
        share.moves(crossing.picked, ConflictResolution::Overwrite);
        assert_eq!(share.at("the moved"), crossing.at("from"), "{crossing:?}");
        assert!(share.at("the old").contains(aside), "{crossing:?}");
        assert_eq!(share.engine.stores().ledger().live_paths().len(), 1, "{crossing:?}");
        assert!(
            matches!(&share.told()[..], [(at, KeptAsideReason::ReplaceInterrupted)] if at.contains(aside)),
            "{crossing:?}: {:?}",
            share.told()
        );
    }
}

/// ❗ What a move finds at a name it just renamed onto is its own item: no clash, so nobody is asked
/// about it, and it's never reported as skipped.
#[test]
fn an_item_that_took_a_free_name_unanswered_is_no_clash() {
    let answers = [
        ConflictResolution::Skip,
        ConflictResolution::Overwrite,
        ConflictResolution::Rename,
    ];
    // The second is a server asked again after a drop, the third an NFS mount that gave up.
    let read_as = [OsErrorClass::TimedOut, OsErrorClass::NotFound, OsErrorClass::Io];
    for (answer, reads_as) in answers
        .into_iter()
        .flat_map(|answer| read_as.map(|class| (answer, class)))
    {
        for moved in ["it", "it/inside"] {
            let share = Share::new();
            share.file(&format!("from/{moved}"), "the moved");
            share.loses("to/it", true, reads_as);
            let (failed, events) = share.moves("it", answer);
            assert_eq!(share.at("the moved"), format!("to/{moved}"), "{answer:?}, {reads_as:?}");
            assert_eq!(
                matches!(failed, WriteOperationError::ConnectionInterrupted { .. }),
                reads_as == OsErrorClass::TimedOut,
                "{failed:?}"
            );
            assert!(events.inner.conflicts.lock_ignore_poison().is_empty(), "{answer:?}");
            assert!(
                share.state.endings.has_unaccounted(),
                "its history can't say that nothing changed"
            );
            assert!(
                events.inner.source_items_done.lock_ignore_poison().is_empty(),
                "{answer:?}"
            );
        }
    }
}

/// ❗ A move that carries on past failures doesn't take it for one: it stops, and names the one item
/// nobody can tell about, at both its places. "Not found" is the dangerous answer, since a file that
/// left by itself is one it goes on without.
#[test]
fn a_move_that_carries_on_stops_at_a_rename_in_doubt_and_names_the_item() {
    // (what's picked, the item in doubt, the moved file, one that's there already, if any)
    let cells = [
        ("it", "it", "it", None),
        ("it", "it", "it/inside", None),
        ("it", "it", "it", Some("it/inside")),
        ("it", "it", "it/inside", Some("it")),
        ("both", "both/it", "both/it", Some("both/other")),
        ("both", "both/it", "both/it", Some("both/it/inside")),
        ("both", "both/it", "both/it/inside", Some("both/it")),
    ];
    let read_as = said_here([
        OsErrorClass::TimedOut,
        OsErrorClass::NotFound,
        OsErrorClass::Io,
        OsErrorClass::Stale,
    ]);
    for (picked, item, moved, there) in cells {
        for (reads_as, happened) in read_as.iter().flat_map(|&class| [(class, true), (class, false)]) {
            // With nothing at the name, "not found" says that it didn't happen.
            if reads_as == OsErrorClass::NotFound && !happened {
                continue;
            }
            let what = format!("{moved} over {there:?}, {reads_as:?}, happened: {happened}");
            let share = Share::carrying_on();
            share.file(&format!("from/{moved}"), "the moved");
            if let Some(there) = there {
                share.file(&format!("to/{there}"), "the old");
            }
            share.loses(&format!("to/{item}"), happened, reads_as);
            share.moves(picked, ConflictResolution::Overwrite);

            let side = if happened { "to" } else { "from" };
            assert_eq!(share.at("the moved"), format!("{side}/{moved}"), "❗ {what}");
            if there.is_some() {
                share.at("the old");
            }
            let list = share.state.carry_on.not_transferred();
            let list = list.unwrap_or_else(|| panic!("{what}: a list"));
            assert_eq!(
                (list.files, list.items.len()),
                (0, 0),
                "it didn't fail, {what}: {list:?}"
            );
            let [unsure] = &list.not_sure[..] else {
                panic!("{what}: {list:?}");
            };
            let text = |path: String| crate::wire_paths::engine_text(&share.dir.join(path));
            assert_eq!(unsure.path, text(format!("from/{item}")), "{what}");
            assert_eq!(unsure.place, text(format!("to/{item}")), "{what}");
            assert_eq!(unsure.is_folder, moved != item, "{what}");
        }
    }
}

/// "Keep both", a file over a file, and a child of a folder that merges are one rename each, with
/// nothing to clear up after it.
#[test]
fn every_other_unanswered_rename_leaves_the_moved_one_at_one_of_its_two_names() {
    // (what's picked, the moved file, one that's there already, where the moved one goes, the answer)
    let cells = [
        ("it", "it", "it", "it (1)", ConflictResolution::Rename),
        ("it", "it", "it", "it", ConflictResolution::Overwrite),
        ("both", "both/it", "both/other", "both/it", ConflictResolution::Skip),
        ("both", "both/it", "both/it", "both/it (1)", ConflictResolution::Rename),
        ("both", "both/it", "both/it", "both/it", ConflictResolution::Overwrite),
    ];
    for (picked, moved, there, lands, answer) in cells {
        for happened in [true, false] {
            let what = format!("{moved} to {lands}, {answer:?}, happened: {happened}");
            let share = Share::new();
            share.file(&format!("from/{moved}"), "the moved");
            share.file(&format!("to/{there}"), "the old");
            share.loses(&format!("to/{lands}"), happened, OsErrorClass::TimedOut);
            share.moves(picked, answer);
            let expected = if happened {
                format!("to/{lands}")
            } else {
                format!("from/{moved}")
            };
            assert_eq!(share.at("the moved"), expected, "{what}");
            // The person said to replace it.
            if !(happened && lands == there) {
                assert_eq!(share.at("the old"), format!("to/{there}"), "{what}");
            }
        }
    }
}

/// A rename back home that gets no answer leaves the item at one of its two names, and says that it
/// isn't known to be home.
#[test]
fn an_unanswered_rename_home_loses_nothing() {
    for happened in [true, false] {
        let share = Share::new();
        share.file("to/it", "the moved");
        let (home, landed) = (share.dir.join("from/it"), share.dir.join("to/it"));
        let mut moved = MoveTransaction::new();
        let stat = fs::symlink_metadata(&landed).ok();
        moved.record(home, WrittenFile::local_stat(landed, stat.as_ref()));
        let code = OsErrorClass::TimedOut.host_code().expect("a code");
        let tally = moved.rollback_through(&test_support::winding_down(), |_| {}, &|call| {
            if happened {
                rename_back(call)?;
            }
            Err(std::io::Error::from_raw_os_error(code))
        });
        assert_eq!(share.at("the moved"), if happened { "from/it" } else { "to/it" });
        assert_ne!(tally.outcome(), crate::types::CancelRollbackOutcome::RolledBack);
    }
}

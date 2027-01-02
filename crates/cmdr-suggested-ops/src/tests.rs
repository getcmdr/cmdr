//! Selector resolution, and the group it freezes into. That an approval never resolves again is
//! `crates/cmdr-agent/src/suggestion_answers/tests.rs`'s.

use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::{VolumeId, root_volume_id};
use cmdr_operation_log::types::Initiator;
use rusqlite::Connection;

use super::selector::mount_root_to_join;
use super::testing::{FakeIndex, downloads_dmgs, migrated_conn};
use super::*;
use cmdr_fs::location::Location;
use cmdr_main_db::proposals::{GroupIntent, NewSweep, get_group};

/// The index snapshot rides onto the op rows, so the executor can tell at apply time whether
/// the file is still the one the user reviewed.
#[test]
fn resolved_ops_carry_the_creation_snapshot() {
    let index = FakeIndex::holding(&["/Users/someone/Downloads/one.dmg"]);
    let ops = resolve_selector_ops(&index, &downloads_dmgs(), &[])
        .expect("resolve")
        .ops;

    let snapshot = ops[0].snapshot.expect("a resolved op carries what the index knew");
    assert_eq!(snapshot.size, Some(1_234));
    assert_eq!(snapshot.mtime, Some(1_700_000_000));
    assert_eq!(snapshot.inode, Some(42));
}

/// A stored selector picks files to delete, so its plain text stays one piece of one name while ⌘F
/// reads words (#2674).
#[test]
fn a_selectors_plain_text_is_never_words() {
    let selector = OpSelector {
        name_glob: Some("old setup".to_string()),
        modified_before: None,
        ..downloads_dmgs()
    };
    let compiled = selector.compile().expect("compile");
    let matches = |name| selector.matches(&compiled, name, Some(1), Some(1));
    assert!(matches("My old setup.dmg"));
    assert!(!matches("setup old.dmg"));
    assert!(!matches("old.dmg"));
}

/// The pattern survives on the group as display text, and the selector itself as JSON: the
/// dialog leads with the pattern and expands to the resolved list.
#[test]
fn the_group_carries_the_pattern_as_text_and_the_selector_as_json() {
    let conn = migrated_conn();
    let index = FakeIndex::holding(&["/Users/someone/Downloads/one.dmg"]);
    let selector = downloads_dmgs();
    let ops = resolve_selector_ops(&index, &selector, &[]).expect("resolve").ops;
    let group = selector_group(&selector, GroupIntent::Trash { sources: ops }, None, Initiator::Agent).expect("group");

    let proposed = propose(&conn, &NewSweep::default(), &[group], 100).expect("propose");
    let stored = get_group(&conn, proposed.group_ids[0]).expect("read").expect("exists");

    assert_eq!(stored.display_name, "/Users/someone/Downloads/*.dmg");
    let round_tripped: OpSelector =
        serde_json::from_str(&stored.selector.expect("the selector is stored")).expect("valid JSON");
    assert_eq!(
        round_tripped, selector,
        "the selector round-trips for the dialog to render"
    );
}

/// A volume with no live index refuses, rather than resolving to an empty list. "I can't see
/// that drive" and "nothing matched" are different answers, and only one of them is honest.
#[test]
fn an_unindexed_volume_refuses_rather_than_resolving_to_nothing() {
    let index = FakeIndex::refusing(SelectorRefusal::NotIndexed {
        volume_id: test_volume_id("smb-nas"),
    });

    let refusal = resolve_selector_ops(&index, &downloads_dmgs(), &[]).expect_err("must refuse");
    assert!(matches!(refusal, SelectorRefusal::NotIndexed { .. }), "{refusal:?}");
}

/// A selector with no glob names its whole root, and says so without inventing prose.
#[test]
fn a_selector_without_a_glob_reads_as_its_root() {
    let selector = OpSelector {
        name_glob: None,
        ..downloads_dmgs()
    };
    assert_eq!(selector.pattern_text(), "/Users/someone/Downloads/");
}

// ── The production resolver, against a real index DB ─────────────────────────────

/// One entry in a synthetic index: a file under `dir`, with what the index knows about it.
struct IndexRow {
    dir: &'static str,
    name: &'static str,
    is_symlink: bool,
    size: Option<u64>,
    mtime: Option<u64>,
}

/// An ordinary indexed file.
fn row(dir: &'static str, name: &'static str, size: u64, mtime: u64) -> IndexRow {
    IndexRow {
        dir,
        name,
        is_symlink: false,
        size: Some(size),
        mtime: Some(mtime),
    }
}

/// A symlink, which resolution must skip.
fn symlink_row(dir: &'static str, name: &'static str) -> IndexRow {
    IndexRow {
        is_symlink: true,
        ..row(dir, name, 1, 1)
    }
}

/// Build a tiny root index at `path`, creating each row's parent chain on the way.
fn build_index(path: &std::path::Path, rows: &[IndexRow]) {
    use cmdr_index::store::{IndexStore, ROOT_ID};
    use std::collections::HashMap;

    let store = IndexStore::open(path).expect("open index");
    let conn = store.read_conn();
    let mut dir_ids: HashMap<String, i64> = HashMap::new();
    let mut next_id = ROOT_ID + 1;

    fn ensure_dir(conn: &Connection, dir: &str, dir_ids: &mut HashMap<String, i64>, next_id: &mut i64) -> i64 {
        use cmdr_index::store::{IndexStore, ROOT_ID};
        if dir.is_empty() || dir == "/" {
            return ROOT_ID;
        }
        if let Some(&id) = dir_ids.get(dir) {
            return id;
        }
        use cmdr_fs::app_path::PathArithmetic;
        // An index row's folder, as the index keys an app path.
        let at = cmdr_fs::app_path::app_text::read_on_volume(dir).expect("an index row is an app path");
        let parent = at.parent().map(|p| p.wire().into_owned()).unwrap_or_default();
        let parent_id = ensure_dir(conn, &parent, dir_ids, next_id);
        let name = at.file_name().map(|name| name.wire().into_owned()).unwrap_or_default();
        let id = *next_id;
        *next_id += 1;
        IndexStore::insert_entry_v2_with_id(conn, id, parent_id, &name, true, false, None, None, None, None, &[])
            .expect("insert dir");
        dir_ids.insert(dir.to_string(), id);
        id
    }

    for entry in rows {
        let parent_id = ensure_dir(conn, entry.dir, &mut dir_ids, &mut next_id);
        let id = next_id;
        next_id += 1;
        IndexStore::insert_entry_v2_with_id(
            conn,
            id,
            parent_id,
            entry.name,
            false,
            entry.is_symlink,
            entry.size,
            entry.size,
            entry.mtime,
            None,
            &[],
        )
        .expect("insert entry");
    }
}

/// Where the boot disk's index row `index_path` (`/Users/…` on every OS) sits, as the agent
/// names it: under the disk's own root, `C:/` on Windows.
fn on_boot_disk(index_path: &str) -> String {
    let root = cmdr_fs::mount_layout::boot_volume_root();
    format!("{root}{}", index_path.trim_start_matches('/'))
}

/// The resolver over this process's index, with the boot disk's root as the app answers it.
fn drive_index() -> DriveIndex<'static> {
    static INDEX: std::sync::OnceLock<cmdr_index::Index> = std::sync::OnceLock::new();
    DriveIndex {
        index: INDEX.get_or_init(|| {
            cmdr_index::Index::builder()
                .build()
                .expect("the one index of this process")
        }),
        mount_root: |volume_id| {
            assert_eq!(
                volume_id.as_str(),
                cmdr_index::ROOT_VOLUME_ID,
                "only the boot disk is indexed here"
            );
            Some(cmdr_fs::mount_layout::boot_volume_root()).filter(|root| root != "/")
        },
    }
}

/// The production resolver reads the real drive index: it descends the whole subtree, keeps
/// only what the predicates accept, carries each hit's size and date, and stops at the root
/// the selector named.
#[test]
fn the_drive_index_resolves_a_selector_over_a_real_index() {
    let _pool_guard = cmdr_index::test_read_pool_lock();
    let dir = tempfile::tempdir().expect("temp dir");
    let index_path = dir.path().join("index-root.db");
    build_index(
        &index_path,
        &[
            // Two matches, one of them a directory level down: a selector covers the subtree.
            row("/Users/someone/Downloads", "one.dmg", 5_000, 1_000),
            row("/Users/someone/Downloads/older", "two.dmg", 9_000, 500),
            // Wrong extension, too new, a symlink, and outside the root: none may match.
            row("/Users/someone/Downloads", "notes.txt", 12, 900),
            row("/Users/someone/Downloads", "fresh.dmg", 7_000, 9_999),
            symlink_row("/Users/someone/Downloads", "link.dmg"),
            row("/Users/someone/Documents", "elsewhere.dmg", 4_000, 100),
        ],
    );
    cmdr_index::test_install_root_read_pool(index_path).expect("install the read pool");

    let resolved = drive_index().resolve(&OpSelector {
        root: Location {
            volume_id: root_volume_id(),
            path: on_boot_disk("/Users/someone/Downloads"),
        },
        name_glob: Some("*.dmg".to_string()),
        min_size: None,
        max_size: None,
        modified_before: Some(5_000),
        modified_after: None,
    });
    cmdr_index::test_uninstall_root_read_pool();

    let found = resolved.expect("the root is indexed");
    assert_eq!(
        found.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
        [
            on_boot_disk("/Users/someone/Downloads/older/two.dmg"),
            on_boot_disk("/Users/someone/Downloads/one.dmg")
        ],
        "the subtree is covered, and nothing outside the root, too new, misnamed, or symlinked is"
    );
    assert_eq!(found[1].size, Some(5_000), "the index's own facts ride along");
    assert_eq!(found[1].modified_at, Some(1_000));
}

/// A selector can end in a delete, so a root off this disk, or spelled any way but the app's
/// one way, never answers with this disk's files. The path door (`crates/cmdr-tools/src/agent_path.rs`) turns
/// `c:\\Users` into `C:/Users` before a selector is made; past it, only that spelling counts.
/// The `C:` rows bite on Windows, where the index starts at that drive.
#[test]
fn a_root_off_the_disk_or_misspelled_never_answers_with_the_disks_files() {
    let _pool_guard = cmdr_index::test_read_pool_lock();
    let dir = tempfile::tempdir().expect("temp dir");
    let index_path = dir.path().join("index-root.db");
    build_index(&index_path, &[row("/Users/someone/Downloads", "one.dmg", 1, 1)]);
    cmdr_index::test_install_root_read_pool(index_path).expect("install the read pool");

    let resolve = |path: &str| {
        drive_index().resolve(&OpSelector {
            root: Location {
                volume_id: root_volume_id(),
                path: path.to_string(),
            },
            ..downloads_dmgs()
        })
    };
    let mut wrong = vec![
        "D:/Users/someone/Downloads",
        "CC:/Users/someone/Downloads",
        "//testnas/Users/someone/Downloads",
        "//testnas/c$/Users/someone/Downloads",
        "//?/C:/Users/someone/Downloads",
        "c:/Users/someone/Downloads",
        "C:\\Users\\someone\\Downloads",
        "C:/Users\\someone/Downloads",
        "C:Users/someone/Downloads",
        "C:/Users/someone/Documents/../Downloads",
    ];
    if cmdr_fs::app_path::PathFlavor::HOST == cmdr_fs::app_path::PathFlavor::Windows {
        // Whichever drive the process sits on, so no file of `C:`'s.
        wrong.push("/Users/someone/Downloads");
    }
    let answers: Vec<_> = wrong.iter().map(|path| (path, resolve(path))).collect();
    let right = resolve(&on_boot_disk("/Users/someone/Downloads"));
    cmdr_index::test_uninstall_root_read_pool();

    assert_eq!(
        right.expect("the root is indexed").len(),
        1,
        "test setup: the file matches"
    );
    for (path, answer) in answers {
        assert!(answer.is_err(), "{path}: {answer:?}");
    }
}

/// A drive that went away while its selector resolved has no root to join its matches onto.
/// Without one, `/Downloads/a.dmg` on that drive would name the boot disk's file.
#[test]
fn a_volume_with_no_root_refuses_rather_than_naming_the_boot_disks_files() {
    let on = |volume_id: &VolumeId| OpSelector {
        root: Location {
            volume_id: volume_id.clone(),
            path: "/Volumes/backup/Downloads".to_string(),
        },
        ..downloads_dmgs()
    };
    assert_eq!(
        mount_root_to_join(&on(&test_volume_id("drive-backup")), None),
        Err(SelectorRefusal::NotOnVolume {
            volume_id: test_volume_id("drive-backup"),
            path: "/Volumes/backup/Downloads".to_string(),
        })
    );
    let mounted = Some("/Volumes/backup".to_string());
    assert_eq!(
        mount_root_to_join(&on(&test_volume_id("drive-backup")), mounted.clone()),
        Ok(mounted)
    );
    assert_eq!(
        mount_root_to_join(&on(&root_volume_id()), None),
        Ok(None),
        "the boot disk's rows are whole paths where it's rooted at `/`"
    );
}

/// A root the index has never heard of refuses with `RootNotFound`, which is a different
/// answer from "nothing in there matched" and reaches the user as one.
#[test]
fn a_root_the_index_doesnt_hold_refuses_rather_than_matching_nothing() {
    let _pool_guard = cmdr_index::test_read_pool_lock();
    let dir = tempfile::tempdir().expect("temp dir");
    let index_path = dir.path().join("index-root.db");
    build_index(&index_path, &[row("/Users/someone/Downloads", "one.dmg", 1, 1)]);
    cmdr_index::test_install_root_read_pool(index_path).expect("install the read pool");

    let resolved = drive_index().resolve(&OpSelector {
        root: Location {
            volume_id: root_volume_id(),
            path: on_boot_disk("/Users/someone/Downloadz"),
        },
        ..downloads_dmgs()
    });
    cmdr_index::test_uninstall_root_read_pool();

    assert!(
        matches!(resolved, Err(SelectorRefusal::RootNotFound { .. })),
        "{resolved:?}"
    );
}

// ── The host ─────────────────────────────────────────────────────────────────

/// Keeps every error line, by target.
struct KeepingLogger(std::sync::Mutex<Vec<String>>);

impl log::Log for KeepingLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() == log::Level::Error
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            let line = format!("{}: {}", record.target(), record.args());
            self.0.lock().expect("an unpoisoned test log").push(line);
        }
    }

    fn flush(&self) {}
}

static LOGGED: KeepingLogger = KeepingLogger(std::sync::Mutex::new(Vec::new()));

/// A launch that forgot `connect` loses the count and the badge, so it says so. No cell here connects.
#[test]
fn a_proposal_with_no_host_connected_is_logged_as_an_error() {
    log::set_logger(&LOGGED).expect("no other logger in this test binary");
    log::set_max_level(log::LevelFilter::Error);

    announce(&migrated_conn(), SuggestionChange::Proposed, None);

    let logged = LOGGED.0.lock().expect("an unpoisoned test log");
    assert!(
        logged
            .iter()
            .any(|line| line.starts_with("agent::suggested_ops: nothing connected")),
        "logged: {logged:?}"
    );
}

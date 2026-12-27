//! The desktop source: `realpath` on scope paths, and the index database answering
//! the seam's questions.

use std::sync::atomic::AtomicBool;

use cmdr_index::ReadPool;
use cmdr_index::store::{IndexStore, ROOT_ID};

use super::*;
use crate::search::engine::ResolvedScope;
use crate::search::index::load_search_index;
use crate::search::index_source::PathNamespace;
use crate::search::seam::resolve_scope;
#[cfg(unix)]
use crate::test_support::TestDir;

// ── canonicalize_scope_path ─────────────────────────────────────

/// A scope path the PANE reports can be tilde-form: a tab sitting in the home
/// folder stores `~`, and since the default scope became "the current folder"
/// that string is what a search's include path is. Unexpanded it resolves to a
/// literal `~` — nothing in the index, and `/~` to a walk — so an ordinary
/// search from the home folder reported "the index doesn't cover this folder"
/// and then walked nothing at all.
#[test]
fn canonicalize_scope_path_expands_the_home_tilde() {
    // The home the expansion itself reads: Windows sets no `HOME`.
    let home = crate::search::host_home_dir().expect("this machine has a home folder");
    for namespace in [PathNamespace::Os, PathNamespace::Backend] {
        assert_eq!(
            canonicalize_scope_path("~", namespace),
            canonicalize_scope_path(&home, namespace)
        );
        assert_eq!(
            canonicalize_scope_path("~/Documents", namespace),
            canonicalize_scope_path(&format!("{home}/Documents"), namespace)
        );
        // A tilde INSIDE a path is an ordinary character, and a file may be named it.
        assert_eq!(canonicalize_scope_path("/tmp/~notme", namespace), "/tmp/~notme");
    }
}

/// Regression: a backend volume's scope path never goes through `realpath`. The
/// OS mount at the same mount point spells names its own way (macOS smbfs: NFD),
/// and a canonicalized `Testföretag AB` reached the NAS as
/// `Testfo\u{308}retag AB`, which it didn't have. A symlink stands in for the
/// rename here: anything `realpath` would change, a backend path must keep.
#[cfg(unix)]
#[test]
fn a_backend_scope_path_keeps_the_backends_spelling() {
    let base = TestDir::new("scope-backend");
    let real = base.join("real");
    std::fs::create_dir_all(real.join("Testföretag AB")).expect("create real dir");
    let link = base.join("link");
    std::os::unix::fs::symlink(&real, &link).expect("create symlink");

    let scope = link.join("Testföretag AB").to_string_lossy().into_owned();
    assert_eq!(canonicalize_scope_path(&scope, PathNamespace::Backend), scope);
    assert_ne!(
        canonicalize_scope_path(&scope, PathNamespace::Os),
        scope,
        "the OS namespace still resolves the link, so the stand-in rename is real"
    );
}

#[cfg(unix)]
#[test]
fn canonicalize_scope_path_resolves_symlinks() {
    use std::os::unix::fs::symlink;

    // A real dir with a child, plus a symlink pointing at the real dir — the
    // /tmp → /private/tmp shape the index stores canonically but scopes report
    // symlinked.
    let base = TestDir::new("scope-canon");
    let real = base.join("real");
    std::fs::create_dir_all(real.join("child")).expect("create real dir");
    let link = base.join("link");
    symlink(&real, &link).expect("create symlink");

    // A path THROUGH the symlink canonicalizes to the real path (both fully
    // symlink-resolved), so a scope typed against the symlink now matches the
    // index's stored real path.
    let through_link = link.join("child").to_string_lossy().into_owned();
    let want = std::fs::canonicalize(real.join("child"))
        .expect("canonicalize real")
        .to_string_lossy()
        .into_owned();
    assert_eq!(canonicalize_scope_path(&through_link, PathNamespace::Os), want);

    // A non-existent path keeps the literal (best-effort: the offline-index case).
    let missing = link.join("nope").to_string_lossy().into_owned();
    assert_eq!(canonicalize_scope_path(&missing, PathNamespace::Os), missing);
}

// ── A mount-rooted volume's scope, through the database ──────────────
//
// Regression tests for the two live-QA failures: a volume-root scope
// (`/Volumes/testshare`) must search the WHOLE volume, and a path that isn't in the
// index must be reported as unresolved rather than silently returning nothing.

const TEST_MOUNT: &str = "/Volumes/cmdr-test-nas";

/// A mount-rooted index (SMB shape: `ROOT_ID` is the mount root) with a single
/// `/photos` folder, loaded. The mount root is a path that can't exist, so
/// `canonicalize_scope_path` keeps the literal deterministically.
fn mount_rooted_volume() -> (tempfile::TempDir, LoadedVolume) {
    mount_rooted_volume_at(TEST_MOUNT)
}

/// The boot volume's shape: `ROOT_ID` is the boot volume root, so the arena's
/// `/photos` sits at `C:/photos` on Windows and at `/photos` elsewhere, with the
/// mount root the loader gives `root`.
fn boot_volume() -> (tempfile::TempDir, LoadedVolume) {
    volume_with_photos(crate::search::volumes::boot_mount_root().as_deref())
}

fn mount_rooted_volume_at(mount: &str) -> (tempfile::TempDir, LoadedVolume) {
    volume_with_photos(Some(mount))
}

fn volume_with_photos(mount: Option<&str>) -> (tempfile::TempDir, LoadedVolume) {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("index-smb-test.db");
    let _store = IndexStore::open(&db_path).expect("open store");
    let conn = IndexStore::open_write_connection(&db_path).expect("write conn");
    IndexStore::insert_entry_v2(&conn, ROOT_ID, "photos", true, false, None, None, None, None).unwrap();
    let pool = ReadPool::new(db_path).expect("read pool");
    let index = load_search_index(&pool, &AtomicBool::new(false)).expect("load the arena");
    (dir, LoadedVolume::for_test(index, pool, mount.map(str::to_string)))
}

fn photos_id(loaded: &LoadedVolume) -> i64 {
    (0..loaded.index.len())
        .find(|&i| loaded.index.name(i) == "photos")
        .map(|i| loaded.index.id(i))
        .expect("photos is in the arena")
}

/// Regression (#1430): on Windows the boot volume's index is rooted at `C:/` and its
/// rows read `/photos`, while a pane's scope reads `C:/photos`. Looked up unstripped,
/// every folder-scoped search there found nothing. Runs on every host: elsewhere the
/// boot root is `/` and the scope passes through.
#[test]
fn a_boot_volume_scope_loses_the_boot_root() {
    let (_dir, loaded) = boot_volume();
    let scope = format!("{}photos", cmdr_fs::mount_layout::boot_volume_root());

    let r = resolved(&loaded, &[&scope]);
    assert_eq!(r.scope, ResolvedScope::Ids(vec![photos_id(&loaded)]), "scope {scope}");
    assert!(r.unresolved.is_empty());

    let whole = resolved(&loaded, &[&cmdr_fs::mount_layout::boot_volume_root()]);
    assert_eq!(whole.scope, ResolvedScope::Whole, "the boot root is the whole volume");
}

/// Regression (#1452): the boot volume's rows carry its root, so a whole-drive search
/// on Windows lists `C:/photos`, the path a pane and the live walk spell, ❌ not the
/// index's `/photos`. Elsewhere the root is `/` and the rows are the index's paths.
#[test]
fn a_boot_volume_row_carries_the_boot_root() {
    let (_dir, loaded) = boot_volume();
    let weights = crate::search::ranking::ImportanceWeights::empty();
    let ctx = crate::search::context::SearchContext::for_test(&weights);
    let query = SearchQuery {
        name_pattern: Some("photos".to_string()),
        pattern_type: crate::search::PatternType::Glob,
        min_size: None,
        max_size: None,
        modified_after: None,
        modified_before: None,
        is_directory: None,
        include_paths: None,
        exclude_dir_names: None,
        include_path_ids: None,
        tags: Vec::new(),
        count_only: false,
        skip_index: false,
        limit: 30,
        case_sensitive: Some(false),
        exclude_system_dirs: Some(false),
        sort_by: None,
    };
    let half = crate::search::seam::search_covered(&IndexSource(&loaded), &IndexSource(&loaded), &query, &[], &ctx)
        .expect("the search answers");
    let root = cmdr_fs::mount_layout::boot_volume_root();
    assert_eq!(half.entries[0].path, format!("{root}photos"));

    // So a volume-relative `/photos` is no scope there: nothing lists it that way.
    #[cfg(windows)]
    assert_eq!(resolved(&loaded, &["/photos"]).unresolved, ["/photos"]);
}

#[test]
fn the_boot_volume_is_mount_rooted_only_where_its_root_is_a_drive() {
    let root = cmdr_fs::mount_layout::boot_volume_root();
    let want = (root != "/").then_some(root);
    assert_eq!(crate::search::volumes::boot_mount_root(), want);
    #[cfg(windows)]
    assert!(want.is_some_and(|root| root.ends_with(":/")));
}

fn resolved(loaded: &LoadedVolume, paths: &[&str]) -> crate::search::seam::ScopeResolution {
    resolved_in(loaded, paths, PathNamespace::Backend)
}

fn resolved_in(
    loaded: &LoadedVolume,
    paths: &[&str],
    namespace: PathNamespace,
) -> crate::search::seam::ScopeResolution {
    let paths: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
    resolve_scope(&IndexSource(loaded), &scope_pairs(&paths, None, namespace)).expect("the scope resolves")
}

/// Regression: a backend volume's scope resolves against its index under the
/// backend's own spelling, even where the OS mount at that path spells it
/// differently. Here the mount point is reached through a symlink, so `realpath`
/// would move the scope out from under the mount root, the way smbfs's NFD moved
/// `Testföretag AB` out from under the index's NFC row.
#[cfg(unix)]
#[test]
fn a_backend_scope_resolves_under_the_backends_spelling() {
    let base = TestDir::new("scope-backend-mount");
    std::fs::create_dir_all(base.join("real").join("photos")).expect("create real dir");
    let mount = base.join("mount");
    std::os::unix::fs::symlink(base.join("real"), &mount).expect("create symlink");
    let mount = mount.to_string_lossy().into_owned();
    let (_dir, loaded) = mount_rooted_volume_at(&mount);
    let scope = format!("{mount}/photos");

    let r = resolved_in(&loaded, &[&scope], PathNamespace::Backend);
    assert!(matches!(r.scope, ResolvedScope::Ids(ref ids) if ids.len() == 1));
    assert!(r.unresolved.is_empty());

    let through_the_os = resolved_in(&loaded, &[&scope], PathNamespace::Os);
    assert_eq!(
        through_the_os.unresolved,
        vec![scope],
        "the OS namespace renames the path, which is the failure the backend namespace avoids"
    );
}

#[test]
fn scope_at_volume_root_searches_whole_volume() {
    let (_dir, loaded) = mount_rooted_volume();
    // The mount root itself strips to "/" ⇒ the whole volume, not "nothing" (the live
    // bug).
    let r = resolved(&loaded, &[TEST_MOUNT]);
    assert_eq!(r.scope, ResolvedScope::Whole);
    assert!(r.unresolved.is_empty());
}

#[test]
fn scope_subpath_resolves_to_its_index_id() {
    let (_dir, loaded) = mount_rooted_volume();
    // `/Volumes/cmdr-test-nas/photos` → strip mount → `/photos` → resolves.
    let r = resolved(&loaded, &[&format!("{TEST_MOUNT}/photos")]);
    let photos = (0..loaded.index.len())
        .find(|&i| loaded.index.name(i) == "photos")
        .map(|i| loaded.index.id(i));
    assert_eq!(
        r.scope,
        ResolvedScope::Ids(vec![photos.expect("photos is in the arena")])
    );
    assert!(r.unresolved.is_empty());
}

#[test]
fn scope_path_not_in_index_is_reported_unresolved() {
    let (_dir, loaded) = mount_rooted_volume();
    let scope = format!("{TEST_MOUNT}/does-not-exist");
    let r = resolved(&loaded, &[&scope]);
    // Nothing resolved ⇒ match nothing AND surface the path honestly.
    assert_eq!(r.scope, ResolvedScope::Nothing);
    assert_eq!(r.unresolved, vec![scope]);
}

#[test]
fn scope_outside_mount_root_is_unresolved() {
    let (_dir, loaded) = mount_rooted_volume();
    // A path not under the volume's mount root can't map into its index.
    let r = resolved(&loaded, &["/Volumes/other/x"]);
    assert_eq!(r.scope, ResolvedScope::Nothing);
    assert_eq!(r.unresolved, vec!["/Volumes/other/x".to_string()]);
}

#[test]
fn the_index_reports_folder_sizes_by_id_and_in_a_range() {
    let (_dir, loaded) = mount_rooted_volume();
    let photos = (0..loaded.index.len())
        .find(|&i| loaded.index.name(i) == "photos")
        .map(|i| loaded.index.id(i))
        .expect("photos is in the arena");
    let source = IndexSource(&loaded);
    // No `dir_stats` row yet: unknown, ❌ not zero, and outside any range.
    assert_eq!(source.of(&[photos]).expect("the sizes read"), vec![None]);
    assert!(source.in_range(Some(1), None).expect("the range reads").is_empty());
}

#[test]
fn the_index_answers_by_tag_and_hands_a_row_its_tags() {
    let dir = tempfile::tempdir().expect("a data dir");
    let db_path = dir.path().join("index-tags.db");
    let _store = IndexStore::open(&db_path).expect("open store");
    let conn = IndexStore::open_write_connection(&db_path).expect("write conn");
    let tag = |name: &str| TagRef {
        name: name.to_string(),
        color: 0,
    };
    let add = |name: &str, tags: &[TagRef]| {
        let id = IndexStore::insert_entry_v2(&conn, ROOT_ID, name, false, false, None, None, None, None).unwrap();
        // The attribute's own form, which is what the column holds.
        let stored = (!tags.is_empty()).then(|| cmdr_fs::finder_tags::encode(tags).unwrap());
        conn.execute("UPDATE entries SET tags = ?1 WHERE id = ?2", (stored, id))
            .unwrap();
        id
    };
    let (both, late, none) = (
        add("both", &[tag("Red"), tag("Late")]),
        add("late", &[tag("Late")]),
        add("none", &[]),
    );
    let pool = ReadPool::new(db_path).expect("read pool");
    let index = load_search_index(&pool, &AtomicBool::new(false)).expect("arena");
    let loaded = LoadedVolume::for_test(index, pool, None);
    let source = IndexSource(&loaded);

    let asking = |tags: &[&str]| SearchQuery {
        tags: tags.iter().map(|tag| tag.to_string()).collect(),
        ..serde_json::from_str("{}").expect("an empty query")
    };
    assert_eq!(source.tagged(&asking(&["red"])).unwrap(), HashSet::from([both]));
    assert_eq!(
        source.tagged(&asking(&["LATE", "red"])).unwrap(),
        HashSet::from([both, late])
    );
    assert_eq!(source.tagged(&asking(&["blue"])).unwrap(), HashSet::new());
    assert_eq!(
        source.tags_of(&[none, both, 9_999]).unwrap(),
        [vec![], vec![tag("Red"), tag("Late")], vec![]]
    );
}

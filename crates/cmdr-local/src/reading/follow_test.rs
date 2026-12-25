//! `LinkFollow` on a real filesystem: the Full Disk Access gate (a protected target is never
//! looked at, whatever route reaches it) and the unchanged answers (a link to a folder is a
//! folder; a link to a file or a broken one is not).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use cmdr_fs::testing::{TestDir, can_create_symlinks, symlink};

use super::{LinkFollow, stat_is_dir};

fn scratch_with_links() -> Option<TestDir> {
    if !can_create_symlinks() {
        return None;
    }
    let dir = TestDir::new("link_follow");
    std::fs::create_dir(dir.join("folder")).unwrap();
    std::fs::write(dir.join("file.txt"), "x").unwrap();
    symlink(dir.join("folder"), dir.join("to-folder")).unwrap();
    symlink(dir.join("file.txt"), dir.join("to-file")).unwrap();
    symlink(dir.join("gone"), dir.join("broken")).unwrap();
    Some(dir)
}

fn counting(follows: &Arc<AtomicUsize>) -> impl Fn(&Path) -> bool {
    let follows = Arc::clone(follows);
    move |path| {
        follows.fetch_add(1, Ordering::SeqCst);
        stat_is_dir(path)
    }
}

#[test]
fn a_link_to_a_folder_is_a_folder_and_a_file_or_broken_link_is_not() {
    let Some(dir) = scratch_with_links() else { return };
    let links = [dir.join("to-folder"), dir.join("to-file"), dir.join("broken")];
    for fda_pending in [false, true] {
        let follow = LinkFollow::new(fda_pending);
        let kinds: Vec<bool> = links.iter().map(|link| follow.target_is_dir(link)).collect();
        assert_eq!(kinds, [true, false, false], "pending={fda_pending}");
    }
}

#[test]
fn a_chain_of_links_to_a_folder_still_resolves_while_the_question_is_open() {
    let Some(dir) = scratch_with_links() else { return };
    symlink(dir.join("to-folder"), dir.join("hop-two")).unwrap();
    symlink("hop-two", dir.join("hop-three")).unwrap();
    assert!(LinkFollow::new(true).target_is_dir(&dir.join("hop-three")));
}

#[test]
fn a_link_loop_lists_as_not_a_folder() {
    let Some(dir) = scratch_with_links() else { return };
    symlink(dir.join("loop-b"), dir.join("loop-a")).unwrap();
    symlink(dir.join("loop-a"), dir.join("loop-b")).unwrap();
    assert!(!LinkFollow::new(true).target_is_dir(&dir.join("loop-a")));
}

/// The gate with a protected place of the test's own naming (`<root>/protected`), counting every
/// `stat` it lets through.
struct Gate {
    dir: TestDir,
    root: PathBuf,
    follows: Arc<AtomicUsize>,
}

impl Gate {
    fn new() -> Option<Self> {
        let dir = scratch_with_links()?;
        let root = std::fs::canonicalize(&*dir).unwrap();
        std::fs::create_dir_all(root.join("protected/deep")).unwrap();
        std::fs::create_dir_all(root.join("protected/secret_dir/inner")).unwrap();
        // The same name OUTSIDE the protected place: where a lexical `..` would wrongly land.
        std::fs::create_dir_all(root.join("secret_dir")).unwrap();
        Some(Self {
            dir,
            root,
            follows: Arc::new(AtomicUsize::new(0)),
        })
    }

    /// Whether the gate follows `link`, a link inside the folder it's spelled in.
    fn follows(&self, link: &Path) -> bool {
        let protected = self.root.join("protected/secret_dir");
        let stat = counting(&self.follows);
        LinkFollow::new(true).gated_is_dir(link, &|place| place.starts_with(&protected), &stat)
    }

    fn stats(&self) -> usize {
        self.follows.load(Ordering::SeqCst)
    }
}

#[test]
fn a_target_in_a_protected_place_is_never_looked_at_however_it_is_reached() {
    let Some(gate) = Gate::new() else { return };
    let (dir, root) = (&gate.dir, &gate.root);
    let protected = root.join("protected/secret_dir");
    symlink(protected.join("inner"), dir.join("direct")).unwrap();
    symlink(dir.join("direct"), dir.join("via-link")).unwrap();
    symlink(&protected, dir.join("folder-link")).unwrap();
    symlink("folder-link/inner", dir.join("via-folder-link")).unwrap();
    symlink(
        format!(
            "../{}/protected/secret_dir/inner",
            root.file_name().unwrap().to_string_lossy()
        ),
        dir.join("relative"),
    )
    .unwrap();
    for name in ["direct", "via-link", "via-folder-link", "relative"] {
        assert!(!gate.follows(&dir.join(name)), "{name}");
    }
    assert_eq!(gate.stats(), 0, "nothing was followed");
    // And the same walk still follows a link to an allowed folder.
    assert!(gate.follows(&dir.join("to-folder")));
    assert_eq!(gate.stats(), 1);
}

/// A folder spelled through a symlinked ancestor: `..` must pop the PHYSICAL parent. `alias`
/// is the real folder `protected/deep`, so a link's `../secret_dir` is the protected
/// `protected/secret_dir` to the OS, while read lexically it's the harmless `secret_dir` beside
/// the alias (which exists, so a lexical walk would follow it).
#[test]
fn a_dot_dot_after_a_symlinked_ancestor_lands_where_the_os_lands() {
    let Some(gate) = Gate::new() else { return };
    let alias = gate.root.join("alias");
    symlink(gate.root.join("protected/deep"), &alias).unwrap();
    symlink("../secret_dir", alias.join("x")).unwrap();
    assert!(!gate.follows(&alias.join("x")), "the protected place the OS opens");
    assert_eq!(gate.stats(), 0);
    // And a `..` that lands somewhere allowed is followed: `../deep` is `protected/deep` itself.
    symlink("../deep", alias.join("y")).unwrap();
    assert!(gate.follows(&alias.join("y")));
    assert_eq!(gate.stats(), 1);
}

/// The kernel reads these as the same places as the protected ones, so a link naming one of them
/// is refused too (`tcc_paths` folds case, Unicode form, and the Data volume's prefix).
#[cfg(target_os = "macos")]
#[test]
fn another_spelling_of_a_protected_place_is_still_refused() {
    use cmdr_fs::tcc_paths::is_potentially_tcc_restricted;
    let home = dirs::home_dir().expect("a home folder");
    let messages = home.join("Library/Messages/chat.db");
    let shouty = PathBuf::from(messages.to_string_lossy().to_uppercase());
    let data_volume = Path::new("/System/Volumes/Data").join(messages.strip_prefix("/").unwrap());
    for place in [messages, shouty, data_volume] {
        assert!(is_potentially_tcc_restricted(&place), "{}", place.display());
    }
}

/// The real rule, through a whole listing and the single-entry reads, on the places it names
/// (they need not exist: the gate refuses by name).
#[cfg(target_os = "macos")]
mod protected {
    use std::future::Future;
    use std::path::PathBuf;
    use std::pin::Pin;
    use std::sync::Arc;

    use cmdr_fs::app_path::{AppPath, AppPathBuf};
    use cmdr_fs::entry::FileEntry;
    use cmdr_fs::testing::symlink;
    use cmdr_fs::volume::host::VolumeHost;
    use cmdr_fs::volume::host::listings::ListingHost;
    use cmdr_fs::volume::{DirectoryChange, VolumeId};

    use super::scratch_with_links;
    use crate::reading::{Lister, get_single_entry, list_directory_core, list_directory_with};

    /// A host whose Full Disk Access question is on screen.
    struct PendingListings;

    impl ListingHost for PendingListings {
        fn directory_changed(&self, _volume_id: &VolumeId, _parent_path: &AppPath, _change: DirectoryChange) {}
        fn authoritative_listing(&self, _volume_id: &VolumeId, _path: &AppPath) -> Option<Vec<FileEntry>> {
            None
        }
        fn volumes_with_open_listings(&self, _volume_id_prefix: &str) -> Vec<VolumeId> {
            Vec::new()
        }
        fn open_listing_paths(&self, _volume_id: &VolumeId) -> Vec<AppPathBuf> {
            Vec::new()
        }
        fn refresh_archive_listings<'a>(
            &'a self,
            _volume_id: &'a VolumeId,
            _archive_path: &'a AppPath,
        ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
            Box::pin(async {})
        }
        fn full_disk_access_pending(&self) -> bool {
            true
        }
    }

    const REFUSED: [&str; 3] = ["to-messages", "via-link", "via-folder-link"];

    fn pending_host() -> VolumeHost {
        VolumeHost::builder().listings(Arc::new(PendingListings)).build()
    }

    fn fixture() -> Option<cmdr_fs::testing::TestDir> {
        let dir = scratch_with_links()?;
        let home = dirs::home_dir().expect("a home folder");
        symlink(home.join("Library/Messages"), dir.join("to-messages")).unwrap();
        symlink(dir.join("to-messages"), dir.join("via-link")).unwrap();
        symlink(home.join("Documents"), dir.join("docs-dir")).unwrap();
        symlink("docs-dir/inner", dir.join("via-folder-link")).unwrap();
        Some(dir)
    }

    fn assert_kinds(entries: &[FileEntry], what: &str) {
        for name in REFUSED {
            let entry = entries.iter().find(|e| &*e.name.wire() == name).expect(name);
            assert!(
                entry.is_symlink && !entry.is_directory,
                "{what}: {name} is a link of unknown kind"
            );
        }
        let to_folder = entries.iter().find(|e| &*e.name.wire() == "to-folder").unwrap();
        assert!(
            to_folder.is_directory,
            "{what}: a link to an allowed folder is still a folder"
        );
        let broken = entries.iter().find(|e| &*e.name.wire() == "broken").unwrap();
        assert!(
            broken.is_symlink && !broken.is_directory,
            "{what}: a broken link is still not a folder"
        );
    }

    #[test]
    fn a_listing_lists_a_link_into_a_protected_place_as_a_link_of_unknown_kind() {
        let Some(dir) = fixture() else { return };
        let host = pending_host();
        assert_kinds(&list_directory_core(&dir, host.listings()).unwrap(), "listing");
    }

    #[test]
    fn both_listers_agree_with_the_question_open() {
        let Some(dir) = fixture() else { return };
        let host = pending_host();
        let bulk = list_directory_with(&dir, false, host.listings(), Lister::Bulk).unwrap();
        let read_dir = list_directory_with(&dir, false, host.listings(), Lister::ReadDir).unwrap();
        assert_kinds(&bulk, "bulk");
        assert_kinds(&read_dir, "read_dir");
        let by_name = |mut v: Vec<FileEntry>| {
            v.sort_by(|a, b| a.name.wire().cmp(&b.name.wire()));
            format!("{v:#?}")
        };
        assert_eq!(by_name(bulk), by_name(read_dir));
    }

    /// What a mutation's patch and both volumes' `metadata()` read through.
    #[test]
    fn the_mutation_patch_and_metadata_read_follow_the_same_rule() {
        use crate::reading::{LinkFollow, Row, single_entry};
        let Some(dir) = fixture() else { return };
        let follow = LinkFollow::of(pending_host().listings());
        for name in REFUSED {
            let os = dir.join(name);
            let row = Row::of(&os, None).unwrap();
            let entry = single_entry(&os, row, &follow).unwrap();
            assert!(entry.is_symlink && !entry.is_directory, "{name}");
        }
        let os = dir.join("to-folder");
        let entry = single_entry(&os, Row::of(&os, None).unwrap(), &follow).unwrap();
        assert!(entry.is_directory);
    }

    #[test]
    fn the_single_entry_reads_follow_the_same_rule() {
        let Some(dir) = fixture() else { return };
        let host = pending_host();
        let paths: Vec<PathBuf> = REFUSED.iter().chain(&["to-folder"]).map(|n| dir.join(n)).collect();
        for path in &paths[..3] {
            let entry = get_single_entry(path, host.listings()).unwrap();
            assert!(entry.is_symlink && !entry.is_directory);
        }
        assert!(get_single_entry(&paths[3], host.listings()).unwrap().is_directory);
    }
}

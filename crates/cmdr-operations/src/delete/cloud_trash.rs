//! Where "move to trash" has to become a permanent delete: online-only files in
//! cloud-storage folders.
//!
//! A third-party File Provider (Dropbox, Google Drive, OneDrive, …) mounts its
//! drive under `~/Library/CloudStorage/<domain>/` and evicts files it has
//! already uploaded, leaving a stub macOS marks `SF_DATALESS`. The Finder calls
//! those "online-only".
//!
//! Windows' twin is a Cloud Files placeholder (OneDrive and friends) whose
//! recall bit is set; the per-OS halves of the predicate live in `platform/`.
//!
//! ## Why an online-only file must not go to the Trash
//!
//! The Trash is a folder on the boot volume, so putting an evicted file in it
//! means DOWNLOADING it first. macOS does exactly that: a 111 kB online-only
//! Dropbox file trashed in ~500 ms and landed in `~/.Trash` at its full size
//! (verified on macOS 27.0, 2026-09-17, prod build). Three small PNGs are half a
//! second. A folder holding 50 GB of online-only content is 50 GB pulled over
//! someone's connection, to fill a folder they are about to empty, for files
//! they just said they don't want.
//!
//! So that download is the reason this module exists — ❌ not the refusals. The
//! same file trashed fine at 08:45 and was refused twice at 09:06 while a
//! sibling went through, and the refusals arrive under two different `NSError`
//! codes (513 `NSFileWriteNoPermissionError`, 3328 `NSFeatureUnsupportedError`)
//! that land in two different `TrashRefusalKind` buckets. Reacting to the error
//! is therefore both unreliable and beside the point; the file's own flag is the
//! signal, and it answers before anything is downloaded.
//!
//! F8 asks this module first and routes to the permanent delete when the
//! selection carries an online-only item. That delete has its own confirmation
//! dialog (visibly different from the trash one) and the provider keeps its own
//! server-side retention, so the file is recoverable from the service.
//!
//! ## ❌ Don't widen this back to "any cloud folder"
//!
//! An ordinary, materialized Dropbox file trashes perfectly well, and routing it
//! to a permanent delete converts a working trash into data loss. Being inside a
//! cloud drive is only half the predicate; `SF_DATALESS` on the item is the
//! other half.
//!
//! ## ❌ Don't widen this to "anywhere without a trash"
//!
//! A freshly formatted USB stick answers "no trash" from a volume probe purely
//! because nobody has trashed anything on it yet, and routing that to a permanent
//! delete would destroy data the OS would happily have kept. The rule is narrow on
//! purpose: a path strictly inside `~/Library/CloudStorage/<domain>/`, under a
//! provider Cmdr knows by name, in Apple's documented location for File Provider
//! storage since macOS 12.3. Everything else keeps attempting the trash and lets
//! the typed `TrashRefusalKind` refusal speak.
//!
//! ❌ Don't gate on the volume either. A File Provider folder is NOT its own
//! volume: `~/Library/CloudStorage/Dropbox` and `~` report the same device on the
//! same `/dev/disk3s5` (verified on macOS 27.0, `stat -f '%d'`, 2026-09-17), so
//! `trash_dir_for_path()` answers `~/.Trash` for these paths and can't see this.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::trash_routing::{TrashRouting, TrashRoutingAnswer};

/// `pub(super)` so the trash's macOS refusal routes reach `platform::cloud_drive_holding`.
pub(super) mod platform;

pub(crate) use platform::{is_inside_known_cloud_drive, metadata_is_online_only};

/// What a routing decision needs to know about one selected item, read from the
/// item's OWN `lstat`.
///
/// Injectable (see [`routing_with`]) because no test can create a real dataless
/// file: only a File Provider (macOS) or a Cloud Files sync engine (Windows) can
/// mark one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ItemFacts {
    /// A directory never counts as online-only itself (the mark that routes
    /// lives on files), so a selected folder's answer can only come from walking it.
    pub is_directory: bool,
    /// The item's contents live only on the provider's servers.
    pub online_only: bool,
}

/// Whether the item at `path` is online-only, read WITHOUT materializing it.
///
/// ❗ A metadata read never pulls the bytes down; ❌ never open or read a file to
/// find out, which is the very download this whole module exists to avoid.
///
/// `symlink_metadata`, so the LEAF symlink isn't followed: trashing a symlink
/// acts on the link, and a link in an ordinary folder pointing at an evicted
/// cloud file keeps ordinary behavior.
pub(crate) fn is_online_only(path: &Path) -> bool {
    cmdr_fs::disk::symlink_metadata(path).is_ok_and(|metadata| metadata_is_online_only(&metadata))
}

/// Reads the facts a routing decision needs off one resolved path, or `None`
/// when it can't be stat'ed (already gone, a dead mount).
fn item_facts(path: &Path) -> Option<ItemFacts> {
    let metadata = cmdr_fs::disk::symlink_metadata(path).ok()?;
    Some(ItemFacts {
        is_directory: metadata.is_dir() && !metadata.is_symlink(),
        online_only: metadata_is_online_only(&metadata),
    })
}

/// The routing for a whole selection, against an injected `home`, paths that are
/// resolved here, and an injected per-item `lstat`.
///
/// **One online-only item routes the whole batch.** ❌ Not per item: splitting
/// one gesture into "these go to the Trash, those get deleted permanently" is two
/// mental models in one confirmation, and no readable copy comes out of it. An
/// empty selection is [`TrashRouting::Trash`].
///
/// **"All online-only" is a claim, so it's only made about items positively read
/// as evicted.** Anything that couldn't be resolved or stat'ed counts as ordinary
/// here, which lands on the mixed wording. That copy says less and offers a
/// remedy that still works, so a wrong guess costs nothing; the other direction
/// would tell someone every file they picked is online-only when one of them was
/// merely unreadable.
pub(crate) fn routing_with(
    home: &Path,
    paths: &[PathBuf],
    facts_for: &dyn Fn(&Path) -> Option<ItemFacts>,
) -> TrashRoutingAnswer {
    let mut online_only = 0usize;
    let mut rest = 0usize;
    let mut folder_may_hold_online_only = false;
    let mut resolver = SiblingResolver::default();
    for path in paths {
        let facts = resolver
            .resolve(path)
            .filter(|resolved| is_inside_known_cloud_drive(home, resolved))
            .and_then(|resolved| facts_for(&resolved));
        match facts {
            Some(facts) if facts.online_only => online_only += 1,
            Some(facts) => {
                rest += 1;
                folder_may_hold_online_only |= facts.is_directory;
            }
            None => rest += 1,
        }
    }
    let routing = match (online_only, rest) {
        (0, _) => TrashRouting::Trash,
        (_, 0) => TrashRouting::PermanentDeleteAllOnlineOnly,
        _ => TrashRouting::PermanentDeleteMixedOnlineOnly,
    };
    TrashRoutingAnswer {
        routing,
        folder_may_hold_online_only,
    }
}

/// [`routing_with`] against the real filesystem.
pub(crate) fn routing_for(home: &Path, paths: &[PathBuf]) -> TrashRoutingAnswer {
    routing_with(home, paths, &item_facts)
}

/// The routing for a selection, against the real home directory.
///
/// Answers [`TrashRouting::Trash`] when there's no readable home directory: an
/// unanswerable question means today's behavior, never a permanent delete.
pub fn routing_for_selection(paths: &[PathBuf]) -> TrashRoutingAnswer {
    let Some(home) = canonical_home() else {
        return TrashRoutingAnswer::TRASH;
    };
    routing_for(&home, paths)
}

/// The home directory, canonical: `~` itself can be a symlink (or sit behind a
/// firmlink), and the resolved paths are canonical, so the prefix they're tested
/// against has to be too. `None` when there's no readable home directory.
fn canonical_home() -> Option<PathBuf> {
    let home = dirs::home_dir()?;
    Some(cmdr_fs::disk::canonicalize(&home).unwrap_or(home))
}

/// Whether any of `paths` reaches into a cloud drive we know by name.
///
/// The delete preview asks this to decide whether to tally online-only files as
/// it walks, which is what keeps that tally off every ordinary scan. Path-only, no
/// disk beyond the symlink resolution the routing does anyway: one `realpath` per
/// distinct parent folder ([`SiblingResolver`]), so 200,000 siblings cost one.
pub(crate) fn selection_touches_known_cloud_drive(paths: &[PathBuf]) -> bool {
    let Some(home) = canonical_home() else {
        return false;
    };
    touches_known_cloud_drive_under(&home, paths, &mut SiblingResolver::default())
}

/// [`selection_touches_known_cloud_drive`] against an injected `home` and resolver.
fn touches_known_cloud_drive_under(home: &Path, paths: &[PathBuf], resolver: &mut SiblingResolver) -> bool {
    paths
        .iter()
        .filter_map(|path| resolver.resolve(path))
        .any(|resolved| is_inside_known_cloud_drive(home, &resolved))
}

/// [`resolve_through_symlinks`], memoized per parent folder.
///
/// A selection is usually siblings: ⌘A on 200,000 files in one folder resolved
/// the same parent 200,000 times, ~45 µs a `realpath`, ~9 s before the scan
/// preview's walk could start (dev build, 2026-12-12, #1951). The leaf is never
/// canonicalized (see [`resolve_through_symlinks`]), so a path's answer is its
/// parent's answer plus its own name, and siblings share the parent's.
// DEFAULT-OK: an empty memo is truthful: it has resolved nothing yet, and claims nothing about the disk.
#[derive(Default)]
struct SiblingResolver {
    parents: std::collections::HashMap<PathBuf, Option<PathBuf>>,
}

impl SiblingResolver {
    fn resolve(&mut self, path: &Path) -> Option<PathBuf> {
        let name = path.file_name()?;
        let parent = path.parent()?;
        let resolved_parent = self.parents.entry(parent.to_path_buf()).or_insert_with(|| {
            // An existing parent IS the nearest existing ancestor; a missing one
            // walks up exactly as `resolve_through_symlinks(path)` would.
            cmdr_fs::disk::canonicalize(parent)
                .ok()
                .or_else(|| resolve_through_symlinks(parent))
        });
        // allowed-std-join: trash runs on the local `root` disk only
        Some(resolved_parent.as_ref()?.join(name))
    }

    /// How many distinct parents were resolved on disk (the macOS-only tests read it).
    #[cfg(all(test, target_os = "macos"))]
    fn parents_resolved(&self) -> usize {
        self.parents.len()
    }
}

/// Resolves `path` through symlinks without requiring the path itself to exist.
///
/// Canonicalizes the nearest existing ANCESTOR and re-attaches the names below it,
/// which handles both halves of the problem:
/// - A cloud folder is reachable by more than one path (Dropbox links `~/Dropbox`
///   at `~/Library/CloudStorage/Dropbox`), so a literal prefix test would miss
///   half the ways a person navigates there.
/// - The leaf may already be gone by the time we ask, and `fs::canonicalize` on a
///   missing path fails outright.
///
/// The leaf is deliberately NOT canonicalized: trashing a symlink acts on the link
/// itself, so a link that lives in an ordinary folder and points into a cloud drive
/// must keep the ordinary behavior.
///
/// `None` for anything that can't be resolved into an absolute, ordinary path (a
/// root with no filename, a `..` component below the existing ancestor, a virtual
/// MTP/SMB path), which the caller reads as "not a cloud path".
fn resolve_through_symlinks(path: &Path) -> Option<PathBuf> {
    let mut tail: Vec<OsString> = Vec::new();
    let mut cursor = path.to_path_buf();
    loop {
        // `file_name()` is `None` for `/`, for a bare prefix, and for a path ending
        // in `..` — all cases where re-attaching names would be a guess.
        tail.push(cursor.file_name()?.to_os_string());
        let parent = cursor.parent()?.to_path_buf();
        if let Ok(resolved) = cmdr_fs::disk::canonicalize(&parent) {
            // allowed-std-join: trash runs on the local `root` disk only
            return Some(tail.iter().rev().fold(resolved, |acc, name| acc.join(name)));
        }
        cursor = parent;
    }
}

/// macOS-only: everywhere else the predicate is a constant `false`, so these
/// assertions would be asserting the stub rather than the rule.
#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use cmdr_fs::testing::TestDir;
    use std::collections::HashMap;
    use std::fs;

    fn home() -> PathBuf {
        PathBuf::from("/Users/test")
    }

    /// Only a File Provider can set `SF_DATALESS`, so every test supplies the
    /// per-item facts instead of creating a file that carries it. Anything not
    /// listed is an ordinary, materialized file.
    fn facts_from(table: &[(&str, ItemFacts)]) -> impl Fn(&Path) -> Option<ItemFacts> + use<> {
        let table: HashMap<PathBuf, ItemFacts> = table
            .iter()
            // allowed-native-text: trash runs on the local `root` disk only, so its records are native paths
            .map(|(path, facts)| (PathBuf::from(path), *facts))
            .collect();
        move |path: &Path| {
            Some(table.get(path).copied().unwrap_or(ItemFacts {
                is_directory: false,
                online_only: false,
            }))
        }
    }

    const ONLINE_ONLY_FILE: ItemFacts = ItemFacts {
        is_directory: false,
        online_only: true,
    };
    const FOLDER: ItemFacts = ItemFacts {
        is_directory: true,
        online_only: false,
    };

    fn routing(paths: &[&str], table: &[(&str, ItemFacts)]) -> TrashRoutingAnswer {
        // allowed-native-text: trash runs on the local `root` disk only, so its records are native paths
        let paths: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
        routing_with(&home(), &paths, &facts_from(table))
    }

    #[test]
    fn an_online_only_item_inside_a_cloud_drive_routes_to_the_delete() {
        let path = "/Users/test/Library/CloudStorage/Dropbox/Work/emclient.pkg";
        assert_eq!(
            routing(&[path], &[(path, ONLINE_ONLY_FILE)]).routing,
            TrashRouting::PermanentDeleteAllOnlineOnly,
            "one item, and it's evicted: nothing in the selection is ordinary"
        );
    }

    /// The dialog's copy differs between the two: the wholly-online-only wording
    /// can't suggest deselecting the online-only items, because that would leave
    /// nothing selected.
    #[test]
    fn a_selection_that_is_entirely_online_only_is_told_apart_from_a_mixed_one() {
        let a = "/Users/test/Library/CloudStorage/Dropbox/a.pdf";
        let b = "/Users/test/Library/CloudStorage/Dropbox/b.pdf";
        let here = "/Users/test/Library/CloudStorage/Dropbox/here.pdf";
        let ordinary = "/Users/test/Documents/c.pdf";

        assert_eq!(
            routing(&[a, b], &[(a, ONLINE_ONLY_FILE), (b, ONLINE_ONLY_FILE)]).routing,
            TrashRouting::PermanentDeleteAllOnlineOnly
        );
        assert_eq!(
            routing(&[a, here], &[(a, ONLINE_ONLY_FILE)]).routing,
            TrashRouting::PermanentDeleteMixedOnlineOnly,
            "a materialized sibling in the same drive makes it mixed"
        );
        assert_eq!(
            routing(&[a, ordinary], &[(a, ONLINE_ONLY_FILE)]).routing,
            TrashRouting::PermanentDeleteMixedOnlineOnly,
            "so does an item outside every cloud drive"
        );
    }

    /// "All online-only" is a claim, so it's only made about items we positively
    /// read as evicted. An item that vanished, or one we can't resolve, is not
    /// known to be online-only, and the copy that would promise otherwise has a
    /// remedy ("deselect all online-only files") that wouldn't help.
    #[test]
    fn an_item_we_couldnt_read_keeps_the_selection_mixed() {
        let evicted = "/Users/test/Library/CloudStorage/Dropbox/a.pdf";
        let vanished = "/Users/test/Library/CloudStorage/Dropbox/gone.pdf";
        let table: HashMap<PathBuf, ItemFacts> = [(PathBuf::from(evicted), ONLINE_ONLY_FILE)].into_iter().collect();
        let answer = routing_with(&home(), &[PathBuf::from(evicted), PathBuf::from(vanished)], &|path| {
            table.get(path).copied()
        });
        assert_eq!(answer.routing, TrashRouting::PermanentDeleteMixedOnlineOnly);
    }

    /// The regression this whole rule exists to prevent: an ordinary Dropbox file
    /// trashes perfectly well, and routing it to a permanent delete turns a
    /// working trash into data loss.
    #[test]
    fn a_materialized_item_in_the_same_folder_keeps_the_trash() {
        let evicted = "/Users/test/Library/CloudStorage/Dropbox/Work/evicted.pkg";
        let here = "/Users/test/Library/CloudStorage/Dropbox/Work/here.pkg";
        let answer = routing(&[here], &[(evicted, ONLINE_ONLY_FILE)]);
        assert_eq!(answer.routing, TrashRouting::Trash);
        assert!(
            !answer.folder_may_hold_online_only,
            "a plain file's own lstat is the whole answer, so nothing waits on a walk"
        );
    }

    /// The flag is what routes; a cloud drive is only where it counts.
    #[test]
    fn an_online_only_item_outside_any_cloud_drive_keeps_the_trash() {
        for path in [
            "/Users/test/Documents/report.pdf",
            "/Users/test/Library/Mobile Documents/com~apple~CloudDocs/notes.md",
            "/Users/test/Library/CloudStorage/MacDroid-Pixel/DCIM/a.jpg",
            "/Users/test/Library/CloudStorage",
            "/Users/test/Library/CloudStorage/Dropbox",
            "/Volumes/USB/photo.jpg",
        ] {
            assert_eq!(
                routing(&[path], &[(path, ONLINE_ONLY_FILE)]).routing,
                TrashRouting::Trash,
                "{path} must keep today's trash behavior"
            );
        }
    }

    /// One online-only item takes the whole gesture with it: a confirmation that
    /// said "these go to the Trash, those get deleted" would be unreadable.
    #[test]
    fn one_online_only_item_routes_the_whole_mixed_selection() {
        let evicted = "/Users/test/Library/CloudStorage/Dropbox/a.pdf";
        let here = "/Users/test/Library/CloudStorage/Dropbox/b.pdf";
        let ordinary = "/Users/test/Documents/c.pdf";

        assert_eq!(
            routing(&[here, evicted], &[(evicted, ONLINE_ONLY_FILE)]).routing,
            TrashRouting::PermanentDeleteMixedOnlineOnly
        );
        assert_eq!(
            routing(&[ordinary, evicted], &[(evicted, ONLINE_ONLY_FILE)]).routing,
            TrashRouting::PermanentDeleteMixedOnlineOnly
        );
        assert_eq!(routing(&[here, ordinary], &[]).routing, TrashRouting::Trash);
        assert_eq!(routing(&[], &[]), TrashRoutingAnswer::TRASH, "nothing selected");
    }

    /// `SF_DATALESS` lives on files, so a selected folder can only be answered by
    /// the walk the confirmation dialog runs anyway.
    #[test]
    fn a_folder_in_a_cloud_drive_defers_to_its_walk() {
        let folder = "/Users/test/Library/CloudStorage/Dropbox/Work";
        let answer = routing(&[folder], &[(folder, FOLDER)]);
        assert_eq!(answer.routing, TrashRouting::Trash, "nothing found yet");
        assert!(answer.folder_may_hold_online_only);
    }

    /// A folder outside every cloud drive can't hold an evicted file, so its walk
    /// is never waited on.
    #[test]
    fn an_ordinary_folder_never_waits_on_a_walk() {
        let folder = "/Users/test/Documents/Work";
        assert!(!routing(&[folder], &[(folder, FOLDER)]).folder_may_hold_online_only);
    }

    /// Dropbox links `~/Dropbox` at its `CloudStorage` drive, so the same file is
    /// reachable by two paths and only one of them matches literally.
    #[test]
    fn a_symlinked_route_into_a_cloud_drive_still_routes() {
        let scratch = TestDir::new("cloud_trash_symlink");
        let home = fs::canonicalize(&*scratch).expect("canonical scratch home");
        let drive = home.join("Library/CloudStorage/Dropbox");
        fs::create_dir_all(drive.join("Work")).expect("cloud drive");
        fs::write(drive.join("Work/report.pdf"), b"x").expect("a file in the drive");
        cmdr_fs::testing::symlink(&drive, home.join("Dropbox")).expect("the provider's home link");

        let evicted = drive.join("Work/report.pdf");
        let all_evicted = |path: &Path| {
            Some(ItemFacts {
                is_directory: false,
                online_only: path == evicted,
            })
        };
        assert_eq!(
            routing_with(&home, &[home.join("Dropbox/Work/report.pdf")], &all_evicted).routing,
            TrashRouting::PermanentDeleteAllOnlineOnly
        );
    }

    /// ⌘A on 200,000 siblings used to resolve their one parent 200,000 times
    /// (~9 s of `realpath` before the walk, #1951). The cost is per parent folder.
    #[test]
    fn siblings_resolve_their_parent_once() {
        let scratch = TestDir::new("cloud_trash_siblings");
        let home = fs::canonicalize(&*scratch).expect("canonical scratch home");
        fs::create_dir_all(home.join("a")).expect("folder a");
        fs::create_dir_all(home.join("b")).expect("folder b");
        let mut paths: Vec<PathBuf> = (0..1_000).map(|i| home.join(format!("a/file-{i}.txt"))).collect();
        paths.extend((0..1_000).map(|i| home.join(format!("b/file-{i}.txt"))));

        let mut resolver = SiblingResolver::default();
        assert!(!touches_known_cloud_drive_under(&home, &paths, &mut resolver));
        assert_eq!(resolver.parents_resolved(), 2, "one resolution per distinct parent");
    }

    /// The memo answers exactly what the unmemoized walk does: through a linked
    /// parent, under a missing parent, and for a path with no parent to resolve.
    #[test]
    fn the_sibling_resolver_matches_the_plain_resolution() {
        let scratch = TestDir::new("cloud_trash_resolver_parity");
        let home = fs::canonicalize(&*scratch).expect("canonical scratch home");
        let drive = home.join("Library/CloudStorage/Dropbox");
        fs::create_dir_all(drive.join("Work")).expect("cloud drive");
        cmdr_fs::testing::symlink(&drive, home.join("Dropbox")).expect("the provider's home link");

        let mut resolver = SiblingResolver::default();
        for path in [
            home.join("Dropbox/Work/report.pdf"),
            home.join("Dropbox/Work/other.pdf"),
            home.join("Dropbox/gone/deeper/x.pdf"),
            home.join("Dropbox/gone/deeper/y.pdf"),
            PathBuf::from("/"),
            PathBuf::from("relative.txt"),
        ] {
            assert_eq!(
                resolver.resolve(&path),
                resolve_through_symlinks(&path),
                "{}",
                path.display()
            );
        }
        assert!(touches_known_cloud_drive_under(
            &home,
            &[home.join("Dropbox/Work/report.pdf")],
            &mut SiblingResolver::default()
        ));
    }

    /// iCloud Drive keeps F8 a trash (its own trash takes an online-only file without
    /// a download), but the refusal routes still need to know an item is in it.
    #[test]
    fn icloud_drive_is_a_known_drive_for_the_refusal_routes_but_never_routes_a_trash() {
        let icloud = "/Users/test/Library/Mobile Documents/com~apple~CloudDocs";
        let item = PathBuf::from(format!("{icloud}/Work/report.zip"));
        assert_eq!(
            platform::known_cloud_drive(&home(), &item),
            Some(cmdr_fs::cloud_provider::CloudProvider::ICloudDrive)
        );
        assert!(!is_inside_known_cloud_drive(&home(), &item));
        assert_eq!(
            platform::known_cloud_drive(&home(), Path::new(icloud)),
            None,
            "the drive's own root"
        );
    }

    /// iCloud's "Desktop & Documents Folders" leaves `~/Documents` in place and marks
    /// it as an iCloud domain root of its own, so only that marker tells (#165).
    #[test]
    fn a_synced_documents_folder_is_icloud_drive_by_its_domain_marker() {
        let icloud_marker = "com.apple.CloudDocs.iCloudDriveFileProvider/test-domain";
        let documents = PathBuf::from("/Users/test/Documents");
        let marked = |marker: &'static str| {
            let documents = documents.clone();
            move |dir: &Path| (dir == documents).then(|| marker.to_string())
        };
        let item = documents.join("Work/report.zip");

        let holding = platform::holding_with(&home(), &item, &marked(icloud_marker)).expect("iCloud Drive");
        assert_eq!(holding.provider, cmdr_fs::cloud_provider::CloudProvider::ICloudDrive);
        assert_eq!(
            holding.root,
            PathBuf::from("/Users/test/Library/Mobile Documents/com~apple~CloudDocs"),
            "the trash is iCloud Drive's, where Finder puts it"
        );
        assert_eq!(
            platform::holding_with(&home(), &documents, &marked(icloud_marker)),
            None,
            "the marked folder itself is a drive root"
        );
        assert_eq!(
            platform::holding_with(&home(), &item, &marked("com.example.provider/test-domain")),
            None,
            "another provider's marker isn't iCloud"
        );
        assert_eq!(
            platform::holding_with(&home(), &item, &|_: &Path| None),
            None,
            "no marker, no drive"
        );
    }

    /// Trashing a symlink acts on the LINK, which lives outside the cloud drive
    /// and trashes fine, so the target's location must not decide the routing.
    #[test]
    fn a_link_pointing_into_a_cloud_drive_keeps_the_trash() {
        let scratch = TestDir::new("cloud_trash_leaf_link");
        let home = fs::canonicalize(&*scratch).expect("canonical scratch home");
        let drive = home.join("Library/CloudStorage/Dropbox");
        fs::create_dir_all(&drive).expect("cloud drive");
        fs::write(drive.join("report.pdf"), b"x").expect("a file in the drive");
        fs::create_dir_all(home.join("Documents")).expect("an ordinary folder");
        let link = home.join("Documents/report-link.pdf");
        cmdr_fs::testing::symlink(drive.join("report.pdf"), &link).expect("the link");

        // Even if the link's own leaf read came back evicted, the link is not in
        // the drive, so nothing routes.
        let everything_evicted = |_: &Path| {
            Some(ItemFacts {
                is_directory: false,
                online_only: true,
            })
        };
        assert_eq!(
            routing_with(&home, &[link], &everything_evicted).routing,
            TrashRouting::Trash
        );
    }

    /// A leaf that vanished between the pane and the keystroke has no flags to
    /// read, and an unanswerable question keeps today's behavior.
    #[test]
    fn an_item_we_cant_stat_keeps_the_trash() {
        let answer = routing_with(
            &home(),
            &[PathBuf::from("/Users/test/Library/CloudStorage/Dropbox/vanished.pdf")],
            &|_| None,
        );
        assert_eq!(answer, TrashRoutingAnswer::TRASH);
    }

    #[test]
    fn an_unresolvable_path_keeps_the_trash() {
        for path in ["/", "mtp-1234://Internal storage/DCIM/a.jpg"] {
            assert_eq!(
                routing(&[path], &[(path, ONLINE_ONLY_FILE)]),
                TrashRoutingAnswer::TRASH,
                "{path} must not route"
            );
        }
    }
}

/// Windows: no test can make a Cloud Files placeholder (only a registered sync
/// engine can), so these pin the ordinary side against real files; the
/// placeholder rule itself is `cmdr_fs::cloud_files`' table.
#[cfg(all(test, target_os = "windows"))]
mod windows_tests {
    use super::*;
    use cmdr_fs::testing::TestDir;

    #[test]
    fn an_ordinary_file_and_folder_keep_the_trash() {
        let scratch = TestDir::new("cloud_trash_windows");
        let file = scratch.join("report.pdf");
        std::fs::write(&file, b"x").expect("a plain file");
        let folder = scratch.join("Work");
        cmdr_fs::disk::create_dir(&folder).expect("a plain folder");

        let home = scratch.to_path_buf();
        let answer = routing_for(&home, &[file.clone(), folder]);
        assert_eq!(answer, TrashRoutingAnswer::TRASH, "nothing here is a cloud item");
        assert!(!is_online_only(&file));
        assert!(!selection_touches_known_cloud_drive(&[file]));
    }
}

//! The digest and app-data rows over a drive index written by the test, read the
//! way the card reads it: through the handle, from the database on disk, with no
//! arena loaded.

use cmdr_about::card::AboutFact;
use cmdr_about::digest::{ChildKind, FolderClass};
use cmdr_about::fact::FactKind;
use cmdr_about::owner::OwnerPlace;
use cmdr_fs::testing::test_volume_id;
use cmdr_index::store::{DirStatsById, IndexStore, ROOT_ID};
use rusqlite::Connection;
use std::path::Path;

use super::super::jobs::Sources;
use super::super::platform;
use super::super::probe::probe;
use super::super::route::{Way, caps_for, local_gathered, through_plan};
use super::super::session::Gathered;
use super::super::through::Through;
use super::super::through_tests::{Silent, asked, through};
use super::*;
use crate::test_support::TestDir;

/// A share-shaped volume the host doesn't serve, so its reads come from the
/// database on disk.
const VOLUME: &str = "smb-127-0-0-1-445-aboutfixture-test_user_1";
const ROOT: &str = "/Volumes/aboutfixture";
const NOW: u64 = 1_800_000_000;

struct Fixture {
    conn: Connection,
}

impl Fixture {
    fn new(data: &Path) -> Self {
        let db_path = data.join(format!("index-{VOLUME}.db"));
        let _store = IndexStore::open(&db_path).expect("open store");
        let conn = IndexStore::open_write_connection(&db_path).expect("write conn");
        IndexStore::update_meta(&conn, "volume_path", ROOT).expect("meta");
        Self { conn }
    }

    fn dir(&self, parent: i64, name: &str) -> i64 {
        IndexStore::insert_entry_v2(&self.conn, parent, name, true, false, None, None, Some(NOW), None)
            .expect("insert dir")
    }

    fn file(&self, parent: i64, name: &str, bytes: u64) {
        IndexStore::insert_entry_v2(
            &self.conn,
            parent,
            name,
            false,
            false,
            Some(bytes),
            Some(bytes),
            Some(NOW),
            None,
        )
        .expect("insert file");
    }

    fn listed(&self, ids: &[i64]) {
        IndexStore::mark_dirs_listed(&self.conn, ids, 1).expect("mark listed");
    }

    /// `complete: false` is a subtree with a folder nothing listed: a lower bound.
    fn size(&self, id: i64, bytes: u64, complete: bool) {
        self.size_of_files(id, bytes, 3, complete);
    }

    fn size_of_files(&self, id: i64, bytes: u64, files: u64, complete: bool) {
        IndexStore::upsert_dir_stats_by_id(
            &self.conn,
            &[DirStatsById {
                entry_id: id,
                recursive_logical_size: bytes,
                recursive_physical_size: bytes,
                recursive_file_count: files,
                recursive_dir_count: 1,
                recursive_has_symlinks: false,
                min_subtree_epoch: u64::from(complete),
            }],
        )
        .expect("stats");
    }
}

fn place(path: &str) -> IndexPlace {
    IndexPlace {
        index_id: test_volume_id(VOLUME),
        path: path.to_string(),
        importance: None,
        data_dir: None,
    }
}

/// An end no test reaches.
fn far_off() -> Instant {
    Instant::now() + Duration::from_secs(600)
}

fn names(children: &[SizedChild]) -> Vec<&str> {
    children.iter().map(|child| child.name.as_str()).collect()
}

#[test]
fn a_folder_names_its_biggest_children_with_the_indexs_coverage() {
    let _serialized = cmdr_index::testing::host::test_lock();
    let data = TestDir::new("about-digest-big");
    let (_index, _installed) = cmdr_index::Index::builder().data_dir(&*data).install_for_test();
    let fx = Fixture::new(&data);
    let project = fx.dir(ROOT_ID, "project");
    let media = fx.dir(project, "media");
    let half_walked = fx.dir(project, "half-walked");
    fx.dir(project, "never-sized");
    let trip = fx.dir(media, "trip");
    fx.file(trip, "beach.jpg", 19_000_000);
    fx.file(trip, "sunset.wav", 1_000_000);
    fx.file(project, "notes.md", 2_000);
    fx.file(project, "movie.mov", 9_000_000);
    fx.file(project, "package.json", 100);
    fx.listed(&[ROOT_ID, project, media, half_walked]);
    fx.size(project, 30_000_000, true);
    fx.size(media, 20_000_000, true);
    fx.size(half_walked, 1_000_000, false);

    let Fact::Known(digest) = folder_digest_fact(
        &place(&format!("{ROOT}/project")),
        NOW,
        GatheredFor::Card,
        &SubJobs::default(),
    ) else {
        panic!("the digest always answers");
    };
    let children = digest.children.known().expect("the index lists the folder");
    assert_eq!(children.count, 6);
    assert_eq!(
        names(&children.biggest),
        [
            "media",
            "movie.mov",
            "half-walked",
            "notes.md",
            "package.json",
            "never-sized"
        ]
    );
    let half = &children.biggest[2];
    assert!(half.is_folder);
    assert_eq!(half.path, format!("{ROOT}/project/half-walked"));
    assert_eq!(
        half.size.known().map(|size| size.coverage),
        Some(SizeCoverage::LowerBound),
        "a partly walked child's size is a lower bound, verbatim"
    );
    assert_eq!(children.biggest[5].size, Fact::unknown(UnknownWhy::NotIndexed));
    // No arena in memory: the card says the index can't tell yet, never "no files".
    assert_eq!(digest.largest_files, Fact::unknown(UnknownWhy::NotIndexed));
    assert_eq!(digest.unchanged_for_a_year, Fact::unknown(UnknownWhy::NotIndexed));
    assert_eq!(digest.class, FolderClass::Plain);
    // Every file at any depth, and the folder's size is exact.
    assert_eq!(
        digest.main_kinds,
        Some(Fact::Known(MainKinds {
            kinds: vec![ChildKind::Image, ChildKind::Video],
            bytes: 28_000_000,
            at_least: false,
        }))
    );
}

/// Everything inside an app counts as the app, down to the frameworks in it, and a photo
/// library as images. A package the index has no size for has its files counted one by one.
#[test]
fn a_folder_of_apps_mostly_holds_apps() {
    let _serialized = cmdr_index::testing::host::test_lock();
    let data = TestDir::new("about-digest-packages");
    let (_index, _installed) = cmdr_index::Index::builder().data_dir(&*data).install_for_test();
    let fx = Fixture::new(&data);
    let tools = fx.dir(ROOT_ID, "tools");
    let app = fx.dir(tools, "Editor.app");
    let framework = fx.dir(app, "Engine.framework");
    fx.file(app, "splash.png", 5_000);
    fx.file(app, "main.js", 3_000);
    fx.file(framework, "engine.js", 2_000);
    let pictures = fx.dir(ROOT_ID, "pictures");
    let library = fx.dir(pictures, "Photos Library.photoslibrary");
    fx.file(library, "Photos.sqlite", 6_000);
    fx.file(library, "clip.mov", 4_000);
    fx.listed(&[ROOT_ID, tools, app, framework, pictures, library]);
    // Counts gone stale, so only the read itself can hold the cap.
    fx.size_of_files(tools, 10_000, 1, true);
    fx.size_of_files(pictures, 10_000, 1, true);
    let kinds = |name: &str, most| {
        main_kinds(
            index(),
            &place(&format!("{ROOT}/{name}")),
            most,
            far_off(),
            &SubJobs::default(),
        )
    };
    let only = |kind| {
        Fact::Known(Some(MainKinds {
            kinds: vec![kind],
            bytes: 10_000,
            at_least: false,
        }))
    };
    assert_eq!(kinds("tools", 3), only(ChildKind::App));
    assert_eq!(kinds("pictures", 3), only(ChildKind::Image));
    assert_eq!(kinds("tools", 2), Fact::unknown(UnknownWhy::TooManyFiles));
}

#[test]
fn an_empty_folder_is_known_and_empty_and_an_unlisted_one_is_not_indexed() {
    let _serialized = cmdr_index::testing::host::test_lock();
    let data = TestDir::new("about-digest-empty");
    let (_index, _installed) = cmdr_index::Index::builder().data_dir(&*data).install_for_test();
    let fx = Fixture::new(&data);
    let empty = fx.dir(ROOT_ID, "empty");
    let unlisted = fx.dir(ROOT_ID, "unlisted");
    fx.file(unlisted, "seen-by-a-watcher.txt", 10);
    fx.listed(&[ROOT_ID, empty]);

    let Fact::Known(digest) = folder_digest_fact(
        &place(&format!("{ROOT}/empty")),
        NOW,
        GatheredFor::Card,
        &SubJobs::default(),
    ) else {
        panic!("the digest always answers");
    };
    let children = digest
        .children
        .known()
        .expect("an empty listed folder is a known answer");
    assert_eq!(children.count, 0);
    assert!(children.biggest.is_empty());
    assert_eq!(digest.main_kinds, None, "an empty folder says so in its one line");

    let Fact::Known(unlisted) = folder_digest_fact(
        &place(&format!("{ROOT}/unlisted")),
        NOW,
        GatheredFor::Card,
        &SubJobs::default(),
    ) else {
        panic!("the digest always answers");
    };
    assert_eq!(
        unlisted.children,
        Fact::unknown(UnknownWhy::NotIndexed),
        "rows under a folder nothing listed are a lower bound, not its contents"
    );
    assert_eq!(unlisted.largest_files, Fact::unknown(UnknownWhy::NotIndexed));
    assert_eq!(unlisted.main_kinds, Some(Fact::unknown(UnknownWhy::NotIndexed)));
}

/// ❗ The agent's lookup never reads the main kinds: no model gets them, so the read would
/// hold a worker and an index connection for nothing. Local disk and share alike.
#[tokio::test]
async fn a_lookup_never_reads_the_main_kinds() {
    let _serialized = cmdr_index::testing::host::test_lock();
    let data = TestDir::new("about-digest-lookup");
    let (_index, _installed) = cmdr_index::Index::builder().data_dir(&*data).install_for_test();
    let fx = Fixture::new(&data);
    let photos = fx.dir(ROOT_ID, "photos");
    let trip = fx.dir(photos, "trip");
    fx.file(trip, "a.jpg", 1_000);
    fx.listed(&[ROOT_ID, photos, trip]);
    fx.size(photos, 1_000, true);
    fx.size(trip, 1_000, true);
    let photos = format!("{ROOT}/photos");

    let digest_in = |gathered: Gathered| {
        let (_, job) = gathered
            .jobs
            .into_iter()
            .find(|(kind, _)| *kind == FactKind::FolderDigest)
            .expect("a folder's card has the digest");
        match job() {
            AboutFact::FolderDigest(Fact::Known(digest)) => digest,
            other => panic!("the digest always answers: {other:?}"),
        }
    };
    // The probe only says "a folder on a local disk"; the index is asked about `photos`.
    let on_a_local_disk = |gathered_for| {
        let folder = crate::test_support::native_app_path(&data).wire().into_owned();
        let probed = probe(&folder, None).expect("the fixture is there");
        let sources = Sources {
            index: Some(place(&photos)),
            gathered_for,
            ..Sources::none()
        };
        let disk = ItemText::new("Macintosh HD");
        digest_in(local_gathered(&folder, probed, disk, platform::os_caps(), sources))
    };
    let on_a_share = |gathered_for| {
        let caps = caps_for(Way::Server, ItemText::new("aboutfixture"), true, false);
        let through = Through {
            index: Some(place(&photos)),
            gathered_for,
            ..through(asked(Silent::new(), "about-lookup-share"), &photos, None)
        };
        digest_in(through_plan(Way::Server, "photos", true, &caps, through))
    };

    for (card, lookup) in [
        (on_a_local_disk(GatheredFor::Card), on_a_local_disk(GatheredFor::Lookup)),
        (on_a_share(GatheredFor::Card), on_a_share(GatheredFor::Lookup)),
    ] {
        assert!(card.main_kinds.is_some(), "the card asks for them");
        assert_eq!(lookup.main_kinds, None, "the lookup doesn't");
        assert_eq!(lookup.children, card.children, "and has the rest");
    }
}

/// A folder of apps holds more files than the cap, by the index's own count, and still
/// answers: each app is one item. Loose files over the cap still can't be told.
#[test]
fn a_folder_of_apps_with_more_files_than_the_cap_still_answers() {
    let _serialized = cmdr_index::testing::host::test_lock();
    let data = TestDir::new("about-digest-many-in-apps");
    let (_index, _installed) = cmdr_index::Index::builder().data_dir(&*data).install_for_test();
    let fx = Fixture::new(&data);
    let tools = fx.dir(ROOT_ID, "tools");
    let app = fx.dir(tools, "Editor.app");
    for n in 0..5 {
        fx.file(app, &format!("{n}.png"), 1_000);
    }
    fx.listed(&[ROOT_ID, tools, app]);
    fx.size_of_files(app, 5_000, 5, true);
    fx.size_of_files(tools, 5_000, 5, true);
    let kinds = |ends| main_kinds(index(), &place(&format!("{ROOT}/tools")), 3, ends, &SubJobs::default());
    assert_eq!(
        kinds(far_off()),
        Fact::Known(Some(MainKinds {
            kinds: vec![ChildKind::App],
            bytes: 5_000,
            at_least: false,
        }))
    );
    // Too slow over a folder that big: the count is the reason to give, as reading on would.
    assert_eq!(kinds(Instant::now()), Fact::unknown(UnknownWhy::TooManyFiles));
}

/// A folder of files alone says nothing twice: the kind mix is over the same files.
#[test]
fn a_folder_with_no_folder_inside_has_no_main_kinds() {
    let _serialized = cmdr_index::testing::host::test_lock();
    let data = TestDir::new("about-digest-flat");
    let (_index, _installed) = cmdr_index::Index::builder().data_dir(&*data).install_for_test();
    let fx = Fixture::new(&data);
    let flat = fx.dir(ROOT_ID, "flat");
    fx.file(flat, "a.jpg", 1_000);
    fx.listed(&[ROOT_ID, flat]);
    fx.size(flat, 1_000, true);
    let digest = folder_digest_fact(
        &place(&format!("{ROOT}/flat")),
        NOW,
        GatheredFor::Card,
        &SubJobs::default(),
    );
    assert_eq!(digest.known().map(|digest| &digest.main_kinds), Some(&None));
}

/// ❗ Over the cap the card can't tell, by what the read counted, whether the index's own
/// count says so too or is stale.
#[test]
fn over_the_cap_the_main_kinds_cant_be_told() {
    let _serialized = cmdr_index::testing::host::test_lock();
    let data = TestDir::new("about-digest-cap");
    let (_index, _installed) = cmdr_index::Index::builder().data_dir(&*data).install_for_test();
    let fx = Fixture::new(&data);
    let counted = fx.dir(ROOT_ID, "counted");
    for n in 0..4 {
        fx.file(counted, &format!("{n}.jpg"), 1_000);
    }
    let stale = fx.dir(ROOT_ID, "stale");
    for n in 0..4 {
        fx.file(stale, &format!("{n}.jpg"), 1_000);
    }
    fx.listed(&[ROOT_ID, counted, stale]);
    fx.size_of_files(counted, 4_000, 4, true);
    fx.size_of_files(stale, 4_000, 1, true);
    let kinds = |name: &str, most| {
        main_kinds(
            index(),
            &place(&format!("{ROOT}/{name}")),
            most,
            far_off(),
            &SubJobs::default(),
        )
    };
    assert_eq!(kinds("counted", 3), Fact::unknown(UnknownWhy::TooManyFiles));
    assert_eq!(kinds("stale", 3), Fact::unknown(UnknownWhy::TooManyFiles));
    // Exactly as many as the cap is still read.
    assert!(matches!(kinds("counted", 4), Fact::Known(Some(_))));
    assert!(matches!(kinds("stale", 4), Fact::Known(Some(_))));
}

/// ❗ The read stops by itself at the budget's end and once the card is gone, so neither
/// leaves a worker and its index connection busy.
#[test]
fn the_read_stops_at_the_budgets_end_and_once_the_card_is_gone() {
    let _serialized = cmdr_index::testing::host::test_lock();
    let data = TestDir::new("about-digest-stop");
    let (_index, _installed) = cmdr_index::Index::builder().data_dir(&*data).install_for_test();
    let fx = Fixture::new(&data);
    let photos = fx.dir(ROOT_ID, "photos");
    fx.file(photos, "a.jpg", 1_000);
    fx.listed(&[ROOT_ID, photos]);
    fx.size(photos, 1_000, true);
    let photos = place(&format!("{ROOT}/photos"));

    let open = SubJobs::default();
    assert!(matches!(
        main_kinds(index(), &photos, 10, far_off(), &open),
        Fact::Known(Some(_))
    ));
    assert_eq!(
        main_kinds(index(), &photos, 10, Instant::now(), &open),
        Fact::unknown(UnknownWhy::TimedOut)
    );
    let closed = SubJobs::default();
    closed.stop();
    assert_eq!(
        main_kinds(index(), &photos, 10, far_off(), &closed),
        Fact::unknown(UnknownWhy::TimedOut)
    );
}

/// ❗ A listing slow enough to use up the budget (a cold index) still lands, and the parts
/// beside it time out at once: a wait counted from after the listing would run past the
/// row's own budget and take the listing down with it.
#[test]
fn a_listing_that_used_up_the_budget_still_lands() {
    let _serialized = cmdr_index::testing::host::test_lock();
    let data = TestDir::new("about-digest-slow-listing");
    let (_index, _installed) = cmdr_index::Index::builder().data_dir(&*data).install_for_test();
    let fx = Fixture::new(&data);
    let photos = fx.dir(ROOT_ID, "photos");
    let trip = fx.dir(photos, "trip");
    fx.file(trip, "a.jpg", 1_000);
    fx.listed(&[ROOT_ID, photos, trip]);
    fx.size(photos, 1_000, true);
    fx.size(trip, 1_000, true);
    let photos = place(&format!("{ROOT}/photos"));

    let Fact::Known(digest) = folder_digest_by(Instant::now(), &photos, NOW, GatheredFor::Card, &SubJobs::default())
    else {
        panic!("the listing answers whatever the time");
    };
    assert_eq!(digest.children.known().map(|children| children.count), Some(1));
    assert_eq!(digest.main_kinds, Some(Fact::unknown(UnknownWhy::TimedOut)));
}

/// A folder only partly walked says "at least", and one with nothing found so far can't
/// be told, ❌ never "nothing".
#[test]
fn a_partly_walked_folders_main_kinds_are_a_lower_bound() {
    let _serialized = cmdr_index::testing::host::test_lock();
    let data = TestDir::new("about-digest-partial");
    let (_index, _installed) = cmdr_index::Index::builder().data_dir(&*data).install_for_test();
    let fx = Fixture::new(&data);
    let partial = fx.dir(ROOT_ID, "partial");
    fx.file(partial, "a.jpg", 1_000);
    let bare = fx.dir(ROOT_ID, "bare");
    fx.dir(bare, "unlisted");
    fx.listed(&[ROOT_ID, partial, bare]);
    fx.size(partial, 1_000, false);
    fx.size_of_files(bare, 0, 0, false);
    let kinds = |name: &str| {
        main_kinds(
            index(),
            &place(&format!("{ROOT}/{name}")),
            10,
            far_off(),
            &SubJobs::default(),
        )
    };
    assert_eq!(
        kinds("partial"),
        Fact::Known(Some(MainKinds {
            kinds: vec![ChildKind::Image],
            bytes: 1_000,
            at_least: true,
        }))
    );
    assert_eq!(kinds("bare"), Fact::unknown(UnknownWhy::NotIndexed));
}

#[test]
fn node_modules_and_a_rust_target_are_classed_from_the_index() {
    let _serialized = cmdr_index::testing::host::test_lock();
    let data = TestDir::new("about-digest-class");
    let (_index, _installed) = cmdr_index::Index::builder().data_dir(&*data).install_for_test();
    let fx = Fixture::new(&data);
    let app = fx.dir(ROOT_ID, "app");
    let modules = fx.dir(app, "node_modules");
    let target = fx.dir(app, "target");
    let docs = fx.dir(ROOT_ID, "docs");
    let build = fx.dir(docs, "build");
    fx.file(app, "Cargo.toml", 100);
    let stray = fx.dir(ROOT_ID, "stray");
    fx.dir(stray, "node_modules");
    fx.listed(&[ROOT_ID, app, modules, target, docs, build]);

    let class = |path: &str| {
        folder_digest_fact(
            &place(&format!("{ROOT}/{path}")),
            NOW,
            GatheredFor::Card,
            &SubJobs::default(),
        )
        .known()
        .map(|d| d.class)
    };
    assert_eq!(class("app/node_modules"), Some(FolderClass::Dependencies));
    assert_eq!(class("app/target"), Some(FolderClass::BuildOutput));
    // Its name says it even where nothing listed the folder or its parent.
    assert_eq!(class("stray/node_modules"), Some(FolderClass::Dependencies));
    // A `build` folder with no project file beside it is the person's own.
    assert_eq!(class("docs/build"), Some(FolderClass::Plain));
}

#[test]
fn an_apps_library_folders_are_found_by_id_and_a_name_only_vendor_folder_is_not() {
    let _serialized = cmdr_index::testing::host::test_lock();
    let data = TestDir::new("about-digest-app-data");
    let (_index, _installed) = cmdr_index::Index::builder().data_dir(&*data).install_for_test();
    let fx = Fixture::new(&data);
    let home = fx.dir(ROOT_ID, "home");
    let library = fx.dir(home, "Library");
    let support = fx.dir(library, "Application Support");
    let caches = fx.dir(library, "Caches");
    let containers = fx.dir(library, "Containers");
    let by_id = fx.dir(support, "com.example.tessera");
    let by_name = fx.dir(support, "Tessera");
    let cache = fx.dir(caches, "com.example.tessera");
    let other_app = fx.dir(caches, "com.example.other");
    fx.dir(containers, "com.example.tessera.ShareExtension");
    fx.listed(&[
        ROOT_ID, home, library, support, caches, containers, by_id, by_name, cache, other_app,
    ]);
    fx.size(by_id, 2_000_000_000, true);
    fx.size(cache, 300_000_000, false);
    fx.size(by_name, 9_000_000_000, true);

    let home_path = format!("{ROOT}/home");
    let Fact::Known(data) = app_data_fact(Some("com.example.tessera"), &home_path, &test_volume_id(VOLUME)) else {
        panic!("three places were looked in");
    };
    let found: Vec<(&str, OwnerPlace)> = data
        .folders
        .iter()
        .map(|folder| (folder.name.as_str(), folder.place))
        .collect();
    assert_eq!(
        found,
        [
            ("com.example.tessera", OwnerPlace::ApplicationSupport),
            ("com.example.tessera", OwnerPlace::Caches),
            ("com.example.tessera.ShareExtension", OwnerPlace::Containers),
        ],
        "found by id, biggest first; `Tessera` by name and another app's cache stay out"
    );
    assert_eq!(data.total_bytes, 2_300_000_000);
    assert!(
        data.total_is_lower_bound,
        "a lower-bound cache and unlisted places say \"at least\""
    );
    assert!(data.not_looked_in.contains(&OwnerPlace::GroupContainers));
    assert!(!data.not_looked_in.contains(&OwnerPlace::Caches));
}

#[test]
fn with_no_library_in_the_index_cmdr_cant_tell_what_an_app_leaves() {
    let _serialized = cmdr_index::testing::host::test_lock();
    let data = TestDir::new("about-digest-no-library");
    let (_index, _installed) = cmdr_index::Index::builder().data_dir(&*data).install_for_test();
    let fx = Fixture::new(&data);
    fx.listed(&[ROOT_ID]);
    assert_eq!(
        app_data_fact(
            Some("com.example.tessera"),
            &format!("{ROOT}/home"),
            &test_volume_id(VOLUME)
        ),
        Fact::unknown(UnknownWhy::NotIndexed)
    );
    assert_eq!(
        app_data_fact(None, &format!("{ROOT}/home"), &test_volume_id(VOLUME)),
        Fact::unknown(UnknownWhy::NoRecord)
    );
}

/// ❗ A batch of folder sizes the index couldn't read says so for each folder, ❌
/// never `NotIndexed` (which says the index hasn't reached them yet).
#[test]
fn a_size_batch_the_index_couldnt_read_is_unparseable_never_not_indexed() {
    let failed = stats_or_why(Err(()), 2);
    assert_eq!(failed.len(), 2);
    for stats in failed {
        assert_eq!(folder_size(stats, "/x", &[]), Fact::unknown(UnknownWhy::Unparseable));
    }
    let read = stats_or_why(Ok(vec![None]), 1);
    assert_eq!(
        folder_size(read.into_iter().next().expect("one"), "/x", &[]),
        Fact::unknown(UnknownWhy::NotIndexed),
        "a folder the index hasn't listed is not indexed"
    );
}

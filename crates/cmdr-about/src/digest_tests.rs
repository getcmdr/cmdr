use super::*;
use crate::test_support::{text, total};

const HOME: &str = "/Users/jane";

fn child(name: &str, is_folder: bool, size: Option<u64>) -> SizedChild {
    SizedChild {
        name: text(name),
        path: format!("/Users/jane/project/{name}"),
        is_folder,
        size: size.map_or(Fact::unknown(UnknownWhy::NotIndexed), |bytes| {
            Fact::Known(total(bytes, SizeCoverage::Exact))
        }),
    }
}

fn names(children: &[SizedChild]) -> Vec<&str> {
    children.iter().map(|child| child.name.as_str()).collect()
}

fn listed(digest: &FolderDigest) -> &Children {
    digest.children.known().expect("the index listed the folder")
}

fn no_files() -> Fact<Vec<SizedChild>> {
    Fact::unknown(UnknownWhy::NotIndexed)
}

fn no_share() -> Fact<ByteShare> {
    Fact::unknown(UnknownWhy::NotIndexed)
}

// ── The digest ──────────────────────────────────────────────────────────────

#[test]
fn the_biggest_children_lead_and_one_with_no_size_comes_last() {
    let mut children: Vec<SizedChild> = (0..10)
        .map(|n| child(&format!("file-{n}.txt"), false, Some(n * 1_000)))
        .collect();
    children.push(child("unsized", true, None));
    children.push(child("huge", true, Some(5_000_000)));
    let digest = FolderDigest::of(
        Fact::Known(children),
        no_files(),
        no_share(),
        Fact::Known(None),
        FolderClass::Plain,
    );

    assert_eq!(listed(&digest).count, 12);
    assert_eq!(listed(&digest).biggest.len(), SHOWN_CHILDREN);
    assert_eq!(
        names(&listed(&digest).biggest)[..3],
        ["huge", "file-9.txt", "file-8.txt"]
    );
    assert!(!names(&listed(&digest).biggest).contains(&"unsized"));
}

#[test]
fn an_unsized_child_still_shows_when_there_is_room() {
    let digest = FolderDigest::of(
        Fact::Known(vec![child("a", true, None), child("b.txt", false, Some(10))]),
        no_files(),
        no_share(),
        Fact::Known(None),
        FolderClass::Plain,
    );
    assert_eq!(names(&listed(&digest).biggest), ["b.txt", "a"]);
}

#[test]
fn an_empty_folder_says_so_with_zero_children() {
    let digest = FolderDigest::of(
        Fact::Known(Vec::new()),
        Fact::Known(Vec::new()),
        no_share(),
        Fact::Known(None),
        FolderClass::Plain,
    );
    assert_eq!(listed(&digest).count, 0);
    assert!(listed(&digest).biggest.is_empty());
    assert!(listed(&digest).kind_mix.is_empty());
}

#[test]
fn the_largest_files_keep_their_coverage_and_are_cut_to_the_shown_few() {
    let files: Vec<SizedChild> = (0..12)
        .map(|n| child(&format!("deep-{n}.mov"), false, Some(n * 10)))
        .collect();
    let digest = FolderDigest::of(
        Fact::Known(Vec::new()),
        Fact::Known(files),
        no_share(),
        Fact::Known(None),
        FolderClass::Plain,
    );
    let largest = digest.largest_files.known().expect("known");
    assert_eq!(largest.len(), SHOWN_CHILDREN);
    assert_eq!(largest[0].name.as_str(), "deep-11.mov");

    let unloaded = FolderDigest::of(
        Fact::Known(Vec::new()),
        no_files(),
        no_share(),
        Fact::Known(None),
        FolderClass::Plain,
    );
    assert_eq!(unloaded.largest_files, Fact::unknown(UnknownWhy::NotIndexed));
}

#[test]
fn the_kind_mix_counts_every_child_most_common_first() {
    let children = vec![
        child("a.jpg", false, Some(1)),
        child("b.HEIC", false, Some(1)),
        child("c.jpg", false, Some(1)),
        child("notes.md", false, Some(1)),
        child("src", true, None),
        child("main.rs", false, Some(1)),
    ];
    let digest = FolderDigest::of(
        Fact::Known(children),
        no_files(),
        no_share(),
        Fact::Known(None),
        FolderClass::Plain,
    );
    assert_eq!(
        listed(&digest).kind_mix,
        [
            KindCount {
                kind: ChildKind::Image,
                count: 3
            },
            KindCount {
                kind: ChildKind::Folder,
                count: 1
            },
            KindCount {
                kind: ChildKind::Document,
                count: 1
            },
            KindCount {
                kind: ChildKind::Code,
                count: 1
            },
        ]
    );
}

#[test]
fn a_childs_kind_comes_from_its_name_alone() {
    let cases = [
        ("Holiday.MOV", false, ChildKind::Video),
        ("song.flac", false, ChildKind::Audio),
        ("report.pdf", false, ChildKind::Document),
        ("budget.numbers", false, ChildKind::Document),
        ("backup.zip", false, ChildKind::Archive),
        ("Tool.dmg", false, ChildKind::Archive),
        ("index.ts", false, ChildKind::Code),
        ("run.sh", false, ChildKind::Code),
        ("libfoo.dylib", false, ChildKind::App),
        ("Makefile", false, ChildKind::Other),
        (".env", false, ChildKind::Other),
        ("Font.ttf", false, ChildKind::Other),
        ("Safari.app", true, ChildKind::App),
        ("photos.2024", true, ChildKind::Folder),
    ];
    for (name, is_folder, kind) in cases {
        assert_eq!(ChildKind::of_name(name, is_folder), kind, "{name}");
    }
}

#[test]
fn an_unlisted_folder_keeps_its_class_and_says_why_its_children_are_unknown() {
    let digest = FolderDigest::of(
        Fact::unknown(UnknownWhy::NotIndexed),
        no_files(),
        no_share(),
        Fact::Known(None),
        FolderClass::Dependencies,
    );
    assert_eq!(digest.children, Fact::unknown(UnknownWhy::NotIndexed));
    assert_eq!(
        digest.class,
        FolderClass::Dependencies,
        "the name says it whatever the index knows"
    );
}

// ── The folder's class ──────────────────────────────────────────────────────

#[test]
fn a_telling_name_is_enough_wherever_it_sits() {
    let nothing_beside = |_: &str| false;
    assert_eq!(
        FolderClass::of("node_modules", &nothing_beside),
        FolderClass::Dependencies
    );
    assert_eq!(FolderClass::of(".git", &nothing_beside), FolderClass::VersionControl);
    assert_eq!(FolderClass::of("__pycache__", &nothing_beside), FolderClass::Cache);
    assert_eq!(FolderClass::of(".next", &nothing_beside), FolderClass::BuildOutput);
    assert_eq!(FolderClass::of("Photos", &nothing_beside), FolderClass::Plain);
}

/// A person names their own folders `build` and `target` too, and "a build tool
/// makes it again" about one of those invites deleting the person's work.
#[test]
fn a_common_name_is_build_output_only_beside_its_tools_project_file() {
    let nothing_beside = |_: &str| false;
    assert_eq!(FolderClass::of("build", &nothing_beside), FolderClass::Plain);
    assert_eq!(FolderClass::of("target", &nothing_beside), FolderClass::Plain);
    assert_eq!(FolderClass::of("venv", &nothing_beside), FolderClass::Plain);

    let cargo = |name: &str| name == "Cargo.toml";
    assert_eq!(FolderClass::of("target", &cargo), FolderClass::BuildOutput);
    // A Rust project's `dist` is nobody's output Cmdr knows of.
    assert_eq!(FolderClass::of("dist", &cargo), FolderClass::Plain);

    let node = |name: &str| name == "package.json";
    assert_eq!(FolderClass::of("dist", &node), FolderClass::BuildOutput);
    assert_eq!(FolderClass::of("Build", &node), FolderClass::BuildOutput);

    let python = |name: &str| name == "requirements.txt";
    assert_eq!(FolderClass::of(".venv", &python), FolderClass::Dependencies);
}

#[test]
fn a_telling_name_never_asks_about_its_neighbors() {
    let asked = std::cell::Cell::new(false);
    let beside = |_: &str| {
        asked.set(true);
        false
    };
    FolderClass::of("node_modules", &beside);
    FolderClass::of("Photos", &beside);
    assert!(!asked.get(), "only a name that needs a marker looks for one");
}

// ── Untouched for a year ────────────────────────────────────────────────────

#[test]
fn the_untouched_share_is_of_the_folders_own_total() {
    let folder = Fact::Known(total(1_000, SizeCoverage::Exact));
    assert_eq!(
        ByteShare::unchanged(400, true, &folder),
        Fact::Known(ByteShare {
            bytes: 400,
            of: 1_000,
            at_least: false
        })
    );
    // Only the largest untouched files were counted: at least that share.
    assert_eq!(
        ByteShare::unchanged(400, false, &folder)
            .known()
            .map(|share| share.at_least),
        Some(true)
    );
    // The index read a moment apart never makes it more than the whole.
    assert_eq!(
        ByteShare::unchanged(5_000, true, &folder)
            .known()
            .map(|share| share.bytes),
        Some(1_000)
    );
    // A stale but complete total still holds one.
    let stale = Fact::Known(total(1_000, SizeCoverage::ExactButStale));
    assert!(ByteShare::unchanged(1, true, &stale).known().is_some());
}

#[test]
fn a_partly_indexed_folder_has_no_honest_share() {
    let partial = Fact::Known(total(1_000, SizeCoverage::LowerBound));
    assert_eq!(
        ByteShare::unchanged(400, true, &partial),
        Fact::unknown(UnknownWhy::NotIndexed)
    );
    assert_eq!(
        ByteShare::unchanged(400, true, &Fact::unknown(UnknownWhy::TimedOut)),
        Fact::unknown(UnknownWhy::TimedOut)
    );
}

// ── An app's data in the Library ────────────────────────────────────────────

fn library(place: &str, name: &str) -> String {
    format!("{HOME}/Library/{place}/{name}")
}

#[test]
fn an_apps_library_folders_are_found_by_its_id() {
    let id = "com.tinyspeck.slackmacgap";
    let cases = [
        (library("Application Support", id), Some(OwnerPlace::ApplicationSupport)),
        (library("Containers", id), Some(OwnerPlace::Containers)),
        (
            library("Containers", "COM.TINYSPECK.SLACKMACGAP"),
            Some(OwnerPlace::Containers),
        ),
        // An extension's container is the app's own.
        (
            library("Containers", "com.tinyspeck.slackmacgap.Share"),
            Some(OwnerPlace::Containers),
        ),
        (library("Caches", id), Some(OwnerPlace::Caches)),
        (library("HTTPStorages", id), Some(OwnerPlace::WebData)),
        (
            library("Saved Application State", "com.tinyspeck.slackmacgap.savedState"),
            Some(OwnerPlace::SavedState),
        ),
        (library("Logs", id), Some(OwnerPlace::Logs)),
        (
            library("Group Containers", "BQR82RBBHL.com.tinyspeck.slackmacgap"),
            Some(OwnerPlace::GroupContainers),
        ),
    ];
    for (path, place) in cases {
        assert_eq!(app_data_place(&path, HOME, id), place, "{path}");
    }
}

#[test]
fn a_name_match_a_vendors_shared_group_or_another_app_is_never_counted() {
    let id = "com.tinyspeck.slackmacgap";
    let never = [
        // By name alone: a guess, not what removing the app leaves.
        library("Application Support", "Slack"),
        // The vendor's shared group: other apps may live off it.
        library("Group Containers", "BQR82RBBHL.com.tinyspeck"),
        // Another app whose id merely starts the same.
        library("Containers", "com.tinyspeck.slackmacgapx"),
        // Preferences are a file of settings, not a folder of data.
        library("Preferences", "com.tinyspeck.slackmacgap.plist"),
        // Outside the Library places, and outside home.
        format!("{HOME}/Documents/{id}"),
        format!("/Library/Application Support/{id}"),
    ];
    for path in never {
        assert_eq!(app_data_place(&path, HOME, id), None, "{path}");
    }
}

fn folder(name: &str, size: Fact<RecursiveSize>) -> LibraryFolder {
    LibraryFolder {
        name: text(name),
        path: library("Application Support", name),
        place: OwnerPlace::ApplicationSupport,
        size,
    }
}

#[test]
fn the_apps_data_adds_up_biggest_first() {
    let data = AppData::of(
        vec![
            folder("small", Fact::Known(total(100, SizeCoverage::Exact))),
            folder("big", Fact::Known(total(2_000, SizeCoverage::Exact))),
        ],
        Vec::new(),
    );
    let data = data.known().expect("every place was looked in");
    assert_eq!(data.folders[0].name.as_str(), "big");
    assert_eq!(data.total_bytes, 2_100);
    assert!(!data.total_is_lower_bound);
}

#[test]
fn a_place_not_looked_in_or_a_partial_size_makes_the_total_a_lower_bound() {
    let unlooked = AppData::of(
        vec![folder("a", Fact::Known(total(100, SizeCoverage::Exact)))],
        vec![OwnerPlace::Caches],
    );
    assert!(unlooked.known().expect("known").total_is_lower_bound);

    let partial = AppData::of(
        vec![folder("a", Fact::Known(total(100, SizeCoverage::LowerBound)))],
        Vec::new(),
    );
    assert!(partial.known().expect("known").total_is_lower_bound);

    let no_size = AppData::of(vec![folder("a", Fact::unknown(UnknownWhy::NotIndexed))], Vec::new());
    let no_size = no_size.known().expect("known");
    assert_eq!(no_size.total_bytes, 0);
    assert!(
        no_size.total_is_lower_bound,
        "a folder of unknown size is never counted as zero"
    );
}

#[test]
fn no_folders_where_every_place_was_looked_in_is_a_real_answer() {
    let none = AppData::of(Vec::new(), Vec::new());
    let none = none.known().expect("known");
    assert!(none.folders.is_empty());
    assert!(!none.total_is_lower_bound);
}

#[test]
fn with_no_place_looked_in_cmdr_cant_tell() {
    let places: Vec<OwnerPlace> = APP_DATA_PLACES.iter().map(|(_, place)| *place).collect();
    assert_eq!(AppData::of(Vec::new(), places), Fact::unknown(UnknownWhy::NotIndexed));
}

// ── The main kinds ──────────────────────────────────────────────────────────

const GB: u64 = 1_000_000_000;

/// The main kinds of a folder the index listed whole, holding `files`.
fn main_kinds(files: &[(&str, Option<u64>)]) -> Fact<Option<MainKinds>> {
    main_kinds_of(SizeCoverage::Exact, files)
}

fn main_kinds_of(coverage: SizeCoverage, files: &[(&str, Option<u64>)]) -> Fact<Option<MainKinds>> {
    let bytes = files.iter().filter_map(|(_, bytes)| *bytes).sum();
    MainKinds::of(&Fact::Known(total(bytes, coverage)), |add| {
        for (name, bytes) in files {
            add(name, false, *bytes);
        }
        Ok(())
    })
}

/// The main kinds of a folder the index listed whole, holding `packages`, each handed over
/// as one file in it.
fn main_kinds_of_packages(packages: &[(&str, u64)]) -> Fact<Option<MainKinds>> {
    let bytes = packages.iter().map(|(_, bytes)| bytes).sum();
    MainKinds::of(&Fact::Known(total(bytes, SizeCoverage::Exact)), |add| {
        for (name, bytes) in packages {
            add(name, true, Some(*bytes));
        }
        Ok(())
    })
}

fn named(kinds: &[ChildKind], bytes: u64) -> Fact<Option<MainKinds>> {
    Fact::Known(Some(MainKinds {
        kinds: kinds.to_vec(),
        bytes,
        at_least: false,
    }))
}

/// A package is one thing of one kind, whatever its files are. Each of the ones macOS shows
/// as one item has a kind a line can name, in any case.
#[test]
fn a_package_counts_as_what_it_is() {
    let kinds = [
        ("Safari.app", ChildKind::App),
        ("Share.appex", ChildKind::App),
        ("Printer.bundle", ChildKind::App),
        ("Synth.component", ChildKind::App),
        ("Engine.framework", ChildKind::App),
        ("Driver.kext", ChildKind::App),
        ("Notes.mdimporter", ChildKind::App),
        ("Flash.plugin", ChildKind::App),
        ("Sound.prefPane", ChildKind::App),
        ("Preview.qlgenerator", ChildKind::App),
        ("Waves.saver", ChildKind::App),
        ("Clock.wdgt", ChildKind::App),
        ("Photos Library.photoslibrary", ChildKind::Image),
        ("OLD.PHOTOSLIBRARY", ChildKind::Image),
        ("Installer.pkg", ChildKind::Archive),
        ("Letter.rtfd", ChildKind::Document),
        ("Editor.xcodeproj", ChildKind::Code),
        ("Editor.xcworkspace", ChildKind::Code),
    ];
    for (name, kind) in kinds {
        assert_eq!(main_kinds_of_packages(&[(name, GB)]), named(&[kind], GB), "{name}");
    }
}

#[test]
fn one_kind_that_holds_most_of_the_bytes_is_named_alone_with_its_own_size() {
    // Exactly 70% is most of it.
    let files = [
        ("a.jpg", Some(4 * GB)),
        ("b.HEIC", Some(3 * GB)),
        ("clip.mov", Some(2 * GB)),
        ("notes.md", Some(GB)),
    ];
    assert_eq!(main_kinds(&files), named(&[ChildKind::Image], 7 * GB));
}

#[test]
fn the_fewest_kinds_that_reach_most_are_named_biggest_first_with_their_size_together() {
    let two = [
        ("a.jpg", Some(3 * GB)),
        ("clip.mov", Some(5 * GB)),
        ("notes.md", Some(GB)),
        ("song.flac", Some(GB)),
    ];
    assert_eq!(main_kinds(&two), named(&[ChildKind::Video, ChildKind::Image], 8 * GB));

    let three = [
        ("a.jpg", Some(25)),
        ("clip.mov", Some(30)),
        ("backup.zip", Some(20)),
        ("notes.md", Some(13)),
        ("song.flac", Some(12)),
    ];
    assert_eq!(
        main_kinds(&three),
        named(&[ChildKind::Video, ChildKind::Image, ChildKind::Archive], 75)
    );
}

#[test]
fn three_kinds_short_of_most_are_a_mix_with_the_whole_size() {
    let files = [
        ("a.jpg", Some(24)),
        ("clip.mov", Some(23)),
        ("backup.zip", Some(22)),
        ("notes.md", Some(16)),
        ("song.flac", Some(15)),
    ];
    assert_eq!(main_kinds(&files), named(&[], 100));
}

/// Two kinds of one size keep their order between two reads: more files first, then
/// the order the kinds are declared in.
#[test]
fn kinds_of_one_size_never_swap() {
    let files = [("a.jpg", Some(50)), ("b.md", Some(25)), ("c.md", Some(25))];
    assert_eq!(main_kinds(&files), named(&[ChildKind::Document, ChildKind::Image], 100));
    let alike = [("b.md", Some(50)), ("a.jpg", Some(50))];
    assert_eq!(main_kinds(&alike), named(&[ChildKind::Image, ChildKind::Document], 100));
}

/// "Mostly other files" says nothing. Files of no kind Cmdr names count toward the
/// whole and are never named, even where they come between two named kinds.
#[test]
fn files_of_no_named_kind_count_toward_the_whole_and_are_never_named() {
    let between = [("clip.mov", Some(45)), ("model.blend", Some(28)), ("a.jpg", Some(27))];
    assert_eq!(main_kinds(&between), named(&[ChildKind::Video, ChildKind::Image], 72));

    let too_many = [("clip.mov", Some(50)), ("model.blend", Some(50))];
    assert_eq!(main_kinds(&too_many), named(&[], 100));

    // One 38 GB `.blend` isn't a mix, and there's no word for what it is.
    let nearly_all = [("clip.mov", Some(30)), ("model.blend", Some(70))];
    assert_eq!(main_kinds(&nearly_all), Fact::Known(None));
}

#[test]
fn a_folder_with_no_bytes_has_nothing_to_say() {
    assert_eq!(main_kinds(&[]), Fact::Known(None));
    assert_eq!(main_kinds(&[("empty.jpg", Some(0))]), Fact::Known(None));
}

#[test]
fn a_size_that_may_be_bigger_says_at_least() {
    let at_least = |fact: Fact<Option<MainKinds>>| fact.known().cloned().flatten().map(|kinds| kinds.at_least);
    let photo = [("a.jpg", Some(GB))];
    assert_eq!(at_least(main_kinds(&photo)), Some(false));
    assert_eq!(
        at_least(main_kinds_of(SizeCoverage::ExactButStale, &photo)),
        Some(false)
    );
    assert_eq!(at_least(main_kinds_of(SizeCoverage::LowerBound, &photo)), Some(true));
    // A file the index holds without a size.
    assert_eq!(
        at_least(main_kinds(&[("a.jpg", Some(GB)), ("b.jpg", None)])),
        Some(true)
    );
}

/// ❗ No bytes counted where some may be missing is "can't tell", ❌ never "nothing".
#[test]
fn no_bytes_in_a_folder_the_index_doesnt_know_whole_is_cant_tell() {
    let cant_tell = Fact::unknown(UnknownWhy::NotIndexed);
    assert_eq!(main_kinds_of(SizeCoverage::LowerBound, &[]), cant_tell);
    assert_eq!(main_kinds(&[("a.jpg", None)]), cant_tell);
}

/// ❗ A read that stopped short names nothing: the files it got to are whichever
/// folder came first.
#[test]
fn a_read_that_stopped_short_says_why_and_names_nothing() {
    let folder = Fact::Known(total(GB, SizeCoverage::Exact));
    for why in [UnknownWhy::TimedOut, UnknownWhy::TooManyFiles] {
        let stopped = MainKinds::of(&folder, |add| {
            add("a.jpg", false, Some(GB));
            Err(why)
        });
        assert_eq!(stopped, Fact::unknown(why));
    }
}

#[test]
fn without_the_folders_own_size_nothing_is_read() {
    let unsized_folder: Fact<RecursiveSize> = Fact::unknown(UnknownWhy::NotIndexed);
    let kinds = MainKinds::of(&unsized_folder, |_| panic!("nothing to hold the files against"));
    assert_eq!(kinds, Fact::unknown(UnknownWhy::NotIndexed));
}

/// Sizes the store clamped (`i64::MAX`) add up without wrapping round to a small one.
#[test]
fn absurd_sizes_never_wrap() {
    let huge = Some(u64::MAX);
    let files = [("a.jpg", huge), ("b.jpg", huge), ("c.mov", Some(1))];
    let kinds = MainKinds::of(&Fact::Known(total(u64::MAX, SizeCoverage::Exact)), |add| {
        files.iter().for_each(|(name, bytes)| add(name, false, *bytes));
        Ok(())
    });
    assert_eq!(kinds, named(&[ChildKind::Image], u64::MAX));
}

#[test]
fn the_digest_keeps_nothing_to_say_apart_from_cant_tell() {
    let digest = |main_kinds| {
        FolderDigest::of(
            Fact::Known(Vec::new()),
            no_files(),
            no_share(),
            main_kinds,
            FolderClass::Plain,
        )
        .main_kinds
    };
    let kinds = MainKinds {
        kinds: vec![ChildKind::Image],
        bytes: GB,
        at_least: false,
    };
    assert_eq!(digest(Fact::Known(None)), None);
    assert_eq!(digest(Fact::Known(Some(kinds.clone()))), Some(Fact::Known(kinds)));
    assert_eq!(
        digest(Fact::unknown(UnknownWhy::TimedOut)),
        Some(Fact::unknown(UnknownWhy::TimedOut))
    );
}

/// A card stored with a message before the digest had main kinds still reads back.
#[test]
fn a_digest_stored_without_main_kinds_reads_back() {
    let digest = FolderDigest::of(
        Fact::Known(Vec::new()),
        no_files(),
        no_share(),
        Fact::Known(None),
        FolderClass::Plain,
    );
    let mut stored = serde_json::to_value(&digest).expect("a digest serializes");
    stored.as_object_mut().expect("an object").remove("mainKinds");
    let read: FolderDigest = serde_json::from_value(stored).expect("it reads");
    assert_eq!(read, digest);
}

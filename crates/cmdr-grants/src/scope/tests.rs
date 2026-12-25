use std::collections::BTreeSet;

use super::*;
use crate::fixtures::{grant, strong, volume_id};
use crate::grant::Until;
use crate::identity::AgentKey;
use crate::limits::GrantLimits;
use crate::path::PathRefused;
use crate::time::UnixMillis;

const HOME: &str = "/Users/test_user_1";

struct FakeNever;

impl NeverGrantable for FakeNever {
    fn never_grantable(&self, place: &PlaceFacts) -> Option<NeverKind> {
        let path = place.path.as_path();
        let has = |name: &str| path.components().any(|c| c.as_os_str() == name);
        if has(".ssh") {
            Some(NeverKind::Credentials)
        } else if has("Messages") {
            Some(NeverKind::MessageStore)
        } else {
            None
        }
    }
}

fn native(path: &str) -> PhysicalPath {
    PhysicalPath::new(path).unwrap()
}

fn boot(path: &str) -> PlaceFacts {
    PlaceFacts {
        volume: volume_id("boot-vol"),
        path: native(path),
    }
}

fn on(volume: &str, path: &str) -> PlaceFacts {
    PlaceFacts {
        volume: volume_id(volume),
        path: native(path),
    }
}

fn host_at(
    home: &str,
    folding: Folding,
    carve_outs: &[&str],
    cloud: &[&str],
    volumes: Vec<MountedVolume>,
) -> Result<HostPlaces, HostFactsRefused> {
    let under_home = |name: &str| native(&format!("{home}/{name}"));
    let row = |folder, names: &[&str]| LentAnchors {
        folder,
        paths: names.iter().map(|name| under_home(name)).collect(),
    };
    HostPlaces::new(
        BootVolume {
            id: volume_id("boot-vol"),
            folding,
        },
        native(home),
        vec![
            row(LentFolder::Desktop, &["Desktop"]),
            row(LentFolder::Documents, &["Documents"]),
            row(LentFolder::Downloads, &["Downloads"]),
            row(LentFolder::Media, &["Pictures", "Movies", "Music"]),
            row(LentFolder::Cloud, cloud),
        ],
        carve_outs.iter().map(|name| under_home(name)).collect(),
        volumes,
    )
}

const CLOUD: [&str; 2] = [
    "Library/Mobile Documents/com~apple~CloudDocs",
    "Library/CloudStorage/TestDrive",
];

fn world(volumes: Vec<MountedVolume>) -> Arc<HostPlaces> {
    Arc::new(host_at(HOME, Folding::Folded, &["Library", ".Trash"], &CLOUD, volumes).unwrap())
}

fn mounted(id: &str, class: MountedClass, root: &str) -> MountedVolume {
    MountedVolume {
        id: volume_id(id),
        class,
        folding: Folding::Folded,
        root: native(root),
    }
}

fn two_drives_a_share_a_server_and_a_phone() -> Vec<MountedVolume> {
    vec![
        mounted("drive-a", MountedClass::External, "/Volumes/A"),
        mounted("drive-b", MountedClass::External, "/Volumes/B"),
        mounted("share-1", MountedClass::Network, &format!("{HOME}/mnt/nas")),
        mounted("server-1", MountedClass::SavedServer, "/"),
        mounted("phone-1", MountedClass::Device, "/"),
    ]
}

fn broad(home: HomeRow, extra: impl FnOnce(&mut BroadPlaces)) -> Allowance {
    let mut places = BroadPlaces {
        home,
        ..BroadPlaces::NONE
    };
    extra(&mut places);
    Allowance {
        places: GrantPlaces::Broad { places },
        contents: true,
    }
}

fn all_lent() -> BTreeSet<LentFolder> {
    LentFolder::ALL.into_iter().collect()
}

fn scope(allowance: Allowance, host: Arc<HostPlaces>) -> ResolvedScope {
    let mut one = grant(&strong("a"), Until::Forever);
    one.allowance = allowance;
    ResolvedScope::for_grant(&one, &GrantLimits::default(), host, Arc::new(FakeNever))
}

fn home_scope(lent: &[LentFolder]) -> ResolvedScope {
    scope(
        broad(
            HomeRow::On {
                lent: lent.iter().copied().collect(),
            },
            |_| {},
        ),
        world(two_drives_a_share_a_server_and_a_phone()),
    )
}

fn picked(volume: &str, path: &str) -> Allowance {
    Allowance {
        places: GrantPlaces::Picked {
            folders: vec![PickedFolder {
                volume: volume_id(volume),
                path: native(path),
            }],
        },
        contents: false,
    }
}

fn inside(scope: &ResolvedScope, place: &PlaceFacts) -> bool {
    matches!(scope.contains(place), Containment::Inside(_))
}

#[test]
fn home_holds_its_children_and_nothing_beside_it() {
    let s = home_scope(&[]);
    assert_eq!(s.contains(&boot(HOME)), Containment::Inside(LentClass::NotLent));
    assert_eq!(
        s.contains(&boot(&format!("{HOME}/Projects/x.txt"))),
        Containment::Inside(LentClass::NotLent)
    );
    assert_eq!(s.contains(&boot("/Users/test_user_2/x")), Containment::Outside);
    assert_eq!(s.contains(&boot("/tmp/x")), Containment::Outside);
    assert_eq!(s.contains(&boot("/")), Containment::Outside);
}

#[test]
fn a_sibling_prefix_name_is_another_place() {
    let s = home_scope(&[]);
    assert_eq!(s.contains(&boot("/Users/test_user_10/x")), Containment::Outside);
    assert_eq!(s.contains(&boot("/Users/test_user_1x")), Containment::Outside);
}

#[test]
fn a_case_variant_and_an_nfd_variant_are_the_same_place_on_a_folding_volume() {
    let s = home_scope(&[]);
    assert!(inside(&s, &boot("/users/TEST_USER_1/Projects")));
    let host = host_at("/Users/Caf\u{e9}", Folding::Folded, &[], &[], vec![]).unwrap();
    let s = scope(
        broad(
            HomeRow::On {
                lent: Default::default(),
            },
            |_| {},
        ),
        Arc::new(host),
    );
    assert!(
        inside(&s, &boot("/Users/Cafe\u{301}/x")),
        "NFD spelling of the composed name"
    );
}

#[test]
fn a_case_sensitive_volume_keeps_two_cases_two_places() {
    let host = host_at(HOME, Folding::Exact, &["Library", ".Trash"], &CLOUD, vec![]).unwrap();
    let s = scope(
        broad(
            HomeRow::On {
                lent: Default::default(),
            },
            |_| {},
        ),
        Arc::new(host),
    );
    assert!(inside(&s, &boot(&format!("{HOME}/x"))));
    assert_eq!(s.contains(&boot("/users/test_user_1/x")), Containment::Outside);
}

#[test]
fn the_data_volume_prefix_is_the_same_place_as_root() {
    let s = home_scope(&[]);
    assert!(inside(&s, &boot(&format!("/System/Volumes/Data{HOME}/Projects"))));
    assert_eq!(s.contains(&boot("/System/Volumes/Data/tmp")), Containment::Outside);
    // And the lent folders inside it are still carved out.
    assert_eq!(
        s.contains(&boot(&format!("/System/Volumes/Data{HOME}/Documents/x"))),
        Containment::Outside
    );
}

#[test]
fn a_mount_under_home_on_another_volume_is_not_inside_the_home_row() {
    let s = home_scope(&[]);
    // The share is mounted at ~/mnt/nas, but the physical place is on the share's volume.
    assert_eq!(
        s.contains(&on("share-1", &format!("{HOME}/mnt/nas/a"))),
        Containment::Outside
    );
    // With Network shares ticked it's inside, as a network share.
    let with_shares = scope(
        broad(
            HomeRow::On {
                lent: Default::default(),
            },
            |p| p.network_shares = true,
        ),
        world(two_drives_a_share_a_server_and_a_phone()),
    );
    assert_eq!(
        with_shares.contains(&on("share-1", &format!("{HOME}/mnt/nas/a"))),
        Containment::Inside(LentClass::Lent(LentPlace::Volume {
            id: volume_id("share-1")
        }))
    );
}

#[test]
fn an_unticked_lent_folder_is_carved_out_of_home_and_a_ticked_one_is_inside_with_its_class() {
    let without = home_scope(&[LentFolder::Desktop]);
    assert_eq!(
        without.contains(&boot(&format!("{HOME}/Documents"))),
        Containment::Outside
    );
    assert_eq!(
        without.contains(&boot(&format!("{HOME}/Documents/deep/x"))),
        Containment::Outside
    );
    assert_eq!(
        without.contains(&boot(&format!("{HOME}/Pictures/a.jpg"))),
        Containment::Outside
    );
    assert_eq!(
        without.contains(&boot(&format!("{HOME}/Desktop/x"))),
        Containment::Inside(LentClass::Lent(LentPlace::Folder {
            folder: LentFolder::Desktop
        }))
    );
    let all = home_scope(&LentFolder::ALL);
    assert_eq!(
        all.contains(&boot(&format!("{HOME}/Movies/a.mov"))),
        Containment::Inside(LentClass::Lent(LentPlace::Folder {
            folder: LentFolder::Media
        }))
    );
}

#[test]
fn library_and_trash_are_outside_the_home_row_even_with_everything_ticked() {
    let s = home_scope(&LentFolder::ALL);
    for outside in ["Library", "Library/Application Support/x", ".Trash", ".Trash/old.txt"] {
        assert_eq!(
            s.contains(&boot(&format!("{HOME}/{outside}"))),
            Containment::Outside,
            "{outside}"
        );
    }
}

#[test]
fn the_cloud_row_reaches_into_library_only_at_its_anchors() {
    let with_cloud = home_scope(&[LentFolder::Cloud]);
    let cloud = format!("{HOME}/Library/CloudStorage/TestDrive/doc.txt");
    assert_eq!(
        with_cloud.contains(&boot(&cloud)),
        Containment::Inside(LentClass::Lent(LentPlace::Folder {
            folder: LentFolder::Cloud
        }))
    );
    assert!(inside(
        &with_cloud,
        &boot(&format!("{HOME}/Library/Mobile Documents/com~apple~CloudDocs/a"))
    ));
    assert_eq!(
        with_cloud.contains(&boot(&format!("{HOME}/Library/CloudStorage/Other/x"))),
        Containment::Outside
    );
    assert_eq!(
        with_cloud.contains(&boot(&format!("{HOME}/Library/Preferences/x"))),
        Containment::Outside
    );
    let without_cloud = home_scope(&[]);
    assert_eq!(without_cloud.contains(&boot(&cloud)), Containment::Outside);
}

#[test]
fn a_never_grantable_name_is_never_inside_whatever_holds_it() {
    let s = home_scope(&LentFolder::ALL);
    assert_eq!(
        s.contains(&boot(&format!("{HOME}/.ssh/id_x"))),
        Containment::Never(NeverKind::Credentials)
    );
    assert_eq!(
        s.contains(&boot(&format!("{HOME}/Projects/Messages/x"))),
        Containment::Never(NeverKind::MessageStore)
    );
    let picked_scope = scope(picked("boot-vol", &format!("{HOME}/Projects")), world(vec![]));
    assert_eq!(
        picked_scope.contains(&boot(&format!("{HOME}/Projects/.ssh/config"))),
        Containment::Never(NeverKind::Credentials)
    );
    // The answer is about the name, so it's the same inside or outside the scope.
    assert_eq!(
        s.contains(&boot("/tmp/.ssh/x")),
        Containment::Never(NeverKind::Credentials)
    );
}

#[test]
fn a_class_row_covers_every_mounted_volume_of_its_class_and_none_of_the_others() {
    let s = scope(
        broad(HomeRow::Off, |p| p.external_drives = true),
        world(two_drives_a_share_a_server_and_a_phone()),
    );
    assert!(inside(&s, &on("drive-a", "/Volumes/A/x")));
    assert!(inside(&s, &on("drive-b", "/Volumes/B/y")));
    assert_eq!(
        s.contains(&on("share-1", &format!("{HOME}/mnt/nas/a"))),
        Containment::Outside
    );
    assert_eq!(s.contains(&on("server-1", "/a")), Containment::Outside);
    assert_eq!(s.contains(&on("phone-1", "/DCIM")), Containment::Outside);
    assert_eq!(s.contains(&boot(HOME)), Containment::Outside);
}

#[test]
fn every_class_row_reaches_its_own_volumes() {
    let s = scope(
        broad(HomeRow::Off, |p| {
            p.network_shares = true;
            p.saved_servers = true;
            p.devices = true;
        }),
        world(two_drives_a_share_a_server_and_a_phone()),
    );
    assert!(inside(&s, &on("share-1", &format!("{HOME}/mnt/nas/a"))));
    assert!(inside(&s, &on("server-1", "/a/b")));
    assert!(inside(&s, &on("phone-1", "/DCIM/x.jpg")));
    assert_eq!(s.contains(&on("drive-a", "/Volumes/A/x")), Containment::Outside);
}

#[test]
fn a_class_row_with_no_mounted_volume_contributes_nothing_never_everything() {
    let s = scope(broad(HomeRow::Off, |p| p.external_drives = true), world(vec![]));
    assert_eq!(s.contains(&on("drive-a", "/Volumes/A/x")), Containment::Outside);
    assert_eq!(s.contains(&boot("/")), Containment::Outside);
    assert_eq!(s.contains(&boot("/Volumes/A/x")), Containment::Outside);
}

#[test]
fn a_drive_plugged_in_later_counts_at_the_next_resolution() {
    let allowance = broad(HomeRow::Off, |p| p.external_drives = true);
    let before = scope(allowance.clone(), world(vec![]));
    let after = scope(
        allowance,
        world(vec![mounted("drive-a", MountedClass::External, "/Volumes/A")]),
    );
    assert!(!inside(&before, &on("drive-a", "/Volumes/A/x")));
    assert!(inside(&after, &on("drive-a", "/Volumes/A/x")));
}

#[test]
fn a_picked_folder_holds_its_children_on_its_own_volume() {
    let s = scope(
        picked("drive-a", "/Volumes/A/Photos"),
        world(two_drives_a_share_a_server_and_a_phone()),
    );
    assert_eq!(
        s.contains(&on("drive-a", "/Volumes/A/Photos/2024/x.jpg")),
        Containment::Inside(LentClass::Lent(LentPlace::Volume {
            id: volume_id("drive-a")
        }))
    );
    assert_eq!(s.contains(&on("drive-a", "/Volumes/A/Photos2")), Containment::Outside);
    assert_eq!(s.contains(&on("drive-a", "/Volumes/A")), Containment::Outside);
}

#[test]
fn a_picked_folder_on_drive_a_doesnt_hold_the_same_path_on_drive_b_at_the_same_mount_point() {
    // Drive B is now mounted where A was: same path text, another volume.
    let s = scope(
        picked("drive-a", "/Volumes/X/Photos"),
        world(vec![
            mounted("drive-a", MountedClass::External, "/Volumes/X"),
            mounted("drive-b", MountedClass::External, "/Volumes/X"),
        ]),
    );
    assert!(inside(&s, &on("drive-a", "/Volumes/X/Photos/a")));
    assert_eq!(s.contains(&on("drive-b", "/Volumes/X/Photos/a")), Containment::Outside);
}

#[test]
fn a_picked_folder_on_an_unmounted_volume_holds_nothing() {
    let s = scope(
        picked("drive-gone", "/Volumes/G/x"),
        world(two_drives_a_share_a_server_and_a_phone()),
    );
    assert_eq!(s.contains(&on("drive-gone", "/Volumes/G/x/a")), Containment::Outside);
}

#[test]
fn a_picked_folder_inside_a_lent_folder_carries_that_folders_class() {
    let s = scope(picked("boot-vol", &format!("{HOME}/Documents/Taxes")), world(vec![]));
    assert_eq!(
        s.contains(&boot(&format!("{HOME}/Documents/Taxes/2024.pdf"))),
        Containment::Inside(LentClass::Lent(LentPlace::Folder {
            folder: LentFolder::Documents
        }))
    );
    assert_eq!(
        s.contains(&boot(&format!("{HOME}/Documents/other"))),
        Containment::Outside
    );
}

#[test]
fn a_picked_folder_ordinary_home_ground_isnt_lent() {
    let s = scope(picked("boot-vol", &format!("{HOME}/Projects")), world(vec![]));
    assert_eq!(
        s.contains(&boot(&format!("{HOME}/Projects/a"))),
        Containment::Inside(LentClass::NotLent)
    );
}

#[test]
fn a_picked_folder_inside_library_is_inside_and_counts_as_lent_library() {
    let s = scope(
        picked("boot-vol", &format!("{HOME}/Library/Application Support/Test App")),
        world(vec![]),
    );
    assert_eq!(
        s.contains(&boot(&format!("{HOME}/Library/Application Support/Test App/x"))),
        Containment::Inside(LentClass::Lent(LentPlace::Library))
    );
    assert_eq!(
        s.contains(&boot(&format!("{HOME}/Library/Application Support/Other"))),
        Containment::Outside
    );
}

#[test]
fn the_home_row_alone_holds_no_lent_folder_no_carve_out_and_no_other_volume() {
    let s = scope(
        broad(HomeRow::On { lent: BTreeSet::new() }, |_| {}),
        world(two_drives_a_share_a_server_and_a_phone()),
    );
    assert_eq!(
        s.contains(&boot(&format!("{HOME}/Projects/a"))),
        Containment::Inside(LentClass::NotLent)
    );
    for outside in [
        "Desktop",
        "Documents/x",
        "Downloads",
        "Pictures",
        "Movies",
        "Music",
        "Library/Preferences",
        ".Trash",
        "Library/CloudStorage/TestDrive",
    ] {
        assert_eq!(
            s.contains(&boot(&format!("{HOME}/{outside}"))),
            Containment::Outside,
            "{outside}"
        );
    }
    for volume in [
        ("drive-a", "/Volumes/A/x"),
        ("share-1", "/a"),
        ("server-1", "/a"),
        ("phone-1", "/a"),
    ] {
        assert_eq!(s.contains(&on(volume.0, volume.1)), Containment::Outside, "{volume:?}");
    }
    assert_eq!(
        s.contains(&boot(&format!("{HOME}/.ssh/id"))),
        Containment::Never(NeverKind::Credentials)
    );
}

#[test]
fn contents_follow_the_grant_cut_to_policy() {
    let allowance = broad(
        HomeRow::On {
            lent: Default::default(),
        },
        |_| {},
    );
    let mut one = grant(&strong("a"), Until::Forever);
    one.allowance = allowance;
    let host = world(vec![]);
    let with = ResolvedScope::for_grant(&one, &GrantLimits::default(), host.clone(), Arc::new(FakeNever));
    assert!(with.contents());
    let policy = GrantLimits {
        contents_disabled: true,
        ..GrantLimits::default()
    };
    assert!(!ResolvedScope::for_grant(&one, &policy, host, Arc::new(FakeNever)).contents());
}

#[test]
fn a_policy_that_tightened_after_the_grant_was_made_still_bites() {
    let mut one = grant(&strong("a"), Until::Forever);
    one.allowance = broad(HomeRow::On { lent: all_lent() }, |p| p.external_drives = true);
    let limits = GrantLimits {
        allowed_rows: Some([crate::places::RowToken::Home].into()),
        ..GrantLimits::default()
    };
    let s = ResolvedScope::for_grant(
        &one,
        &limits,
        world(two_drives_a_share_a_server_and_a_phone()),
        Arc::new(FakeNever),
    );
    assert!(inside(&s, &boot(&format!("{HOME}/Projects"))));
    assert_eq!(
        s.contains(&boot(&format!("{HOME}/Documents"))),
        Containment::Outside,
        "the lent row was cut"
    );
    assert_eq!(
        s.contains(&on("drive-a", "/Volumes/A/x")),
        Containment::Outside,
        "the drives row was cut"
    );
}

#[test]
fn a_scope_leads_inside_through_the_folders_above_an_include_root() {
    let s = scope(picked("boot-vol", &format!("{HOME}/Projects/deep")), world(vec![]));
    assert!(s.leads_inside(&boot("/")));
    assert!(s.leads_inside(&boot("/Users")));
    assert!(s.leads_inside(&boot(HOME)));
    assert!(s.leads_inside(&boot(&format!("{HOME}/Projects"))));
    assert!(!s.leads_inside(&boot(&format!("{HOME}/Other"))));
    assert!(
        !s.leads_inside(&boot(&format!("{HOME}/Projects/deep"))),
        "an include root is inside, not on the way"
    );
    assert!(!s.leads_inside(&on("drive-a", "/Volumes")), "another volume");
}

/// Where a read of a whole volume starts: the roots no other one holds, and none that a rule or a protected name
/// takes back.
#[test]
fn the_roots_on_a_volume_are_the_outermost_ones_inside() {
    let paths = |s: &ResolvedScope, volume: &str| s.include_roots(&volume_id(volume));
    let none = Vec::<PathBuf>::new();
    let lent = home_scope(&[LentFolder::Documents, LentFolder::Cloud]);
    let cloud = CLOUD.map(|name| format!("{HOME}/{name}"));
    assert_eq!(
        paths(&lent, "boot-vol"),
        [HOME, &cloud[1], &cloud[0]].map(|at| boot(at).path.as_path().to_path_buf()),
        "Documents is in home already"
    );
    assert_eq!(paths(&lent, "drive-a"), none);
    assert_eq!(paths(&lent, "nobody"), none);
    let drives = scope(
        broad(HomeRow::Off, |rows| rows.external_drives = true),
        world(two_drives_a_share_a_server_and_a_phone()),
    );
    assert_eq!(paths(&drives, "drive-b"), [PathBuf::from("/Volumes/B")]);
    assert_eq!(paths(&drives, "boot-vol"), none);
    let protected = scope(picked("boot-vol", &format!("{HOME}/.ssh")), world(vec![]));
    assert_eq!(paths(&protected, "boot-vol"), none);
}

/// A sum over a folder speaks of everything below it.
#[test]
fn a_folder_above_one_left_out_is_told_from_one_that_holds_none() {
    let s = home_scope(&[LentFolder::Documents]);
    assert!(s.leaves_out_below(&boot(HOME)));
    assert!(
        s.leaves_out_below(&boot("/users")),
        "names fold as the volume folds them"
    );
    assert!(!s.leaves_out_below(&boot(&format!("{HOME}/Documents"))));
    assert!(
        !s.leaves_out_below(&boot(&format!("{HOME}/Desktop"))),
        "left out itself"
    );
    assert!(!s.leaves_out_below(&on("drive-a", "/")), "another volume");
}

/// Where a score made from what's below would speak of ground outside.
#[test]
fn the_folders_holding_ground_outside_are_the_ones_above_an_edge() {
    let paths = |s: &ResolvedScope, volume: &str| s.holding_ground_outside(&volume_id(volume));
    let at = |place: &str| boot(place).path.as_path().to_path_buf();
    let home = home_scope(&[LentFolder::Documents]);
    let holding = paths(&home, "boot-vol");
    assert!(holding.contains(&at(HOME)), "Desktop is left out of it: {holding:?}");
    assert!(holding.contains(&at("/Users")), "and it isn't inside itself");
    for whole in ["Documents", "Work", "Desktop"] {
        assert!(
            !holding.contains(&at(&format!("{HOME}/{whole}"))),
            "{whole} in {holding:?}"
        );
    }
    let one = scope(picked("boot-vol", &format!("{HOME}/Work/reports")), world(vec![]));
    let holding = paths(&one, "boot-vol");
    assert!(holding.contains(&at(&format!("{HOME}/Work"))), "{holding:?}");
    assert!(!holding.contains(&at(&format!("{HOME}/Work/reports"))), "{holding:?}");
    assert_eq!(paths(&one, "drive-a"), Vec::<PathBuf>::new());
}

/// A saved server is there to be connected before anything is mounted.
#[test]
fn a_volume_thats_away_is_covered_by_its_row_or_a_folder_picked_on_it() {
    let servers = scope(broad(HomeRow::Off, |rows| rows.saved_servers = true), world(vec![]));
    let away = |s: &ResolvedScope, volume: &str, class| s.covers_unmounted(&volume_id(volume), class, None);
    assert!(away(&servers, "server", MountedClass::SavedServer));
    for other in [MountedClass::External, MountedClass::Network, MountedClass::Device] {
        assert!(!away(&servers, "server", other), "{other:?}");
    }
    let one = scope(picked("server", "/srv"), world(vec![]));
    assert!(away(&one, "server", MountedClass::SavedServer));
    assert!(!away(&one, "another", MountedClass::SavedServer));
    let at = |place: &str| one.covers_unmounted(&volume_id("server"), MountedClass::SavedServer, Some(&native(place)));
    assert!(at("/srv") && at("/srv/x") && !at("/") && !at("/srv2") && !at("/srv/.ssh"));
    assert!(
        !inside(&one, &on("server", "/srv/x")),
        "no place is inside until it's there"
    );
}

#[test]
fn lent_class_per_place() {
    let host = world(two_drives_a_share_a_server_and_a_phone());
    let class = |p: PlaceFacts| host.lent_class(&p);
    assert_eq!(class(boot(&format!("{HOME}/Projects"))), LentClass::NotLent);
    assert_eq!(class(boot("/tmp")), LentClass::NotLent);
    assert_eq!(
        class(boot(&format!("{HOME}/Downloads/a.zip"))),
        LentClass::Lent(LentPlace::Folder {
            folder: LentFolder::Downloads
        })
    );
    assert_eq!(
        class(boot(&format!("{HOME}/Library/Messages"))),
        LentClass::Lent(LentPlace::Library)
    );
    assert_eq!(
        class(boot(&format!("{HOME}/.Trash/x"))),
        LentClass::Lent(LentPlace::Library)
    );
    assert_eq!(
        class(boot(&format!("{HOME}/Library/CloudStorage/TestDrive/x"))),
        LentClass::Lent(LentPlace::Folder {
            folder: LentFolder::Cloud
        }),
        "the deeper anchor wins over the Library carve-out"
    );
    assert_eq!(
        class(on("drive-a", "/Volumes/A/x")),
        LentClass::Lent(LentPlace::Volume {
            id: volume_id("drive-a")
        })
    );
    assert_eq!(
        class(on("unknown-vol", "/x")),
        LentClass::Lent(LentPlace::Volume {
            id: volume_id("unknown-vol")
        }),
        "a volume the host doesn't know is lent as itself"
    );
}

#[test]
fn a_transfer_lands_only_in_the_same_lent_place_or_from_unlent_ground() {
    let host = world(two_drives_a_share_a_server_and_a_phone());
    let class = |p: PlaceFacts| host.lent_class(&p);
    let docs = |name: &str| class(boot(&format!("{HOME}/Documents/{name}")));
    let plain = class(boot(&format!("{HOME}/x")));
    let (a, b) = (
        class(on("drive-a", "/Volumes/A/x")),
        class(on("drive-b", "/Volumes/B/x")),
    );
    assert!(lands_within_lent(&[docs("a")], &docs("b")), "Documents to Documents");
    assert!(!lands_within_lent(&[docs("a")], &plain), "Documents to ~/x");
    assert!(
        lands_within_lent(std::slice::from_ref(&plain), &docs("b")),
        "Home to Documents"
    );
    assert!(!lands_within_lent(std::slice::from_ref(&a), &b), "drive A to drive B");
    assert!(lands_within_lent(&[a.clone(), a.clone()], &a));
    assert!(
        !lands_within_lent(&[a.clone(), plain], &b),
        "one lent source from elsewhere is enough to refuse"
    );
    assert!(
        !lands_within_lent(&[a], &LentClass::NotLent),
        "a lent drive to plain ground"
    );
}

#[test]
fn an_exclude_wins_a_tie_whichever_was_pushed_last() {
    // The Cloud row's anchor IS the Library carve-out: an include pushed after an equal-depth exclude.
    let host = host_at(HOME, Folding::Folded, &["Library"], &["Library"], vec![]).unwrap();
    let s = scope(
        broad(
            HomeRow::On {
                lent: [LentFolder::Cloud].into(),
            },
            |_| {},
        ),
        Arc::new(host),
    );
    assert_eq!(s.contains(&boot(&format!("{HOME}/Library/x"))), Containment::Outside);
}

#[test]
fn the_answer_never_depends_on_the_order_the_rules_were_pushed_in() {
    let places = [
        format!("{HOME}/x"),
        format!("{HOME}/Documents/x"),
        format!("{HOME}/Library/x"),
        format!("{HOME}/Library/CloudStorage/TestDrive/x"),
        format!("{HOME}/Library/CloudStorage/Other/x"),
        "/tmp/x".to_owned(),
    ];
    let forward = home_scope(&[LentFolder::Cloud, LentFolder::Documents]);
    let mut backward = forward.clone();
    backward.rules.reverse();
    for place in &places {
        assert_eq!(
            forward.contains(&boot(place)),
            backward.contains(&boot(place)),
            "{place}"
        );
    }
}

#[test]
fn the_deepest_lent_anchor_decides_over_a_shallower_carve_out() {
    let host = world(vec![]);
    assert_eq!(
        host.lent_class(&boot(&format!("{HOME}/Library/CloudStorage/TestDrive/x"))),
        LentClass::Lent(LentPlace::Folder {
            folder: LentFolder::Cloud
        })
    );
    assert_eq!(
        host.lent_class(&boot(&format!("{HOME}/Library/Other"))),
        LentClass::Lent(LentPlace::Library)
    );
}

#[test]
fn the_hosts_facts_are_refused_when_a_slip_would_widen_a_scope() {
    let volumes = |ids: &[&str]| {
        ids.iter()
            .map(|id| mounted(id, MountedClass::External, "/Volumes/X"))
            .collect::<Vec<_>>()
    };
    let boot_volume = || BootVolume {
        id: volume_id("boot-vol"),
        folding: Folding::Folded,
    };
    // Home a bare root: the Home row would be the whole volume.
    assert_eq!(
        HostPlaces::new(boot_volume(), native("/"), vec![], vec![], vec![]).unwrap_err(),
        HostFactsRefused::HomeIsRoot
    );
    // A mounted volume carrying the boot volume's id, and two sharing one.
    assert_eq!(
        host_at(HOME, Folding::Folded, &[], &[], volumes(&["boot-vol"])).unwrap_err(),
        HostFactsRefused::DuplicateVolume
    );
    assert_eq!(
        host_at(HOME, Folding::Folded, &[], &[], volumes(&["a", "a"])).unwrap_err(),
        HostFactsRefused::DuplicateVolume
    );
    // A disabled XDG folder is $HOME itself; an anchor outside Home.
    assert_eq!(
        host_at(HOME, Folding::Folded, &[], &[""], vec![]).unwrap_err(),
        HostFactsRefused::AnchorNotBelowHome
    );
    let outside = HostPlaces::new(
        boot_volume(),
        native(HOME),
        vec![LentAnchors {
            folder: LentFolder::Cloud,
            paths: vec![native("/")],
        }],
        vec![],
        vec![],
    );
    assert_eq!(outside.unwrap_err(), HostFactsRefused::AnchorNotBelowHome);
}

#[test]
fn an_empty_or_relative_or_dotdot_path_is_not_a_place_at_all() {
    // Home, a picked folder, and a place all go through the one validating constructor.
    assert_eq!(
        PhysicalPath::new(""),
        Err(PathRefused::Empty),
        "an empty Home or picked folder"
    );
    assert_eq!(PhysicalPath::new("Documents"), Err(PathRefused::Relative));
    assert_eq!(
        PhysicalPath::new(format!("{HOME}/Documents/../Library/Keychains/x")),
        Err(PathRefused::NotCanonical),
        "the carve-out can't hide behind a name that matches"
    );
    // A scheme volume's picked folder can't carry `..` the server would resolve.
    assert_eq!(PhysicalPath::new("/proj/../etc/passwd"), Err(PathRefused::NotCanonical));
}

#[test]
fn a_bare_root_pick_on_the_boot_volume_holds_nothing_but_a_scheme_volumes_root_is_the_server() {
    let s = scope(
        picked("boot-vol", "/"),
        world(two_drives_a_share_a_server_and_a_phone()),
    );
    assert_eq!(s.contains(&boot("/etc/hosts")), Containment::Outside);
    let s = scope(
        picked("server-1", "/"),
        world(two_drives_a_share_a_server_and_a_phone()),
    );
    assert!(inside(&s, &on("server-1", "/a/b")));
}

#[test]
fn the_predicate_sees_the_normalized_spelling() {
    struct WantsHomePrefix;
    impl NeverGrantable for WantsHomePrefix {
        fn never_grantable(&self, place: &PlaceFacts) -> Option<NeverKind> {
            place
                .path
                .as_path()
                .starts_with("/Users/test_user_1/Secret")
                .then_some(NeverKind::AppContainer)
        }
    }
    let mut s = home_scope(&[]);
    s.never = Arc::new(WantsHomePrefix);
    assert_eq!(
        s.contains(&boot("/System/Volumes/Data/Users/test_user_1/Secret/x")),
        Containment::Never(NeverKind::AppContainer)
    );
}

#[test]
fn a_never_grantable_place_is_never_on_the_way() {
    struct Containers;
    impl NeverGrantable for Containers {
        fn never_grantable(&self, place: &PlaceFacts) -> Option<NeverKind> {
            place
                .path
                .as_path()
                .ends_with("Containers")
                .then_some(NeverKind::AppContainer)
        }
    }
    let s = scope(
        picked("boot-vol", &format!("{HOME}/Library/Containers/test.app/Data")),
        world(vec![]),
    );
    assert!(s.leads_inside(&boot(&format!("{HOME}/Library/Containers"))));
    let mut guarded = s.clone();
    guarded.never = Arc::new(Containers);
    assert!(!guarded.leads_inside(&boot(&format!("{HOME}/Library/Containers"))));
}

mod for_agent {
    use super::*;
    use crate::fixtures::{allowed, not_allowed, removed};
    use crate::grant::{AgentRecord, GrantSet};

    const NOW: UnixMillis = UnixMillis(1_000);

    fn scope_of(set: &GrantSet, key: &AgentKey, limits: &GrantLimits) -> Option<ResolvedScope> {
        ResolvedScope::for_agent(
            set,
            key,
            NOW,
            limits,
            world(two_drives_a_share_a_server_and_a_phone()),
            Arc::new(FakeNever),
        )
    }

    fn drives_grant(key: &AgentKey, until: Until) -> AgentRecord {
        let mut one = grant(key, until);
        one.allowance = broad(HomeRow::Off, |p| p.external_drives = true);
        AgentRecord::Allowed(one)
    }

    #[test]
    fn a_granted_agent_gets_its_grants_places_and_nobody_else_has_a_scope() {
        let key = strong("a");
        let mut set = GrantSet::new();
        set.insert(drives_grant(&key, Until::Forever)).unwrap();
        set.insert(not_allowed(&strong("denied"))).unwrap();
        set.insert(removed(&strong("gone"))).unwrap();
        let granted = scope_of(&set, &key, &GrantLimits::default()).expect("a live grant has a scope");
        assert!(inside(&granted, &on("drive-a", "/Volumes/A/x")));
        for stranger in ["nobody", "denied", "gone"] {
            assert!(
                scope_of(&set, &strong(stranger), &GrantLimits::default()).is_none(),
                "{stranger}"
            );
        }
    }

    #[test]
    fn an_expired_grant_and_a_grants_off_policy_have_no_scope() {
        let key = strong("a");
        let mut set = GrantSet::new();
        set.insert(drives_grant(
            &key,
            Until::At {
                at: UnixMillis(NOW.0 - 1),
            },
        ))
        .unwrap();
        assert!(scope_of(&set, &key, &GrantLimits::default()).is_none());
        let mut live = GrantSet::new();
        live.insert(allowed(&strong("c"))).unwrap();
        live.insert(drives_grant(&strong("b"), Until::Forever)).unwrap();
        let off = GrantLimits {
            grants_disabled: true,
            ..GrantLimits::default()
        };
        assert!(scope_of(&live, &strong("b"), &off).is_none());
    }
}

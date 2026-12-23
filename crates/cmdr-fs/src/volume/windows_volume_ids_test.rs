use super::*;
use crate::testing::test_volume_id;
use crate::volume::{VolumeScheme, smb_volume_id};

/// The GUID paths, `subst` target, and share Windows 10 22H2 reported on the builder
/// (`GetVolumeNameForVolumeMountPointW`, `QueryDosDeviceW`, `WNetGetConnectionW`, 2026-11-18).
const C_GUID: &str = r"\\?\Volume{7ee27290-b54a-45d8-bcfd-9f3bd4318a54}\";
const D_GUID: &str = r"\\?\Volume{caa3226d-b12e-447b-acbe-74d20a3f2a83}\";

fn local(guid_path: &str) -> WindowsVolumeIdentity {
    WindowsVolumeIdentity::Local {
        guid_path: guid_path.to_string(),
    }
}

fn share(unc: &str) -> WindowsVolumeIdentity {
    WindowsVolumeIdentity::Share { unc: unc.to_string() }
}

#[test]
fn the_system_drive_is_root_whatever_its_guid() {
    assert_eq!(windows_volume_id("C:/", &local(C_GUID), "C:/"), root_volume_id());
    assert_eq!(
        windows_volume_id("c:/", &WindowsVolumeIdentity::Unnamed, "C:/"),
        root_volume_id()
    );
}

#[test]
fn a_local_drive_keys_on_its_guid_so_another_letter_keeps_its_id() {
    let on_d = windows_volume_id("D:/", &local(D_GUID), "C:/");
    let on_f = windows_volume_id("F:/", &local(D_GUID), "C:/");
    assert_eq!(on_d, on_f, "the same disk on another letter is the same volume");
    assert_eq!(VolumeScheme::of(on_d.as_str()), VolumeScheme::Local);
    assert_eq!(
        on_d,
        local_volume_id(Some("caa3226d-b12e-447b-acbe-74d20a3f2a83"), "D:/")
    );
    // The GUID's case doesn't split one disk into two ids.
    assert_eq!(on_d, windows_volume_id("D:/", &local(&D_GUID.to_uppercase()), "C:/"));
}

#[test]
fn two_disks_that_swap_letters_keep_their_own_ids() {
    let d_then = windows_volume_id("D:/", &local(D_GUID), "C:/");
    let e_then = windows_volume_id("E:/", &local(C_GUID), "C:/");
    let d_now = windows_volume_id("D:/", &local(C_GUID), "C:/");
    let e_now = windows_volume_id("E:/", &local(D_GUID), "C:/");
    assert_eq!(d_then, e_now);
    assert_eq!(e_then, d_now);
}

#[test]
fn a_folder_mount_keys_on_its_guid_too() {
    let mounted = windows_volume_id("C:/mnt/data", &local(D_GUID), "C:/");
    assert_eq!(mounted, windows_volume_id("D:/", &local(D_GUID), "C:/"));
}

#[test]
fn a_mapped_drive_its_unc_root_and_the_direct_share_are_one_volume() {
    let mapped = windows_volume_id("Z:/", &share(r"\\testnas.local\Media"), "C:/");
    let unc = windows_volume_id("//testnas.local/media/", &share("//testnas.local/media/"), "C:/");
    assert_eq!(mapped, unc);
    assert_eq!(mapped, smb_volume_id("testnas.local", 445, "media"));
    assert_eq!(VolumeScheme::of(mapped.as_str()), VolumeScheme::Smb);
}

/// #1481: `net use W: \\localhost\C$\Users\Admin\w1481` maps a folder below the share, so `W:/`
/// is `//localhost/C$/Users/Admin/w1481/`, not the share's root. One id names one root, so the
/// folder is a volume of its own: keyed on the share's id it registered at the share's root and
/// read as the whole share.
#[test]
fn a_mapped_folder_below_a_share_is_a_volume_of_its_own() {
    let whole = windows_volume_id("Z:/", &share(r"\\testnas.local\Media"), "C:/");
    let folder = windows_volume_id("W:/", &share(r"\\testnas.local\Media\photos\2026"), "C:/");
    assert_ne!(folder, whole, "a folder below the share isn't the share");
    assert_eq!(VolumeScheme::of(folder.as_str()), VolumeScheme::Smb);
    assert_eq!(
        folder,
        smb_folder_volume_id("testnas.local", 445, "media", "photos/2026")
    );
    for same in [
        r"\\TestNAS.local\media\Photos\2026\",
        "//testnas.local/media/photos/2026/",
        r"\\?\UNC\testnas.local\media\photos\2026",
    ] {
        assert_eq!(
            windows_volume_id("V:/", &share(same), "C:/"),
            folder,
            "{same}: case, separators, and a trailing one don't split it"
        );
    }
    assert_ne!(
        folder,
        windows_volume_id("W:/", &share(r"\\testnas.local\media\photos"), "C:/"),
        "another folder is another volume"
    );
}

#[test]
fn a_mapped_drive_records_what_it_maps_and_only_a_share_root_has_an_alias() {
    let whole = mapped_drive("Z:/", Some(r"\\testnas.local\media"), "C:/");
    assert_eq!(whole.remote.as_deref(), Some("//testnas.local/media/"));
    assert_eq!(whole.share_root.as_deref(), Some("//testnas.local/media/"));
    assert_eq!(whole.id, smb_volume_id("testnas.local", 445, "media"));
    assert_eq!(whole.kind, WindowsDriveKind::Network);

    let folder = mapped_drive("W:/", Some(r"\\localhost\C$\Users\Admin\w1481"), "C:/");
    assert_eq!(folder.remote.as_deref(), Some("//localhost/C$/Users/Admin/w1481"));
    assert_eq!(
        folder.share_root, None,
        "W:/x is //localhost/C$/Users/Admin/w1481/x, so the share's root is no second address of it"
    );
    assert_eq!(folder.root, "W:/");

    let unknown = mapped_drive("Y:/", None, "C:/");
    assert_eq!((unknown.remote, unknown.share_root), (None, None));
    assert_eq!(unknown.id, path_volume_id("Y:/"));
}

/// #1495: two letters on one share (or one folder of it) are one volume, so the drive table
/// holds ONE canonical root per id (the first letter by name) and the other letter as an alias,
/// like the share's UNC spelling, which it lists once.
#[test]
fn two_letters_on_one_share_list_one_row_and_the_other_letter_as_an_alias() {
    let w = mapped_drive("W:/", Some(r"\\testnas.local\media"), "C:/");
    let v = mapped_drive("V:/", Some(r"\\testnas.local\media"), "C:/");
    let d = drive("D:/", WindowsDriveKind::Fixed, Some("build"));
    let table = with_aliases(vec![d.clone(), w.clone(), v.clone()]);

    let rows: Vec<(&str, bool)> = table.iter().map(|x| (x.root.as_str(), x.is_alias)).collect();
    assert_eq!(
        rows,
        [
            ("D:/", false),
            ("//testnas.local/media/", true),
            ("W:/", true),
            ("V:/", false),
        ],
        "one UNC alias, and V: (first by name) is the share's row"
    );
    let canonical: Vec<&WindowsDrive> = table.iter().filter(|x| x.id == v.id && !x.is_alias).collect();
    assert_eq!(canonical.len(), 1, "one row per id");
    let w_alias = table.iter().find(|x| x.root == "W:/").expect("W: stays in the table");
    assert_eq!(w_alias.share_root, None, "an alias records no alias of its own");
    assert_eq!(
        covering_drive(&table, "w:/x").map(|x| x.root.as_str()),
        Some("W:/"),
        "a path on W: lands on W:'s own spelling"
    );

    // Two letters on one folder below a share: one id, one row, no UNC alias.
    let f1 = mapped_drive("Y:/", Some(r"\\testnas.local\media\photos"), "C:/");
    let f2 = mapped_drive("X:/", Some(r"\\testnas.local\media\photos"), "C:/");
    let table = with_aliases(vec![f1, f2]);
    let rows: Vec<(&str, bool)> = table.iter().map(|x| (x.root.as_str(), x.is_alias)).collect();
    assert_eq!(rows, [("Y:/", true), ("X:/", false)]);

    // One letter alone keeps today's shape: its UNC alias, then itself.
    let rows: Vec<(String, bool)> = with_aliases(vec![w.clone()])
        .into_iter()
        .map(|x| (x.root, x.is_alias))
        .collect();
    assert_eq!(
        rows,
        [("//testnas.local/media/".to_string(), true), ("W:/".to_string(), false)]
    );
}

/// #1391: the switcher row carries every other spelling of its root, so the frontend homes a
/// typed `\\server\share\x` (or `W:/x`) on `V:`'s row; a folder mapping's second letter too.
#[test]
fn a_row_publishes_its_share_root_and_other_letters_as_alias_roots() {
    let w = mapped_drive("W:/", Some(r"\\testnas.local\media"), "C:/");
    let v = mapped_drive("V:/", Some(r"\\testnas.local\media"), "C:/");
    let d = drive("D:/", WindowsDriveKind::Fixed, Some("build"));
    let table = with_aliases(vec![d.clone(), w, v]);
    let row = |root: &str| table.iter().find(|x| x.root == root).expect("in the table").clone();

    assert_eq!(alias_roots_of(&table, &row("V:/")), ["//testnas.local/media/", "W:/"]);
    assert!(alias_roots_of(&table, &row("D:/")).is_empty(), "a local drive has none");
    assert!(
        alias_roots_of(&table, &row("W:/")).is_empty(),
        "an alias has none of its own"
    );

    let alone = with_aliases(vec![mapped_drive("Z:/", Some(r"\\testnas.local\media"), "C:/")]);
    assert_eq!(alias_roots_of(&alone, &alone[1]), ["//testnas.local/media/"]);

    // A folder mapping has no UNC alias (the UNC path stays the share's own volume, #1481).
    let folder = with_aliases(vec![
        mapped_drive("Y:/", Some(r"\\testnas.local\media\photos"), "C:/"),
        mapped_drive("X:/", Some(r"\\testnas.local\media\photos"), "C:/"),
    ]);
    let x = folder.iter().find(|f| f.root == "X:/").expect("X: is the row");
    assert_eq!(alias_roots_of(&folder, x), ["Y:/"]);
}

#[test]
fn a_subst_drive_or_an_unreadable_guid_keys_on_its_path() {
    assert_eq!(
        windows_volume_id("S:/", &WindowsVolumeIdentity::Unnamed, "C:/"),
        path_volume_id("S:/")
    );
    assert_eq!(
        windows_volume_id("S:/", &local("not a guid path"), "C:/"),
        path_volume_id("S:/")
    );
    assert_eq!(windows_volume_id("S:/", &share("nas"), "C:/"), path_volume_id("S:/"));
}

#[test]
fn a_volume_guid_comes_out_of_its_path() {
    assert_eq!(volume_guid(C_GUID), Some("7ee27290-b54a-45d8-bcfd-9f3bd4318a54"));
    assert_eq!(volume_guid(r"\\?\Volume{short}\"), None);
    assert_eq!(volume_guid(r"\Device\HarddiskVolume4"), None);
}

#[test]
fn a_unc_spelling_names_its_server_and_share() {
    for unc in [
        r"\\testnas.local\media",
        r"\\testnas.local\media\",
        r"\\testnas.local\media\x\y",
        "//testnas.local/media/",
        r"\\?\UNC\testnas.local\media\x",
    ] {
        assert_eq!(
            unc_server_share(unc),
            Some(("testnas.local".to_string(), "media".to_string())),
            "{unc}"
        );
    }
    for not_a_share in [r"\\testnas.local", r"\\?\C:\x", r"\\.\PhysicalDrive0", "C:/x", "//"] {
        assert_eq!(unc_server_share(not_a_share), None, "{not_a_share}");
    }
    assert_eq!(
        unc_app_root(r"\\testnas.local\media"),
        Some("//testnas.local/media/".to_string())
    );
}

#[test]
fn a_subst_target_reads_as_an_app_path() {
    assert_eq!(subst_target(r"\??\C:\Windows"), Some("C:/Windows".to_string()));
    assert_eq!(subst_target(r"\??\d:\"), Some("D:/".to_string()));
    assert_eq!(subst_target(r"\Device\HarddiskVolume4"), None);
    assert_eq!(
        subst_target(r"\Device\LanmanRedirector\;N:000000000aa5e24f\localhost\C$"),
        None
    );
}

fn drive(root: &str, kind: WindowsDriveKind, label: Option<&str>) -> WindowsDrive {
    WindowsDrive {
        root: root.to_string(),
        id: test_volume_id(&format!("id-{root}")),
        kind,
        label: label.map(str::to_string),
        share_root: None,
        remote: None,
        is_alias: false,
        fs_type: None,
        read_only: false,
    }
}

#[test]
fn a_drive_reads_like_explorers_this_pc() {
    assert_eq!(
        drive("D:/", WindowsDriveKind::Fixed, Some("build")).display_name(),
        "build (D:)"
    );
    assert_eq!(drive("C:/", WindowsDriveKind::Fixed, None).display_name(), "C:");
    assert_eq!(drive("E:/", WindowsDriveKind::Optical, Some("  ")).display_name(), "E:");
    assert_eq!(
        mapped_drive("Z:/", Some(r"\\testnas.local\media"), "C:/").display_name(),
        r"media (\\testnas.local) (Z:)"
    );
    // Explorer's This PC on Windows 10 22H2 for `net use W: \\localhost\C$\Users\Admin\w1481`
    // (Mami, `Shell.Application` `NameSpace(17)`, 2026-11-25).
    assert_eq!(
        mapped_drive("W:/", Some(r"\\localhost\C$\Users\Admin\w1481"), "C:/").display_name(),
        r"w1481 (\\localhost\C$\Users\Admin) (W:)"
    );
    assert_eq!(mapped_drive("Y:/", None, "C:/").display_name(), "Y:");
    assert_eq!(
        drive("//testnas.local/media/", WindowsDriveKind::Network, Some("media")).display_name(),
        r"\\testnas.local\media"
    );
    assert_eq!(
        drive("C:/mnt/data", WindowsDriveKind::Fixed, None).display_name(),
        "data"
    );
    assert_eq!(
        drive("C:/mnt/data", WindowsDriveKind::Fixed, Some("Photos")).display_name(),
        "Photos"
    );
}

#[test]
fn a_path_lands_on_the_longest_root_that_holds_it() {
    let drives = [
        drive("C:/", WindowsDriveKind::Fixed, None),
        drive("C:/mnt/data", WindowsDriveKind::Fixed, None),
        drive("D:/", WindowsDriveKind::Fixed, None),
        drive("//testnas.local/media/", WindowsDriveKind::Network, None),
    ];
    let root_of = |path: &str| covering_drive(&drives, path).map(|d| d.root.as_str());
    assert_eq!(root_of("C:/"), Some("C:/"));
    assert_eq!(root_of("C:/Windows"), Some("C:/"));
    assert_eq!(root_of("C:/mnt/data/x"), Some("C:/mnt/data"));
    assert_eq!(root_of("C:/MNT/Data"), Some("C:/mnt/data"), "folds case like NTFS");
    assert_eq!(root_of("C:/mnt/database"), Some("C:/"), "whole components only");
    assert_eq!(root_of("D:/src"), Some("D:/"));
    assert_eq!(root_of("//TestNAS.local/Media/x"), Some("//testnas.local/media/"));
    assert_eq!(root_of("F:/x"), None);
    assert_eq!(root_of("//testnas.local/other/x"), None);
}

fn mount<'a>(root: &'a str, guid_path: &'a str) -> VolumeMountPath<'a> {
    VolumeMountPath { root, guid_path }
}

/// #1385: `D:` mounted a second time at a folder of `C:` is ONE volume at ONE root, its
/// letter, the way Explorer's This PC lists it; the folder stays a folder of `C:`.
#[test]
fn a_volume_on_a_letter_and_a_folder_has_its_letter_as_its_one_root() {
    let upper = D_GUID.to_uppercase();
    let mounts = [
        mount("C:/Users/test_user_1/dmount", &upper),
        mount("C:/", C_GUID),
        mount("D:/", D_GUID),
    ];
    assert!(
        !is_volume_root(&mounts[0], &mounts),
        "the folder is no second root of D:"
    );
    assert!(is_volume_root(&mounts[1], &mounts));
    assert!(is_volume_root(&mounts[2], &mounts));
}

/// A volume mounted only in folders keeps one of them as its root: the shortest, then the
/// first by name, whatever order the sweep listed them in.
#[test]
fn a_volume_mounted_only_in_folders_has_its_shortest_folder_as_its_root() {
    let mounts = [
        mount("C:/mnt/data/deeper", D_GUID),
        mount("C:/mnt/b", D_GUID),
        mount("C:/mnt/a", D_GUID),
        mount("C:/", C_GUID),
    ];
    let roots: Vec<&str> = mounts
        .iter()
        .filter(|m| is_volume_root(m, &mounts))
        .map(|m| m.root)
        .collect();
    assert_eq!(roots, ["C:/mnt/a", "C:/"]);
}

/// A folder mount of the system drive's own volume is a folder of `C:`, never a second
/// volume beside `root`.
#[test]
fn a_folder_mount_of_the_system_volume_is_no_root_of_its_own() {
    let mounts = [mount("C:/", C_GUID), mount("C:/loop", C_GUID)];
    assert!(!is_volume_root(&mounts[1], &mounts));
}

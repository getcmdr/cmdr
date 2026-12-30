//! Each kind of drive, and what a visit on it is kept under.

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::volume::mtp_ids::mtp_volume_id;
use cmdr_fs::volume::{
    adb_app_root, adb_volume_id, local_volume_id, network_volume_id, nfs_volume_id, path_volume_id, root_volume_id,
    s3_volume_id, sftp_app_root, sftp_volume_id, smb_volume_id, webdav_app_root, webdav_volume_id,
};

use super::*;

const PORT: u64 = 336_592_896;

fn kept(id: &VolumeId, root: &str, path: &str) -> Option<String> {
    let root = AppPathBuf::from_wire(&on_this_os(root)).expect("a root");
    kept_path(id, &root, &on_this_os(path), Some(PORT))
}

/// A path on this computer as this OS has it: on Windows it starts at a drive letter. A server's or
/// a phone's is the same everywhere.
fn on_this_os(path: &str) -> String {
    let on_a_disk = path.starts_with('/');
    if cfg!(windows) && on_a_disk {
        format!("C:{path}")
    } else {
        path.to_string()
    }
}

/// A disk, a share, a cloud drive, and every kind of server count, by the path under their root.
#[test]
fn every_drive_with_an_id_that_lasts_counts() {
    let cloud = "/Users/test_user_1/Library/CloudStorage/GoogleDrive-test@example.com";
    let sftp = sftp_app_root("testnas.local", 22, "test_user_1");
    let webdav = webdav_app_root("testnas.local", 443, "test_user_1");
    let s3 = "s3://KEY@testnas.local:9000/photos";
    let nfs = "nfs://testnas.local:2049/export";
    for (id, root) in [
        (root_volume_id(), "/"),
        (local_volume_id(Some("0000-1111"), "/Volumes/Backup"), "/Volumes/Backup"),
        // Mounted beside another share of its name.
        (smb_volume_id("testnas.local", 445, "photos"), "/Volumes/photos-1"),
        (VolumeId::from_wire("cloud-google-drive"), cloud),
        (sftp_volume_id("testnas.local", 22, "test_user_1"), &sftp),
        (webdav_volume_id("testnas.local", 443, "test_user_1"), &webdav),
        (s3_volume_id("testnas.local", 9000, "KEY", Some("photos")), s3),
        (nfs_volume_id("testnas.local", 2049, "/export"), nfs),
    ] {
        let path = format!("{}/trips/lake", root.trim_end_matches('/'));
        assert_eq!(kept(&id, root, &path).as_deref(), Some("/trips/lake"), "{id}");
    }
}

/// The scorer looks a count up by a folder's path in its drive's index, so every kind of drive that
/// gets scored keeps its visits under exactly that path. Another one would change no error, only
/// every score.
#[test]
fn a_scored_drives_visits_are_kept_where_the_scorer_looks() {
    use crate::location::resolve::{RootSources, volume_root};

    for (id, root) in [
        (root_volume_id(), "/"),
        (local_volume_id(Some("0000-1111"), "/Volumes/Backup"), "/Volumes/Backup"),
        (smb_volume_id("testnas.local", 445, "photos"), "/Volumes/photos-1"),
        (
            VolumeId::from_wire("cloud-google-drive"),
            "/Users/test_user_1/Library/CloudStorage/GoogleDrive-test@example.com",
        ),
    ] {
        let index_root = volume_root(RootSources {
            live: Some(&on_this_os(root)),
            ..RootSources::default()
        })
        .expect("a root");
        for path in [root.to_string(), format!("{}/trips/Lake", root.trim_end_matches('/'))] {
            assert_eq!(
                kept(&id, root, &path),
                to_store_path(&on_this_os(&path), &index_root),
                "{id}: {path}"
            );
        }
    }
}

/// An index row is found by this path, so the boot disk keeps the whole of it.
#[test]
fn a_visit_off_its_drives_root_is_not_kept() {
    let share = smb_volume_id("testnas.local", 445, "photos");
    assert_eq!(kept(&share, "/Volumes/photos-1", "/Volumes/photos/trips"), None);
}

/// A server's id says nothing of the folder it's opened at, so an edit of that folder must not
/// make a kept path mean another one.
#[test]
fn a_server_opened_at_a_folder_keeps_paths_from_its_top() {
    let id = sftp_volume_id("testnas.local", 22, "test_user_1");
    let top = sftp_app_root("testnas.local", 22, "test_user_1");
    let top = top.trim_end_matches('/');
    let path = format!("{top}/srv/trips");
    let from_the_folder = kept(&id, &format!("{top}/srv"), &path);
    assert_eq!(from_the_folder.as_deref(), Some("/srv/trips"));
    assert_eq!(from_the_folder, kept(&id, top, &path));
}

/// A phone's serial is its own; the port it's plugged into is anyone's.
#[test]
fn a_phone_over_mtp_counts_only_by_its_serial() {
    let at = |device: &str, usb_port| {
        let id = mtp_volume_id(device, 65537);
        let root = AppPathBuf::from_wire(&format!("mtp://{device}/65537")).expect("a root");
        let path = format!("mtp://{device}/65537/DCIM");
        kept_path(&id, &root, &path, usb_port)
    };
    let by_serial = device_id_for(Some("TESTSERIAL1"), PORT);
    let by_port = device_id_for(None, PORT);
    assert_eq!(at(&by_serial, Some(PORT)).as_deref(), Some("/DCIM"));
    assert_eq!(at(&by_port, Some(PORT)), None);
    assert_eq!(at(&by_serial, None), None, "unplugged meanwhile, so nobody can tell");
}

#[test]
fn a_phone_over_adb_counts_only_by_a_serial_of_its_own() {
    let at = |serial: &str| {
        let root = adb_app_root(serial);
        kept(
            &adb_volume_id(serial),
            &root,
            &format!("{}/sdcard/DCIM", root.trim_end_matches('/')),
        )
    };
    assert_eq!(at("TESTSERIAL1").as_deref(), Some("/sdcard/DCIM"));
    for passing in [
        "192.168.1.20:5555",
        "emulator-5554",
        "adb-TESTSERIAL1-aBcDeF._adb-tls-connect._tcp",
        "????????????",
    ] {
        assert_eq!(at(passing), None, "{passing}");
    }
}

/// The next stick at that mount path would get its visits.
#[test]
fn a_disk_known_only_by_its_mount_path_does_not_count() {
    let id = path_volume_id("/Volumes/UNTITLED");
    assert_eq!(kept(&id, "/Volumes/UNTITLED", "/Volumes/UNTITLED/trips"), None);
}

#[test]
fn lists_and_rows_that_are_no_drive_do_not_count() {
    assert_eq!(kept(&network_volume_id(), "/", "/testnas"), None);
    assert_eq!(kept(&VolumeId::from_wire("fav-1"), "/", "/trips"), None);
    assert_eq!(kept(&VolumeId::from_wire("search-results"), "/", "/trips"), None);
}

/// A pane inside one still names the drive it's on.
#[test]
fn views_into_a_file_or_a_repo_do_not_count() {
    let server = sftp_app_root("testnas.local", 22, "test_user_1");
    let server = server.trim_end_matches('/');
    let server_id = sftp_volume_id("testnas.local", 22, "test_user_1");
    for inside in [
        "trips.zip/lake",
        "repo/.git/branches/main",
        "backup/Browse snapshots/latest",
    ] {
        assert_eq!(kept(&root_volume_id(), "/", &format!("/{inside}")), None, "{inside}");
        assert_eq!(
            kept(&server_id, server, &format!("{server}/{inside}")),
            None,
            "{inside}"
        );
    }
}

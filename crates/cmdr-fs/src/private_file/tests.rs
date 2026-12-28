use std::io::Write;

use super::*;

#[test]
fn a_created_file_is_private_to_its_creator() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("secret");
    create_new(&path).expect("create").write_all(b"s3cret").expect("write");
    assert!(is_private_to_current_user(&path).expect("read access"));
    assert_eq!(std::fs::read(&path).expect("read back"), b"s3cret");
}

/// The checker has to be able to say no, or every assertion built on it passes for free.
#[test]
fn a_file_made_the_ordinary_way_is_not_private() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("ordinary");
    std::fs::write(&path, "x").expect("write");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("loosen it");
    }
    assert!(!is_private_to_current_user(&path).expect("read access"));
}

#[test]
fn create_new_refuses_a_file_already_there_and_leaves_it_alone() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("taken");
    std::fs::write(&path, "theirs").expect("seed");
    let err = create_new(&path).expect_err("must not reuse a file that's there");
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read_to_string(&path).expect("read"), "theirs");
}

#[cfg(unix)] // Making a symlink on Windows needs a privilege the test runner may not hold.
#[test]
fn create_new_refuses_a_dangling_link_rather_than_creating_its_target() {
    let dir = tempfile::tempdir().expect("temp dir");
    let target = dir.path().join("where-the-link-points");
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&target, &link).expect("plant a link");
    let err = create_new(&link).expect_err("must not follow the link");
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    assert!(!target.exists(), "the link's target must not be created");
}

#[test]
fn write_atomically_replaces_a_loose_file_with_a_private_one_and_leaves_no_temp() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("mcp.token");
    std::fs::write(&path, "stale").expect("seed a leftover");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("loosen it");
    }

    write_atomically(&path, b"fresh").expect("write");

    assert_eq!(std::fs::read_to_string(&path).expect("read"), "fresh");
    assert!(is_private_to_current_user(&path).expect("read access"));
    let names: Vec<_> = crate::dir_read::read_dir(dir.path())
        .expect("list")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert_eq!(names, vec![std::ffi::OsString::from("mcp.token")], "the temp is gone");
}

/// A crash between the temp's create and its rename leaves the secret in the temp; the next write
/// of that file takes it away, and nothing that isn't one of its temps.
#[test]
fn write_atomically_sweeps_temps_a_crashed_write_of_the_same_file_left() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("mcp.token");
    let crashed = crate::staging::temp_sibling_path(&path);
    std::fs::write(&crashed, "the old token").expect("plant a crashed write's temp");
    let other_files_temp = crate::staging::temp_sibling_path(&dir.path().join("mcp.port"));
    std::fs::write(&other_files_temp, "1234").expect("another file's temp");
    let folder_with_the_shape = dir.path().join("mcp.token.cmdr-tmp-folder");
    std::fs::create_dir(&folder_with_the_shape).expect("a folder named like a temp");

    write_atomically(&path, b"fresh").expect("write");

    assert!(!crashed.exists(), "the crashed write's temp is gone");
    assert!(
        other_files_temp.exists(),
        "another file's temp is that writer's business"
    );
    assert!(folder_with_the_shape.is_dir(), "only regular files are swept");
    assert_eq!(std::fs::read_to_string(&path).expect("read"), "fresh");
}

#[test]
fn write_atomically_into_a_missing_folder_fails_and_leaves_nothing() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("missing").join("mcp.token");
    assert!(write_atomically(&path, b"x").is_err());
    assert!(!dir.path().join("missing").exists());
}

#[cfg(unix)]
#[test]
fn on_unix_the_mode_is_exactly_0600() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("secret");
    write_atomically(&path, b"x").expect("write");
    let mode = std::fs::metadata(&path).expect("stat").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[cfg(target_os = "windows")]
mod windows {
    use super::*;
    use crate::private_file::platform::{AccessEntry, current_user_sid, file_security};

    /// `FILE_ALL_ACCESS`.
    const FULL_ACCESS: u32 = 0x001F_01FF;

    /// Every entry, read back: owned by this user, protected from the folder, and one allow entry
    /// for this user with full access and no inheritance flags. Nothing for `SYSTEM`,
    /// `Administrators`, or anyone else.
    fn assert_exactly_owner_only(path: &Path) {
        let me = current_user_sid().expect("this user's SID");
        let security = file_security(path).expect("read the descriptor");
        assert_eq!(security.owner, me, "owned by this user");
        assert!(security.dacl_protected, "nothing inherits from the folder");
        assert_eq!(
            security.entries,
            Some(vec![AccessEntry {
                kind: 0,
                flags: 0,
                mask: FULL_ACCESS,
                sid: Some(me),
            }]),
        );
    }

    /// A junction needs no privilege to make, so any local account that can write the folder can
    /// plant one at the name. It counts as taken; the create never follows it to its target.
    #[test]
    fn create_new_refuses_a_junction_at_the_name_rather_than_following_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let target = dir.path().join("where-the-junction-points");
        let link = dir.path().join("mcp.token");
        let status = std::process::Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(&link)
            .arg(&target)
            .stdout(std::process::Stdio::null())
            .status()
            .expect("run mklink");
        assert!(status.success(), "plant a junction");

        let err = create_new(&link).expect_err("must not follow the junction");
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists, "{err:?}");
        assert!(!target.exists(), "the junction's target must not be created");
    }

    #[test]
    fn a_created_file_carries_one_entry_for_this_user_and_nothing_else() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("secret");
        drop(create_new(&path).expect("create"));
        assert_exactly_owner_only(&path);
    }

    /// A folder that hands everyone full access to whatever is made in it (what a relocated
    /// `CMDR_DATA_DIR` or a redirected `AppData` could do) must not reach the file.
    #[test]
    fn a_folder_open_to_everyone_lends_the_file_nothing() {
        let dir = tempfile::tempdir().expect("temp dir");
        let status = std::process::Command::new("icacls")
            .arg(dir.path())
            .args(["/grant", "*S-1-1-0:(OI)(CI)F"]) // Everyone, inherited by files and folders
            .stdout(std::process::Stdio::null())
            .status()
            .expect("run icacls");
        assert!(status.success(), "open the folder to everyone");
        let ordinary = dir.path().join("ordinary");
        std::fs::write(&ordinary, "x").expect("write");
        assert!(
            file_security(&ordinary)
                .expect("read")
                .entries
                .expect("a DACL")
                .iter()
                .any(|entry| entry.sid.as_deref() == Some("S-1-1-0")),
            "the folder's grant reaches an ordinary file, so the setup holds"
        );

        let path = dir.path().join("mcp.token");
        write_atomically(&path, b"token").expect("write");
        assert_exactly_owner_only(&path);
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;

    /// A folder whose ACL hands `everyone` read access to every file made in it. Mode bits don't
    /// override an ACE, so a file that inherits this one is readable by every account however
    /// tight its mode.
    fn folder_lending_read_to_everyone() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        let status = std::process::Command::new("chmod")
            .arg("+a")
            .arg("group:everyone allow read,file_inherit")
            .arg(dir.path())
            .status()
            .expect("run chmod");
        assert!(status.success(), "give the folder an inheritable allow-read entry");
        let ordinary = dir.path().join("ordinary");
        drop(
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&ordinary)
                .expect("an ordinary 0600 create"),
        );
        assert!(
            !acl_entries(&ordinary).is_empty(),
            "the folder's entry reaches an ordinary 0600 file, so the setup holds"
        );
        assert!(
            !is_private_to_current_user(&ordinary).expect("read access"),
            "a 0600 file carrying another principal's entry isn't private"
        );
        dir
    }

    fn acl_entries(path: &Path) -> Vec<exacl::AclEntry> {
        exacl::getfacl(path, exacl::AclOption::SYMLINK_ACL).expect("read the ACL")
    }

    use std::os::unix::fs::OpenOptionsExt;

    #[test]
    fn create_new_takes_no_entry_from_the_folder() {
        let dir = folder_lending_read_to_everyone();
        let path = dir.path().join("secret");
        create_new(&path).expect("create").write_all(b"s3cret").expect("write");
        assert_eq!(acl_entries(&path), vec![], "the file carries no entry");
        assert!(is_private_to_current_user(&path).expect("read access"));
    }

    #[test]
    fn write_atomically_takes_no_entry_from_the_folder() {
        let dir = folder_lending_read_to_everyone();
        let path = dir.path().join("mcp.token");
        write_atomically(&path, b"token").expect("write");
        assert_eq!(acl_entries(&path), vec![], "the file carries no entry");
        assert!(is_private_to_current_user(&path).expect("read access"));
        assert_eq!(std::fs::read(&path).expect("read back"), b"token");
    }
}

/// A POSIX default ACL on the folder puts its named entries on every new file, inert behind the
/// `0600` mask. None may stay: the mode a caller gives the file later would wake them.
#[cfg(target_os = "linux")]
#[test]
fn on_linux_a_default_acl_on_the_folder_grants_nothing_even_once_the_mode_opens() {
    use std::os::unix::fs::PermissionsExt;

    use exacl::{AclEntry, AclOption, Perm};
    let dir = tempfile::tempdir().expect("temp dir");
    let all = Perm::READ | Perm::WRITE | Perm::EXECUTE;
    let default_acl = [
        AclEntry::allow_user("", all, None),
        AclEntry::allow_group("", all, None),
        AclEntry::allow_other(Perm::READ, None),
        AclEntry::allow_group("12345", Perm::READ, None),
        AclEntry::allow_user("4321", Perm::READ | Perm::WRITE, None),
        AclEntry::allow_mask(all, None),
    ];
    match exacl::setfacl(&[dir.path()], &default_acl, AclOption::DEFAULT_ACL) {
        Ok(()) => {}
        // A temp filesystem built without POSIX ACLs can't hold the setup; nothing to test there.
        Err(e) if e.raw_os_error() == Some(libc::EOPNOTSUPP) => return,
        Err(e) => panic!("set the folder's default ACL: {e}"),
    }

    let path = dir.path().join("secret");
    write_atomically(&path, b"x").expect("write");

    assert!(is_private_to_current_user(&path).expect("read access"));
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).expect("open it to its group");
    let entries = exacl::getfacl(&path, None).expect("read the ACL");
    assert!(
        entries.iter().all(|entry| entry.name.is_empty()),
        "nobody by name: {entries:?}"
    );
}

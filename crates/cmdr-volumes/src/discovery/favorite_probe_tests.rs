use super::*;

fn never_asked(path: &Path) -> bool {
    panic!("discovery must not stat {path:?}")
}

/// A local favorite on this host: a drive path on Windows, where `/Users/…` is no local folder.
fn local(rest: &str) -> String {
    format!("{}{rest}", if cfg!(windows) { "C:" } else { "" })
}

#[test]
fn a_local_folder_is_stat_and_reads_yes_or_no() {
    assert_eq!(on_disk(&local("/Users/me/Docs"), Probe::Stat, |_| true), OnDisk::Yes);
    assert_eq!(on_disk(&local("/Users/me/Gone"), Probe::Stat, |_| false), OnDisk::No);
}

/// ❗ The hung-mount guard: one dead share must not cost the whole listing its 2 s budget.
#[test]
fn a_folder_on_a_network_mount_is_never_stat() {
    assert_eq!(
        on_disk("/Volumes/testshare/docs", Probe::NetworkMount, never_asked),
        OnDisk::Unchecked
    );
}

/// ❗ Even `exists()` raises a TCC popup over the onboarding modal while the FDA gate is pending.
#[test]
fn a_protected_folder_is_taken_on_trust_without_a_stat() {
    assert_eq!(
        on_disk(&local("/Users/me/Desktop"), Probe::TakenOnTrust, never_asked),
        OnDisk::Assumed
    );
}

#[test]
fn a_scheme_path_is_never_stat() {
    for path in [
        "sftp://test_user_1@nas:22/srv",
        "mtp://pixel/65537/DCIM",
        "adb://serial/sdcard",
    ] {
        assert_eq!(on_disk(path, Probe::Stat, never_asked), OnDisk::Unchecked, "{path}");
    }
}

/// A stored path with no native folder (relative text, a `..`) is no OS path: nothing stats it.
#[test]
fn text_with_no_native_folder_is_never_stat() {
    for path in ["Users/me/Docs".to_string(), local("/Users/me/../Docs")] {
        let path = path.as_str();
        assert_eq!(on_disk(path, Probe::Stat, never_asked), OnDisk::Unchecked, "{path}");
    }
}

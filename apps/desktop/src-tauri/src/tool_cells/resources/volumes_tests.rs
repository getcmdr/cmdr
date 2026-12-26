use crate::volume_listing::SERVERS_VOLUME_NAME;
use cmdr_agent_tools::place::VolumeKind;
use cmdr_fs::volume::SpaceInfo;
use cmdr_search::query::format_size;
use cmdr_tools::testing::resources::volumes::*;

fn local(name: &str, id: &str) -> VolumeSummary {
    VolumeSummary {
        name: name.to_string(),
        id: id.to_string(),
        kind: VolumeKind::Local,
        filesystem: Some("apfs".to_string()),
        read_only: Some(false),
        ejectable: Some(false),
        index_status: Some("fresh"),
        connection_state: None,
        device_readiness: None,
        mount_path: Some("/".to_string()),
        space: None,
    }
}

/// An OS-mounted NFS, AFP, or FTP share is a network drive with no dedicated
/// backend, and it must read as one: pre-fix it fell through to `local`, telling
/// an agent a share that can hang for minutes was a plain disk.
#[cfg(target_os = "macos")]
#[test]
fn a_network_mount_without_a_backend_reads_as_network() {
    for fs in ["nfs", "afpfs", "ftp"] {
        assert_eq!(kind_for_location(Some(fs), false), VolumeKind::Network, "{fs}");
    }
    assert_eq!(kind_for_location(Some("apfs"), false), VolumeKind::Local);
    assert_eq!(kind_for_location(Some("smbfs"), false), VolumeKind::Smb);
    assert_eq!(kind_for_location(Some("webdav"), false), VolumeKind::Webdav);
    // ❗ Before the session arm: an S3 place has a session, and isn't SMB.
    assert_eq!(kind_for_location(Some("s3"), true), VolumeKind::S3);
}

/// A Windows drive reads as a local disk and a mapped share as SMB, off the
/// `fs_type` the drive table gives each row.
#[cfg(target_os = "windows")]
#[test]
fn a_windows_drive_reads_as_local_and_a_mapped_share_as_smb() {
    for fs in ["NTFS", "FAT32", "exFAT", "ReFS"] {
        assert_eq!(kind_for_location(Some(fs), false), VolumeKind::Local, "{fs}");
    }
    assert_eq!(
        kind_for_location(Some(crate::volumes::NETWORK_FS_TYPE), false),
        VolumeKind::Smb
    );
}

/// ❗ **The agent sees the drives the panes see.** The Windows snapshot once
/// listed `root` alone (the Linux branch's hardcoded row), so an agent asked
/// about `D:` was told it didn't exist while the switcher showed it.
#[cfg(target_os = "windows")]
#[tokio::test]
async fn every_drive_the_switcher_lists_is_a_volume_the_agent_sees() {
    let volumes = snapshot_volumes().await;
    let drives: Vec<_> = crate::volumes::list_locations(crate::network::smb_share_label::mounted)
        .into_iter()
        .filter(|loc| loc.category != cmdr_fs::volume::LocationCategory::Favorite)
        .collect();
    assert!(!drives.is_empty(), "precondition: the switcher lists a drive");
    for drive in &drives {
        let row = volumes
            .iter()
            .find(|v| v.id == drive.id.as_str())
            .unwrap_or_else(|| panic!("{} ({}) is missing from the snapshot", drive.name, drive.id));
        assert_eq!(row.name, drive.name);
        assert_eq!(row.mount_path.as_deref(), Some(drive.path.as_str()), "{}", drive.id);
    }
    let root = volumes
        .iter()
        .find(|v| v.id == cmdr_index::ROOT_VOLUME_ID)
        .expect("the system drive is listed");
    assert_eq!(root.kind, VolumeKind::Local);
    assert_eq!(root.mount_path, Some(cmdr_fs::mount_layout::boot_volume_root()));
}

/// A Linux CIFS mount reads as SMB, an NFS or FUSE network mount as network, and a
/// local disk as local, off the `/proc/mounts` type each row carries.
#[cfg(target_os = "linux")]
#[test]
fn a_linux_mount_reads_its_kind_off_its_filesystem_type() {
    for fs in ["ext4", "btrfs", "xfs", "vfat", "exfat"] {
        assert_eq!(kind_for_location(Some(fs), false), VolumeKind::Local, "{fs}");
    }
    for fs in ["cifs", "smb3"] {
        assert_eq!(kind_for_location(Some(fs), false), VolumeKind::Smb, "{fs}");
    }
    for fs in ["nfs", "nfs4", "fuse.sshfs"] {
        assert_eq!(kind_for_location(Some(fs), false), VolumeKind::Network, "{fs}");
    }
    assert_eq!(kind_for_location(Some("sftp"), true), VolumeKind::Sftp);
}

/// ❗ #1263: **the agent sees the drives the panes see, on Linux too.** The Linux
/// snapshot listed a hardcoded `root` plus MTP storages, so an agent never saw an
/// external drive, a share, or the `Servers` row the switcher showed. The Linux
/// cell of the Windows anchor above.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn every_volume_the_linux_switcher_lists_is_a_volume_the_agent_sees() {
    let volumes = snapshot_volumes().await;
    let (locations, _incomplete) = current_listing().await;
    let listed: Vec<_> = locations
        .iter()
        .filter(|loc| loc.category != cmdr_fs::volume::LocationCategory::Favorite)
        .collect();
    assert!(!listed.is_empty(), "precondition: the switcher lists a volume");
    for loc in &listed {
        let row = volumes
            .iter()
            .find(|v| v.id == loc.id.as_str())
            .unwrap_or_else(|| panic!("{} ({}) is missing from the snapshot", loc.name, loc.id));
        assert_eq!(row.name, loc.name);
    }
    let root = volumes
        .iter()
        .find(|v| v.id == cmdr_index::ROOT_VOLUME_ID)
        .expect("the root volume is listed");
    assert_eq!(root.kind, VolumeKind::Local);
    assert_eq!(root.mount_path, Some(cmdr_fs::mount_layout::boot_volume_root()));
    assert!(
        volumes
            .iter()
            .any(|v| v.id == "network" && v.kind == VolumeKind::Virtual),
        "the Servers row is listed"
    );
}

/// A CIFS share the kernel mounted reads as SMB in the snapshot, the way the
/// switcher tints and routes it.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_linux_cifs_mount_reads_as_smb() {
    let row = cmdr_fs::volume::LocationInfo {
        id: cmdr_fs::testing::test_volume_id("smb-192-0-2-52-445-share"),
        name: "share".to_string(),
        path: "/mnt/cmdr-test-cifs-share".to_string(),
        category: cmdr_fs::volume::LocationCategory::Network,
        icon: None,
        is_ejectable: false,
        fs_type: Some("cifs".to_string()),
        supports_trash: false,
        mount_is_read_only: false,
        is_disk_image: false,
        shares_disk_with_others: false,
        is_cloud_mount: false,
        case_sensitive: crate::volumes::SMB_SHARE_CASE_SENSITIVE,
        connection_state: None,
        pinned: None,
        landing_path: None,
        device_readiness: None,
        usb_speed: None,
        capabilities: None,
        favorite_target: None,
        root_label: None,
        mount_account: None,
        alias_roots: Vec::new(),
    };
    let volumes = snapshot_volumes_from(std::slice::from_ref(&row)).await;
    let summary = volumes.iter().find(|v| v.id == row.id.as_str()).expect("the CIFS row");
    assert_eq!(summary.kind, VolumeKind::Smb);
    assert_eq!(summary.mount_path.as_deref(), Some(row.path.as_str()));
}

/// ❗ #1481: **a mapped drive is a share, and nothing indexes it uninvited**, as on macOS, where
/// a freshly mounted share waits for its owner's enable. Its row read `root`'s `scanning`: by
/// path, a letter the registry hadn't adopted yet routes to `root`, so the agent was told the
/// whole share was being indexed. Each Windows row is its own volume, so its status is its id's.
#[cfg(target_os = "windows")]
#[tokio::test]
async fn a_mapped_drive_reads_its_own_index_status_and_not_the_system_drives() {
    use cmdr_fs::volume::root_volume_id;
    use cmdr_index::IndexVolumeKind;
    use cmdr_index::testing::reserve_initializing_index_for_test;

    let _root = reserve_initializing_index_for_test(&root_volume_id(), IndexVolumeKind::Local);
    // Forgets the stand-in root index however the cell ends, a failed assert included.
    struct ForgetRoot;
    impl Drop for ForgetRoot {
        fn drop(&mut self) {
            // a cell that already ended has nothing left to forget
            let _ = crate::index_host::index().forget_volume(&root_volume_id());
        }
    }
    let _forget = ForgetRoot;
    assert_eq!(
        index_status_token(&crate::index_host::index().volume_status(&root_volume_id())),
        "fresh",
        "precondition: root reads fresh"
    );

    let mapped = cmdr_fs::volume::windows_volume_ids::mapped_drive(
        "Q:/",
        Some(r"\\testnas.local\media\test_folder_1"),
        &cmdr_fs::mount_layout::boot_volume_root(),
    );
    let row = cmdr_fs::volume::LocationInfo {
        id: mapped.id.clone(),
        name: mapped.display_name(),
        path: mapped.root.clone(),
        category: cmdr_fs::volume::LocationCategory::Network,
        icon: None,
        is_ejectable: false,
        fs_type: Some(crate::volumes::NETWORK_FS_TYPE.to_string()),
        supports_trash: false,
        mount_is_read_only: false,
        is_disk_image: false,
        shares_disk_with_others: false,
        is_cloud_mount: false,
        case_sensitive: crate::volumes::LOCAL_DISK_CASE_SENSITIVE,
        connection_state: None,
        pinned: None,
        landing_path: None,
        device_readiness: None,
        usb_speed: None,
        capabilities: None,
        favorite_target: None,
        root_label: None,
        mount_account: None,
        alias_roots: Vec::new(),
    };
    let volumes = snapshot_volumes_from(std::slice::from_ref(&row)).await;

    let summary = volumes
        .iter()
        .find(|v| v.id == mapped.id.as_str())
        .expect("the mapped drive's row");
    assert_eq!(summary.kind, VolumeKind::Smb);
    assert_eq!(summary.index_status, Some("off"), "nothing indexes a mapped share");
}

/// ❗ **A saved share's last mount path is not where its status lives.** With
/// nothing mounted there, the path routes to `root`, and the row read `root`'s
/// `fresh`: the model trusted it and went listing a share that wasn't there.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_saved_share_never_reads_roots_freshness_off_its_dead_mount_path() {
    use cmdr_fs::volume::root_volume_id;
    use cmdr_index::IndexVolumeKind;
    use cmdr_index::testing::reserve_initializing_index_for_test;

    // A live `root` index reads `fresh`, which is what leaked through.
    let _root = reserve_initializing_index_for_test(&root_volume_id(), IndexVolumeKind::Local);
    assert_eq!(
        index_status_token(&crate::index_host::index().volume_status(&root_volume_id())),
        "fresh",
        "precondition: root reads fresh"
    );

    let saved = cmdr_fs::volume::LocationInfo {
        id: cmdr_fs::testing::test_volume_id("smb-192-0-2-52-445-share-test_user_1"),
        name: "share on nas".to_string(),
        path: "/Volumes/cmdr-test-never-mounted-share".to_string(),
        category: cmdr_fs::volume::LocationCategory::Network,
        icon: None,
        is_ejectable: false,
        fs_type: Some("smbfs".to_string()),
        supports_trash: false,
        mount_is_read_only: false,
        is_disk_image: false,
        shares_disk_with_others: false,
        is_cloud_mount: false,
        case_sensitive: crate::volumes::LOCAL_DISK_CASE_SENSITIVE,
        connection_state: Some(cmdr_fs::volume::ConnectionState::Saved),
        pinned: Some(true),
        landing_path: None,
        device_readiness: None,
        usb_speed: None,
        capabilities: None,
        favorite_target: None,
        root_label: None,
        mount_account: None,
        alias_roots: Vec::new(),
    };
    let volumes = snapshot_volumes_from(std::slice::from_ref(&saved)).await;
    let _ = crate::index_host::index().forget_volume(&root_volume_id());

    let row = volumes
        .iter()
        .find(|v| v.id == saved.id.as_str())
        .expect("the saved row");
    assert_eq!(row.index_status, Some("off"), "its own id has no live index");
}

/// ❗ **A favorite is a folder, not a volume.** It rode `volumes:` as
/// `kind: local`, so an AI client read every favorite twice (here and in
/// `favorites:`) and the phone one as a local disk. Leaving changes nothing
/// else: every other row renders byte for byte as before.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_favorite_never_appears_in_volumes_and_every_other_row_renders_as_before() {
    let row = |id: &str, name: &str, path: &str, category| cmdr_fs::volume::LocationInfo {
        id: cmdr_fs::testing::test_volume_id(id),
        name: name.to_string(),
        path: path.to_string(),
        category,
        icon: None,
        is_ejectable: false,
        fs_type: Some("smbfs".to_string()),
        supports_trash: false,
        mount_is_read_only: false,
        is_disk_image: false,
        shares_disk_with_others: false,
        is_cloud_mount: false,
        case_sensitive: crate::volumes::LOCAL_DISK_CASE_SENSITIVE,
        connection_state: Some(cmdr_fs::volume::ConnectionState::Saved),
        pinned: Some(true),
        landing_path: None,
        device_readiness: None,
        usb_speed: None,
        capabilities: None,
        favorite_target: None,
        root_label: None,
        mount_account: None,
        alias_roots: Vec::new(),
    };
    let share = row(
        "smb-192-0-2-53-445-share-test_user_1",
        "share on nas",
        "/Volumes/cmdr-test-never-mounted-share",
        cmdr_fs::volume::LocationCategory::Network,
    );
    let mut phone = row(
        "fav-internal-storage",
        "Internal storage",
        "mtp://pixel/Internal storage",
        cmdr_fs::volume::LocationCategory::Favorite,
    );
    phone.fs_type = None;
    phone.connection_state = None;

    let with_favorite = snapshot_volumes_from(&[share.clone(), phone]).await;
    let without = snapshot_volumes_from(&[share]).await;

    assert!(
        with_favorite.iter().all(|v| v.id != "fav-internal-storage"),
        "the favorite isn't a volume"
    );
    assert_eq!(build_volumes_yaml(&with_favorite), build_volumes_yaml(&without));
}

#[test]
fn empty_renders_flow_seq() {
    assert_eq!(build_volumes_yaml(&[]), "volumes: []\n");
}

/// ❗ **A saved server reaches `cmdr://state`.** The snapshot used to build
/// its own list from `list_locations` plus a hand-appended MTP block, so no
/// row ever carried `fs_type: "sftp"`: the `Sftp` / `Webdav` / `Adb` arms of
/// [`kind_for_location`] and every `connectionState` past `disconnected` were
/// unreachable in practice, while the resource's own docs advertised them as
/// the agent-facing contract. The compiler can't see it, because the arms are
/// constructed inside a function that IS called.
///
/// Drives the real snapshot rather than a fixture, because the fixture is
/// exactly what stayed green through the bug.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_saved_server_reaches_the_state_resource() {
    // ❗ `192.0.2.x` is reserved for documentation (RFC 5737) and routed
    // nowhere, so nothing here can dial a stranger's machine — and the
    // snapshot must not dial at all.
    let host = "192.0.2.51";
    crate::network::sftp_known_servers::remember(crate::network::sftp_known_servers::KnownSftpServer {
        host: host.to_string(),
        port: 2222,
        username: "test_user_1".to_string(),
        display_name: format!("{host} server"),
        remote_root: "/srv/data".to_string(),
        start_folder: None,
        key_file: None,
        use_agent: false,
        auto_reconnect: true,
        pinned: true,
        last_connected_at: "2026-09-06T00:00:00Z".to_string(),
    });

    let volumes = snapshot_volumes().await;
    let id = cmdr_fs::volume::sftp_volume_id(host, 2222, "test_user_1");
    let row = volumes
        .iter()
        .find(|v| v.id == id.as_str())
        .expect("a saved server is a volume the agent can see");

    assert_eq!(row.kind, VolumeKind::Sftp, "❌ never `local`: the fs_type names it");
    // Nothing is registered under that id, so it is the greyed row, and the
    // agent needs the word for that to route a connect at it.
    assert_eq!(row.connection_state, Some("saved"));
    assert!(build_volumes_yaml(&volumes).contains("kind: sftp"));
}

#[test]
fn local_volume_carries_every_known_field() {
    let yaml = build_volumes_yaml(&[local("Macintosh HD", "root")]);
    assert_eq!(
        yaml,
        "volumes:\n  - name: Macintosh HD\n    id: root\n    kind: local\n    mountPath: \"/\"\n    \
         filesystem: apfs\n    readOnly: false\n    ejectable: false\n    indexStatus: fresh\n"
    );
}

#[test]
fn the_mount_path_renders_verbatim() {
    // An AI client copies it into a `search` scope, so a redacted
    // `$HOME/<dir>` would be a scope that matches nothing.
    let mut v = local("Downloads", "favorite-downloads");
    v.mount_path = Some("/Users/someone/Downloads".to_string());
    let yaml = build_volumes_yaml(&[v]);
    assert!(
        yaml.contains("    mountPath: \"/Users/someone/Downloads\"\n"),
        "yaml: {yaml}"
    );
}

#[test]
fn a_watched_volume_carries_capacity_and_free_space() {
    // The pair is what makes a size answer actionable: "40 GB" reads
    // differently against 2 TB free than against 8 GB.
    let mut v = local("Macintosh HD", "root");
    v.space = Some(SpaceInfo::bounded(2_000_000_000_000, 214_300_000_000));
    let yaml = build_volumes_yaml(&[v]);
    assert!(yaml.contains("totalBytes: 2000000000000"));
    assert!(yaml.contains("availableBytes: 214300000000"));
    // Beside the bytes, not instead of them: a reader that has to state the number
    // out loud can't divide by 1,024 reliably, and one doing arithmetic still has
    // the exact value.
    assert!(yaml.contains(&format!("totalHuman: {}", format_size(2_000_000_000_000))));
    assert!(yaml.contains(&format!("availableHuman: {}", format_size(214_300_000_000))));
}

#[test]
fn an_unwatched_volume_omits_space_rather_than_reporting_zero() {
    // Nothing is polling it, so we don't know. A rendered `availableBytes: 0`
    // would read as a full disk.
    let yaml = build_volumes_yaml(&[local("Backup HD", "volumes-backup")]);
    assert!(!yaml.contains("totalBytes"));
    assert!(!yaml.contains("availableBytes"));
    assert!(!yaml.contains("totalHuman"));
    assert!(!yaml.contains("availableHuman"));
}

#[test]
fn smb_volume_carries_connection_state_and_kind() {
    let smb = VolumeSummary {
        name: "testshare".to_string(),
        id: "smb-192-168-50-10-445-testshare".to_string(),
        kind: VolumeKind::Smb,
        filesystem: Some("smbfs".to_string()),
        read_only: Some(false),
        ejectable: Some(true),
        index_status: Some("stale"),
        connection_state: Some("direct"),
        device_readiness: None,
        mount_path: Some("/Volumes/testshare".to_string()),
        space: None,
    };
    let yaml = build_volumes_yaml(&[smb]);
    assert!(yaml.contains("kind: smb"));
    assert!(yaml.contains("connectionState: direct"));
    assert!(yaml.contains("indexStatus: stale"));
    assert!(yaml.contains("ejectable: true"));
}

#[test]
fn mtp_volume_omits_filesystem_and_smb_state() {
    let mtp = VolumeSummary {
        name: "Pixel 8".to_string(),
        id: "mtp-336592896:65537".to_string(),
        kind: VolumeKind::Mtp,
        filesystem: None,
        read_only: Some(true),
        ejectable: Some(true),
        index_status: Some("off"),
        connection_state: None,
        device_readiness: None,
        mount_path: None,
        space: None,
    };
    let yaml = build_volumes_yaml(&[mtp]);
    assert!(yaml.contains("kind: mtp"));
    assert!(yaml.contains("id: mtp-336592896:65537"));
    assert!(yaml.contains("readOnly: true"));
    assert!(!yaml.contains("filesystem:"));
    assert!(!yaml.contains("connectionState:"));
}

/// ❗ A phone waiting for its "Allow USB debugging?" tap IS listed, so the
/// row has to say why it can't be opened. Without `deviceReadiness` an agent
/// reads a browsable ADB row and gets a refusal it can't explain, and the
/// session field is the wrong place to say it (that would enrol a device with
/// no session in a reconnect loop).
#[test]
fn an_adb_row_says_what_the_device_is_waiting_for_without_claiming_a_session() {
    let waiting = VolumeSummary {
        name: "Pixel 8".to_string(),
        id: "adb-R58M12345".to_string(),
        kind: VolumeKind::Adb,
        filesystem: None,
        read_only: Some(false),
        ejectable: Some(true),
        index_status: None,
        connection_state: None,
        device_readiness: Some(device_readiness_token(
            cmdr_fs::volume::DeviceReadiness::WaitingForAuthorization,
        )),
        mount_path: None,
        space: None,
    };
    let yaml = build_volumes_yaml(&[waiting]);
    assert!(yaml.contains("deviceReadiness: waiting_for_authorization"));
    assert!(
        !yaml.contains("connectionState:"),
        "presence is not a session; a device with no session must not read as one"
    );
}

/// Each unavailable reason gets its own token, so a tooltip can say which.
#[test]
fn every_readiness_has_its_own_wire_word() {
    use cmdr_fs::volume::{DeviceReadiness as R, DeviceUnavailableReason as Why};
    assert_eq!(device_readiness_token(R::Ready), "ready");
    assert_eq!(
        device_readiness_token(R::WaitingForAuthorization),
        "waiting_for_authorization"
    );
    assert_eq!(
        device_readiness_token(R::Unavailable { reason: Why::Offline }),
        "unavailable_offline"
    );
    assert_eq!(
        device_readiness_token(R::Unavailable {
            reason: Why::NoPermissions
        }),
        "unavailable_no_permissions"
    );
}

#[test]
fn virtual_volume_is_name_id_kind_only() {
    let network = VolumeSummary {
        name: SERVERS_VOLUME_NAME.to_string(),
        id: "network".to_string(),
        kind: VolumeKind::Virtual,
        filesystem: None,
        read_only: None,
        ejectable: None,
        index_status: None,
        connection_state: None,
        device_readiness: None,
        mount_path: None,
        space: None,
    };
    let yaml = build_volumes_yaml(&[network]);
    assert_eq!(
        yaml,
        "volumes:\n  - name: Servers\n    id: network\n    kind: virtual\n"
    );
}

#[test]
fn mixed_fixture_keeps_every_entry_uniform_head() {
    let network = VolumeSummary {
        name: SERVERS_VOLUME_NAME.to_string(),
        id: "network".to_string(),
        kind: VolumeKind::Virtual,
        filesystem: None,
        read_only: None,
        ejectable: None,
        index_status: None,
        connection_state: None,
        device_readiness: None,
        mount_path: None,
        space: None,
    };
    let yaml = build_volumes_yaml(&[local("Macintosh HD", "root"), network]);
    // Every entry leads with name / id / kind, in order.
    let heads: Vec<&str> = yaml
        .lines()
        .filter(|l| l.trim_start().starts_with("- name:") || l.contains("id:") || l.contains("kind:"))
        .collect();
    assert_eq!(
        heads,
        vec![
            "  - name: Macintosh HD",
            "    id: root",
            "    kind: local",
            "  - name: Servers",
            "    id: network",
            "    kind: virtual",
        ]
    );
}

/// ❗ **A dead mount costs its own row, never the snapshot.** The path route asks
/// `statfs` whether a row is an SMB mount, and on a dead NFS, AFP, or SMB mount
/// that call blocks for minutes. A read parked like that has to come back as
/// "can't tell" inside the deadline, while the healthy rows beside it answer.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_stuck_on_a_dead_mount_answers_nothing_in_time_and_the_rest_still_answer() {
    use cmdr_fs::deadline::{BlockingBudget, Deadline};
    use std::time::Duration;

    static BUDGET: BlockingBudget = BlockingBudget::new(4);
    let (release, parked) = std::sync::mpsc::channel::<()>();
    let reads: Vec<Box<dyn FnOnce() -> &'static str + Send>> = vec![
        Box::new(|| "fresh"),
        Box::new(move || {
            // Stands in for a `statfs` on a hung mount.
            let _ = parked.recv();
            "stale"
        }),
        Box::new(|| "off"),
    ];

    let started = std::time::Instant::now();
    let answers = read_all_within(&Deadline::new(Duration::from_millis(300)), &BUDGET, reads).await;

    assert_eq!(answers, vec![Some("fresh"), None, Some("off")]);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "waited {:?}",
        started.elapsed()
    );
    drop(release);
}

/// A read that only gets its permit after the deadline passed is work for nobody,
/// so it doesn't start: a queue behind a wedged share drains without touching it.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_queued_past_the_deadline_never_starts() {
    use cmdr_fs::deadline::{BlockingBudget, Deadline};
    use std::time::Duration;

    static ONE_AT_A_TIME: BlockingBudget = BlockingBudget::new(1);
    let (release, parked) = std::sync::mpsc::channel::<()>();
    let wedged = read_all_within(
        &Deadline::new(Duration::from_millis(100)),
        &ONE_AT_A_TIME,
        [move || {
            let _ = parked.recv();
        }],
    )
    .await;
    assert_eq!(
        wedged,
        vec![None],
        "precondition: the wedged read holds the only permit"
    );

    let started_late = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = started_late.clone();
    let queued = read_all_within(
        &Deadline::new(Duration::from_millis(100)),
        &ONE_AT_A_TIME,
        [move || flag.store(true, std::sync::atomic::Ordering::SeqCst)],
    )
    .await;
    assert_eq!(queued, vec![None]);

    // Free the permit. The budget hands permits out in order, so once a later
    // read gets one, the queued read has had its turn and declined it.
    drop(release);
    let later = read_all_within(&Deadline::new(Duration::from_secs(5)), &ONE_AT_A_TIME, [|| ()]).await;
    assert_eq!(later, vec![Some(())]);
    assert!(!started_late.load(std::sync::atomic::Ordering::SeqCst));
}

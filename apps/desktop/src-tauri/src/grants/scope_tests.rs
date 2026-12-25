//! What the host says a scope is judged on: which volume a place is on, where the lent folders really
//! are, and that a fact it can't have means no scope.
#![cfg(unix)]

use std::os::unix::fs::symlink;

use cmdr_agent_tools::place::{IndexSources, VolumeFact};

use super::*;
use crate::test_support::TestDir;

fn fact(id: &str, root: &Path, kind: VolumeKind) -> VolumeFact {
    VolumeFact {
        id: id.into(),
        name: id.into(),
        kind,
        root: root.to_string_lossy().into_owned(),
        live: true,
        connection_state: None,
        earlier_roots: Vec::new(),
        index: IndexSources::none(id),
        share: None,
    }
}

struct Machine {
    _dir: TestDir,
    root: PathBuf,
    volumes: VolumeFacts,
    mounts: Option<Vec<PathBuf>>,
}

fn machine(label: &str) -> Machine {
    let dir = TestDir::new(&format!("ground-{label}"));
    let root = dir.canonicalize().expect("a real path");
    std::fs::create_dir_all(root.join("home/Documents")).expect("a home");
    Machine {
        _dir: dir,
        volumes: VolumeFacts {
            volumes: vec![fact("root", Path::new("/"), VolumeKind::Local)],
            mount_areas: Vec::new(),
        },
        mounts: Some(vec!["/".into()]),
        root,
    }
}

impl Machine {
    fn read_as(&self, home: PathBuf) -> Option<(Arc<HostPlaces>, Arc<Ground>)> {
        read_ground(HostFacts {
            volumes: &self.volumes,
            walkable: &|_| true,
            mounts: self.mounts.clone(),
            lent: lent_folders(Os::Macos, &home, KnownFolders::default()),
            carve_outs: carve_outs(Os::Macos, &home),
            home,
        })
    }

    fn read(&self) -> Option<(Arc<HostPlaces>, Arc<Ground>)> {
        self.read_as(self.root.join("home"))
    }

    fn volume_of(&self, place: &Path) -> VolumeId {
        self.read()
            .expect("a ground")
            .1
            .volume_at(place)
            .expect("a place")
            .0
            .volume
    }
}

#[test]
fn a_drive_is_its_own_volume_and_a_cloud_folder_is_on_the_disk_home_is_on() {
    let mut machine = machine("volumes");
    let (usb, cloud) = (
        machine.root.join("usb"),
        machine.root.join("home/Library/CloudStorage/Box"),
    );
    machine.volumes.volumes.push(fact("vol-usb", &usb, VolumeKind::Local));
    machine
        .volumes
        .volumes
        .push(fact("cloud-box", &cloud, VolumeKind::Local));
    machine.mounts = Some(vec!["/".into(), usb.clone()]);
    assert_eq!(machine.volume_of(&usb.join("x")), VolumeId::from_wire("vol-usb"));
    assert_eq!(machine.volume_of(&cloud.join("x")), root_volume_id());
    assert_eq!(machine.volume_of(&machine.root.join("home/x")), root_volume_id());
    // A sibling whose name only starts like the drive's.
    assert_eq!(machine.volume_of(&machine.root.join("usb2/x")), root_volume_id());
}

#[test]
fn something_mounted_that_no_volume_covers_is_never_the_disk_below_it() {
    let mut machine = machine("stranger");
    let fuse = machine.root.join("home/fuse");
    machine.mounts = Some(vec!["/".into(), machine.root.clone(), fuse.clone()]);
    assert_ne!(machine.volume_of(&fuse.join("x")), root_volume_id());
    assert_eq!(
        machine.volume_of(&machine.root.join("home/x")),
        root_volume_id(),
        "a mount that holds home is the volume home is on"
    );
}

/// macOS can report a mount through its Data volume's spelling of `/`, and a place is compared without it.
#[test]
fn a_mount_named_through_the_data_volume_is_a_mount_all_the_same() {
    let mut machine = machine("data-volume");
    let through_data =
        |place: &Path| Path::new("/System/Volumes/Data").join(place.strip_prefix("/").expect("absolute"));
    let (fuse, usb) = (machine.root.join("home/fuse"), machine.root.join("home/usb"));
    machine
        .volumes
        .volumes
        .push(fact("vol-usb", &through_data(&usb), VolumeKind::Local));
    machine.mounts = Some(vec![
        "/".into(),
        "/System/Volumes/Data".into(),
        through_data(&fuse),
        usb.clone(),
    ]);
    assert_ne!(machine.volume_of(&fuse.join("x")), root_volume_id());
    assert_eq!(machine.volume_of(&usb.join("x")), VolumeId::from_wire("vol-usb"));
    assert_eq!(machine.volume_of(&machine.root.join("home/x")), root_volume_id());
}

#[test]
fn a_missing_fact_means_no_scope() {
    let mut machine = machine("missing");
    assert!(machine.read().is_some());
    assert!(machine.read_as(machine.root.join("nobody")).is_none(), "no home");
    assert!(machine.read_as("/".into()).is_none(), "home is the whole disk");
    let usb = machine.root.join("usb");
    machine.mounts = Some(vec!["/".into(), usb.clone()]);
    machine.volumes.volumes.push(fact("root", &usb, VolumeKind::Local));
    assert!(machine.read().is_none(), "two volumes under one id");
    machine.volumes.volumes.pop();
    machine.mounts = None;
    assert!(machine.read().is_none(), "no mount table");
}

/// `~/Documents` moved into a synced folder by a link: neither name for it goes around its row.
#[test]
fn a_linked_lent_folder_is_held_by_both_its_places() {
    let home = {
        let machine = machine("linked");
        let home = machine.root.join("home");
        std::fs::remove_dir(home.join("Documents")).expect("an empty folder");
        std::fs::create_dir_all(home.join("Synced/Docs")).expect("a folder");
        symlink(home.join("Synced/Docs"), home.join("Documents")).expect("a link");
        let anchors = anchors_of(&home.join("Documents"), &home, &home, Folding::Exact);
        assert_eq!(
            anchors.iter().map(PhysicalPath::as_path).collect::<Vec<_>>(),
            [home.join("Documents"), home.join("Synced/Docs")]
        );
        home
    };
    // One that's home itself, or on another drive, is no part of the Home row.
    assert!(anchors_of(&home, &home, &home, Folding::Exact).is_empty());
    assert!(anchors_of(Path::new("/nowhere/Documents"), &home, &home, Folding::Exact).is_empty());
}

/// `/home` is a link on some systems, so the way to home as it's spelled leads through a place outside.
#[test]
fn a_home_reached_through_a_link_is_walked_from_where_it_really_is() {
    let machine = machine("home-link");
    symlink(&machine.root, machine.root.join("spelled")).expect("a link");
    let spelled = machine.root.join("spelled/home");
    let (_, ground) = machine.read_as(spelled.clone()).expect("a ground");
    let request = |path: &Path| RequestSteps {
        start: root_of(path),
        steps: steps_of(path).collect(),
    };
    assert_eq!(
        ground.starting_from_the_real_home(request(&spelled.join("x/y"))),
        request(&machine.root.join("home/x/y"))
    );
    let elsewhere = request(&machine.root.join("spelled/other"));
    assert_eq!(ground.starting_from_the_real_home(elsewhere.clone()), elsewhere);
}

/// The rules per OS, each on every OS the cells run on.
#[test]
fn each_os_names_its_own_lent_folders_and_only_a_mac_carves_out_library_and_the_trash() {
    let home = Path::new("/Users/test_user_1");
    let mac = lent_folders(Os::Macos, home, KnownFolders::default());
    assert_eq!(mac.len(), LentFolder::ALL.len(), "a row each");
    assert_eq!(carve_outs(Os::Macos, home), [home.join("Library"), home.join(".Trash")]);
    let known = KnownFolders {
        documents: Some("/home/test_user_1/Dokumente".into()),
        ..KnownFolders::default()
    };
    for os in [Os::Linux, Os::Windows] {
        let lent = lent_folders(os, home, known.clone());
        assert!(
            !lent.iter().any(|(folder, _)| *folder == LentFolder::Cloud),
            "no cloud row"
        );
        assert!(lent.contains(&(LentFolder::Documents, known.documents.clone().into_iter().collect())));
        assert!(
            lent.contains(&(LentFolder::Downloads, vec![home.join("Downloads")])),
            "a folder the OS doesn't name is where it usually is, never plain home ground"
        );
        assert!(carve_outs(os, home).is_empty());
    }
}

#[test]
fn this_computer_has_a_ground_of_its_own() {
    let volumes = VolumeFacts {
        volumes: vec![fact("root", Path::new("/"), VolumeKind::Local)],
        mount_areas: Vec::new(),
    };
    let (_, ground) = read_this_computer(&volumes, &|_| true).expect("a home and a mount table");
    let home = dirs::home_dir()
        .and_then(|home| home.canonicalize().ok())
        .expect("a home");
    assert_eq!(
        ground.volume_at(&home.join("x")).expect("a place").0.volume,
        root_volume_id()
    );
}

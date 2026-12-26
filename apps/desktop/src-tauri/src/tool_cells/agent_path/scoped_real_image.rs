//! The scoped door over a drive macOS really mounted, under `/Volumes`.
//!
//! `#[ignore]`d: it attaches a real APFS image. Hand-run with
//! `cargo nextest run -p cmdr --run-ignored only -E 'test(tool_cells::agent_path::real_image::)'`, or through
//! `pnpm check disk-images`.

use std::os::unix::fs::symlink;

use cmdr_agent_tools::place::VolumeKind;
use cmdr_fs::testing::disk_images::{DiskImage, DiskImageSession, ImageSpec};
use cmdr_grants::{BroadPlaces, GrantPlaces};

use crate::tool_cells::grant_rig::{Given, rig_with};
use cmdr_tools::testing::agent_path::Use;
use cmdr_tools::testing::agent_path::scoped::*;
use cmdr_tools::testing::hosted;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "attaches a real APFS disk image via hdiutil; run with --run-ignored"]
async fn a_mounted_drive_is_reached_and_its_neighbors_are_not() {
    let session = DiskImageSession::acquire();
    let image = DiskImage::attach(&session, ImageSpec::Apfs).expect("attach the image");
    let mount = image.volumes()[0].mount_point.to_string_lossy().into_owned();
    std::fs::create_dir(format!("{mount}/Work")).expect("a folder");
    let rig = rig_with(
        "real-drive",
        |_| Given {
            places: GrantPlaces::Broad {
                places: BroadPlaces {
                    external_drives: true,
                    ..BroadPlaces::NONE
                },
            },
            contents: false,
        },
        |mounts| mounts.known("usb", VolumeKind::Local, &mount),
    );
    symlink(rig.home("Documents"), format!("{mount}/out")).expect("a link");
    symlink("/Volumes", format!("{mount}/up")).expect("a link");
    let host = hosted::host(rig.app.handle());
    let door = ScopedDoor::open(rig.scope(), &host).await.expect("a door");
    for (text, inside) in [
        (mount.clone(), true),
        (format!("{mount}/work"), true),
        (format!("/volumes{}/Work", mount.trim_start_matches("/Volumes")), true),
        ("/Volumes".into(), false),
        ("/Volumes/Macintosh HD".into(), false),
        (format!("{mount}/out/x"), false),
        (format!("{mount}/up/Macintosh HD/Users"), false),
        (format!("{mount}/../Macintosh HD/Users"), false),
        (rig.text("Work"), false),
    ] {
        let found = door
            .find(&text, Use::Read, None)
            .await
            .unwrap_or_else(|refusal| panic!("{text}: {refusal:?}"));
        assert_eq!(matches!(found, Found::Inside { .. }), inside, "{text}: {found:?}");
    }
}

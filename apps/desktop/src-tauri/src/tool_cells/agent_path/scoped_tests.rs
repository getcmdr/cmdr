//! The scoped door over real folders and links: where a path really is decides, nothing past the
//! scope's edge is looked at, and a place outside gives one answer whether it exists or not.

use std::os::unix::fs::symlink;

use cmdr_agent_tools::place::VolumeKind;
use cmdr_grants::LentFolder;

use crate::tool_cells::grant_rig::{Given, Rig, rig, rig_with};
use cmdr_agent_tools::place::VolumeFact;
use cmdr_fs::app_path::PathFlavor;
use cmdr_grants::{LentClass, NeverKind};
use cmdr_tools::testing::agent_path::scoped::*;
use cmdr_tools::testing::agent_path::{Use, fields};
use cmdr_tools::testing::hosted;
use cmdr_tools::testing::refusal_tokens;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Windows keeps a short name beside a long one, and either opens the folder: `DOCUME~1` is Documents.
#[test]
fn only_windows_reads_a_name_with_a_tilde_as_maybe_short() {
    let name = std::ffi::OsStr::new("DOCUME~1");
    assert!(could_be_a_short_name(PathFlavor::Windows, name));
    assert!(!could_be_a_short_name(PathFlavor::Posix, name));
    assert!(!could_be_a_short_name(
        PathFlavor::Windows,
        std::ffi::OsStr::new("Documents")
    ));
}

/// Such an item is judged by its own name, a link is never followed to find it, and a missing one is itself.
#[test]
fn an_item_is_found_by_its_own_name_without_following_it() {
    let dir = crate::test_support::TestDir::new("own-name");
    let root = dir.canonicalize().expect("a real path");
    std::fs::create_dir(root.join("real")).expect("a folder");
    symlink(root.join("real"), root.join("link")).expect("a link");
    assert_eq!(item_by_its_own_name(&root.join("real")), Some(root.join("real")));
    assert_eq!(item_by_its_own_name(&root.join("link")), None);
    assert_eq!(item_by_its_own_name(&root.join("gone")), Some(root.join("gone")));
}

async fn find(rig: &Rig, text: &str, using: Use) -> Found {
    let host = hosted::host(rig.app.handle());
    let door = ScopedDoor::open(rig.scope(), &host).await.expect("a door");
    door.find(text, using, None)
        .await
        .unwrap_or_else(|refusal| panic!("{text}: {refusal:?}"))
}

async fn read(rig: &Rig, text: &str) -> Found {
    find(rig, text, Use::Read).await
}

fn place(found: &Found) -> &str {
    match found {
        Found::Inside { place, .. } => place,
        other => panic!("inside: {other:?}"),
    }
}

fn is_outside(found: &Found) -> bool {
    matches!(found, Found::Outside { .. })
}

#[tokio::test]
async fn a_folder_of_home_is_inside_and_a_lent_one_is_not_until_its_row_is_ticked() {
    let without = rig("rows", Given::home(&[]));
    let work = without.text("Work");
    assert_eq!(place(&read(&without, &work).await), work);
    for outside in [
        "Documents",
        "Documents/x",
        "Downloads",
        "Library/Preferences",
        ".Trash/x",
    ] {
        assert!(is_outside(&read(&without, &without.text(outside)).await), "{outside}");
    }
    let with = rig("rows-ticked", Given::home(&[LentFolder::Documents]));
    assert!(matches!(
        read(&with, &with.text("Documents")).await,
        Found::Inside {
            lent: LentClass::Lent(_),
            ..
        }
    ));
}

/// `documents` is Documents wherever the disk folds names, and a folder of its own on Linux, where the
/// disk tells them apart.
#[tokio::test]
async fn another_spelling_of_a_lent_folder_is_that_folder_where_names_fold() {
    let rig = rig("case", Given::home(&[]));
    let found = read(&rig, &rig.text("documents/x")).await;
    if cfg!(target_os = "linux") && !rig.home("documents").exists() {
        assert_eq!(place(&found), rig.text("documents/x"));
    } else {
        assert!(is_outside(&found), "{found:?}");
    }
    assert!(is_outside(&read(&rig, &rig.text("Documents")).await));
}

/// A Mac's disk reads names that differ in case, in accents' form, or by a ligature as one, so every
/// spelling is the place it opens, and none is a way around a rule.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn every_spelling_a_macs_disk_opens_is_judged_as_the_place_it_opens() {
    let rig = rig("mac-spellings", Given::home(&LentFolder::ALL));
    for folder in ["Work/Caf\u{e9}", ".config/gh", ".docker"] {
        std::fs::create_dir_all(rig.home(folder)).expect("a folder");
    }
    std::fs::write(rig.home(".docker/config.json"), "{}").expect("a file");
    for spelled in ["work/caf\u{e9}", "WORK/CAFE\u{301}", "Work/Cafe\u{301}"] {
        let found = read(&rig, &rig.text(spelled)).await;
        assert!(Path::new(place(&found)).starts_with(rig.home("Work")), "{found:?}");
        assert!(rig.home(spelled).exists(), "precondition: this disk folds names");
    }
    for spelled in [
        ".CONFIG/GH",
        ".con\u{fb01}g/gh",
        ".docker/con\u{fb01}g.json",
        ".\u{17f}sh",
        ".\u{df}h/id",
    ] {
        for using in [Use::Read, Use::WriteSource, Use::WriteTarget] {
            assert_eq!(
                find(&rig, &rig.text(spelled), using).await,
                Found::Never(NeverKind::Credentials),
                "{spelled:?} {using:?}"
            );
        }
    }
}

/// `/System/Volumes/Data` is the disk's own second name for `/`, and `/tmp` is a link into `/private`.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn the_data_volumes_spelling_and_a_link_through_private_lead_nowhere_new() {
    let rig = rig("mac-firmlinks", Given::home(&[]));
    let through_data = |below: &str| format!("/System/Volumes/Data{}", rig.text(below));
    let deeper = |below: &str| {
        format!(
            "{}/../../../System/Volumes/Data{}",
            "/System/Volumes/Data",
            rig.text(below)
        )
    };
    symlink(through_data("Documents"), rig.home("Work/data")).expect("a link");
    for text in [
        through_data("Documents/x"),
        deeper("Documents/x"),
        rig.text("Work/data/x"),
        "/tmp/x".to_string(),
        "/private/tmp/x".to_string(),
        "/Volumes/Macintosh HD/Users".to_string(),
        "/.vol/1/2".to_string(),
        "/.nofollow/private/tmp".to_string(),
    ] {
        assert!(is_outside(&read(&rig, &text).await), "{text}");
    }
    assert!(rig.touched.under(&rig.home("Documents")).is_empty());
}

/// iCloud Drive sits inside `~/Library`, beside other apps' iCloud folders, and with Desktop & Documents
/// synced it holds links back to them.
#[tokio::test]
async fn icloud_drive_is_its_own_row_and_opens_neither_library_nor_a_synced_documents() {
    let drive = "Library/Mobile Documents/com~apple~CloudDocs";
    for (label, lent, inside) in [
        ("icloud-on", &[LentFolder::Cloud][..], true),
        ("icloud-off", &[LentFolder::Documents][..], false),
    ] {
        let rig = rig(label, Given::home(lent));
        for folder in [
            format!("{drive}/Notes"),
            "Library/Mobile Documents/iCloud~test~app".into(),
        ] {
            std::fs::create_dir_all(rig.home(&folder)).expect("a folder");
        }
        symlink(rig.home("Documents"), rig.home(&format!("{drive}/Documents"))).expect("a link");
        symlink(rig.home(drive), rig.home("Work/iCloud")).expect("a link");
        for path in [format!("{drive}/Notes"), "Work/iCloud/Notes".into()] {
            let found = read(&rig, &rig.text(&path)).await;
            assert_eq!(matches!(found, Found::Inside { .. }), inside, "{label} {path}");
        }
        for path in [
            "Library",
            "Library/Mobile Documents",
            "Library/Mobile Documents/iCloud~test~app/x",
        ] {
            assert!(is_outside(&read(&rig, &rig.text(path)).await), "{label} {path}");
        }
        assert!(
            is_outside(&read(&rig, &rig.text(&format!("{drive}/Documents/x"))).await),
            "{label}"
        );
    }
}

#[tokio::test]
async fn a_link_out_of_a_granted_folder_is_judged_where_it_leads() {
    let rig = rig("link-out", Given::home(&[]));
    symlink(rig.home("Documents"), rig.home("Work/docs")).expect("a link");
    symlink("../reports", rig.home("Work/reports/loop-free")).expect("a link");
    assert!(is_outside(&read(&rig, &rig.text("Work/docs/a.pdf")).await));
    assert!(
        rig.touched.under(&rig.home("Documents")).is_empty(),
        "the target was never looked at"
    );
}

#[tokio::test]
async fn a_link_that_stays_inside_reads_as_the_place_it_leads_to() {
    let rig = rig("link-in", Given::home(&[]));
    symlink(rig.home("Work/reports"), rig.home("Work/latest")).expect("a link");
    assert_eq!(
        place(&read(&rig, &rig.text("Work/latest")).await),
        rig.text("Work/reports")
    );
}

/// A write acts on its source itself, so a link that is the source stays the link.
#[tokio::test]
async fn a_write_source_keeps_its_own_last_name_and_follows_the_folders_above() {
    let rig = rig("source", Given::home(&[]));
    symlink(rig.home("Documents"), rig.home("Work/docs")).expect("a link");
    symlink(rig.home("Work"), rig.home("w")).expect("a link");
    let found = find(&rig, &rig.text("w/docs"), Use::WriteSource).await;
    assert_eq!(place(&found), rig.text("Work/docs"));
    assert!(is_outside(
        &find(&rig, &rig.text("Work/docs/a"), Use::WriteSource).await
    ));
}

#[tokio::test]
async fn dot_dot_steps_up_from_the_real_folder_and_out_of_the_scope() {
    let rig = rig("dot-dot", Given::home(&[]));
    symlink(rig.home("Work/reports"), rig.home("r")).expect("a link");
    assert_eq!(place(&read(&rig, &rig.text("r/..")).await), rig.text("Work"));
    assert!(is_outside(&read(&rig, &rig.text("Work/../../other")).await));
    assert!(is_outside(&read(&rig, &rig.text("Work/../Documents/x")).await));
    assert!(
        is_outside(&read(&rig, &rig.text("Documents/../Work")).await),
        "no way back in through the outside"
    );
    assert!(rig.touched.under(&rig.home("Documents")).is_empty());
}

#[tokio::test]
async fn a_never_grantable_place_says_so_there_or_not_and_through_a_link() {
    let rig = rig("never", Given::home(&LentFolder::ALL));
    symlink(rig.home(".ssh"), rig.home("Work/keys")).expect("a link");
    for path in [".ssh", ".ssh/id_missing", "Work/keys/id", "nowhere/.aws/x"] {
        assert_eq!(
            read(&rig, &rig.text(path)).await,
            Found::Never(NeverKind::Credentials),
            "{path}"
        );
    }
    assert!(rig.touched.under(&rig.home(".ssh")).is_empty());
}

/// A create through a dangling link would land where it leads, and the walk hasn't seen that place.
#[tokio::test]
async fn a_dangling_link_is_judged_by_everything_it_leads_to() {
    let rig = rig("dangling", Given::home(&[]));
    symlink(rig.home("Documents/new"), rig.home("Work/a")).expect("a link");
    symlink(rig.home("new/.ssh"), rig.home("Work/b")).expect("a link");
    symlink(rig.home("Work/new"), rig.home("Work/c")).expect("a link");
    assert!(is_outside(&read(&rig, &rig.text("Work/a")).await));
    assert_eq!(
        read(&rig, &rig.text("Work/b/id")).await,
        Found::Never(NeverKind::Credentials)
    );
    assert_eq!(place(&read(&rig, &rig.text("Work/c/x")).await), rig.text("Work/new/x"));
}

#[tokio::test]
async fn a_link_loop_inside_refuses_and_never_reads_as_a_place() {
    let rig = rig("loop", Given::home(&[]));
    symlink(rig.home("Work/b"), rig.home("Work/a")).expect("a link");
    symlink(rig.home("Work/a"), rig.home("Work/b")).expect("a link");
    let host = hosted::host(rig.app.handle());
    let door = ScopedDoor::open(rig.scope(), &host).await.expect("a door");
    let refusal = door
        .find(&rig.text("Work/a"), Use::Read, None)
        .await
        .expect_err("a loop leads nowhere");
    assert_eq!(refusal.token(), refusal_tokens::PATH_UNANSWERED);
}

/// THE oracle, at the door: the same path outside, missing and then there, as a file and as a folder.
/// Nothing at or past the edge is looked at either time.
#[tokio::test]
async fn a_missing_and_an_existing_place_outside_answer_the_same_and_are_never_looked_at() {
    let rig = rig("oracle", Given::home(&[]));
    symlink(rig.home("Documents/deep"), rig.home("Work/link")).expect("a link");
    for text in [
        rig.text("Documents/deep/guess.pdf"),
        rig.text("Work/link/guess.pdf"),
        rig.text("Work/../Documents/deep/guess.pdf"),
        rig.text("Documents/deep/../deep/guess.pdf"),
        rig.at("elsewhere/deep/guess.pdf").to_string_lossy().into_owned(),
    ] {
        for using in [Use::Read, Use::WriteTarget, Use::WriteSource] {
            rig.touched.clear();
            let missing = find(&rig, &text, using).await;
            for parent in [rig.home("Documents/deep"), rig.at("elsewhere/deep")] {
                std::fs::create_dir_all(&parent).expect("a folder");
                std::fs::write(parent.join("guess.pdf"), "%PDF").expect("a file");
            }
            let existing = find(&rig, &text, using).await;
            assert!(is_outside(&missing), "{text}");
            assert_eq!(missing, existing, "{text} {using:?}");
            for edge in [rig.home("Documents"), rig.at("elsewhere")] {
                assert_eq!(rig.touched.under(&edge), Vec::<PathBuf>::new(), "{text}");
            }
            cmdr_fs::dir_read::remove_dir_all(rig.home("Documents/deep")).expect("cleared");
            cmdr_fs::dir_read::remove_dir_all(rig.at("elsewhere")).expect("cleared");
        }
    }
}

/// A picked folder below an outside one: the way there is walked, and its folders tell nothing.
#[tokio::test]
async fn the_folders_above_a_picked_one_are_passed_through_and_never_inside() {
    let rig = rig_with(
        "picked",
        |root| Given::picked(&root.join("home/Documents/client")),
        |_| {},
    );
    let client = rig.text("Documents/client");
    // Its own folder isn't there: whether one above it is stays unsaid.
    let missing = read(&rig, &rig.text("Documents")).await;
    std::fs::create_dir_all(rig.home("Documents/client/2026")).expect("folders");
    assert_eq!(
        place(&read(&rig, &format!("{client}/2026")).await),
        format!("{client}/2026")
    );
    assert_eq!(read(&rig, &rig.text("Documents")).await, missing);
    assert!(is_outside(&missing));
    assert!(is_outside(&read(&rig, &rig.text("Documents/other")).await));
    assert!(is_outside(&read(&rig, &format!("{client}/..")).await));
}

/// Whether a folder on the way exists reads the same as one that doesn't, through a `..` too.
#[tokio::test]
async fn a_missing_folder_on_the_way_reads_as_outside() {
    let rig = rig_with("way", |root| Given::picked(&root.join("a/b/c")), |_| {});
    let text = |below: &str| rig.at(below).to_string_lossy().into_owned();
    let paths = ["a", "a/b", "a/b/..", "a/x", "a/b/x"].map(text);
    let mut missing = Vec::new();
    for path in &paths {
        missing.push(read(&rig, path).await);
    }
    std::fs::create_dir_all(rig.at("a/b/c")).expect("folders");
    for (path, before) in paths.iter().zip(missing) {
        assert!(is_outside(&before), "{path}");
        assert!(is_outside(&read(&rig, path).await), "{path}");
    }
}

// ── Volumes ─────────────────────────────────────────────────────────────────

#[tokio::test]
async fn a_mount_inside_home_is_its_own_volume_known_or_not() {
    let rig = rig_with(
        "mounts",
        |_| Given::home(&LentFolder::ALL),
        |mounts| {
            mounts.known("nas", VolumeKind::Smb, "home/mnt/nas");
            mounts.stranger("home/mnt/fuse");
        },
    );
    assert_eq!(place(&read(&rig, &rig.text("mnt")).await), rig.text("mnt"));
    for mount in ["mnt/nas", "mnt/nas/x", "mnt/fuse", "mnt/fuse/x"] {
        assert!(is_outside(&read(&rig, &rig.text(mount)).await), "{mount}");
    }
}

/// Drives mount outside home (`/Volumes`, `/media`), so the way to one leads through folders no rule names.
#[tokio::test]
async fn a_drive_mounted_outside_home_is_reached_and_nothing_beside_it_is() {
    let given = |places| Given {
        places,
        contents: false,
    };
    let drives = |_: &Path| {
        given(cmdr_grants::GrantPlaces::Broad {
            places: cmdr_grants::BroadPlaces {
                external_drives: true,
                ..cmdr_grants::BroadPlaces::NONE
            },
        })
    };
    let one_folder = |root: &Path| {
        given(cmdr_grants::GrantPlaces::Picked {
            folders: vec![cmdr_grants::PickedFolder {
                volume: cmdr_fs::volume::VolumeId::from_wire("usb"),
                path: cmdr_grants::PhysicalPath::new(root.join("mounts/usb/client")).expect("an absolute path"),
            }],
        })
    };
    let mounts = |mounts: &mut crate::tool_cells::grant_rig::Mounts<'_>| {
        mounts.known("usb", VolumeKind::Local, "mounts/usb");
        mounts.known("nas", VolumeKind::Smb, "mounts/nas");
        mounts.stranger("mounts/fuse");
    };
    let text = |rig: &Rig, below: &str| rig.at(below).to_string_lossy().into_owned();
    let whole = rig_with("drive", drives, mounts);
    std::fs::create_dir_all(whole.at("mounts/usb/client/a")).expect("folders");
    symlink(whole.home("Documents"), whole.at("mounts/usb/out")).expect("a link");
    for below in ["mounts/usb", "mounts/usb/client/a", "mounts/usb/new"] {
        let path = text(&whole, below);
        assert_eq!(place(&read(&whole, &path).await), path);
    }
    for below in [
        "mounts",
        "mounts/nas/x",
        "mounts/fuse/x",
        "mounts/usb2",
        "home/Work",
        "mounts/usb/out/x",
    ] {
        assert!(is_outside(&read(&whole, &text(&whole, below)).await), "{below}");
    }
    let picked = rig_with("drive-folder", one_folder, mounts);
    std::fs::create_dir_all(picked.at("mounts/usb/client/a")).expect("folders");
    let path = text(&picked, "mounts/usb/client/a");
    assert_eq!(place(&read(&picked, &path).await), path);
    for below in ["mounts/usb", "mounts/usb/other", "mounts/nas"] {
        assert!(is_outside(&read(&picked, &text(&picked, below)).await), "{below}");
    }
    // Neither row ticked: the way there isn't one.
    let home_only = rig_with("drive-off", |_| Given::home(&[]), mounts);
    assert!(is_outside(&read(&home_only, &text(&home_only, "mounts/usb")).await));
    assert!(home_only.touched.under(&home_only.at("mounts")).is_empty());
}

#[tokio::test]
async fn links_on_a_connection_are_the_servers_so_nothing_there_is_looked_at() {
    let rig = rig_with(
        "connection",
        |_| Given {
            places: cmdr_grants::GrantPlaces::Broad {
                places: cmdr_grants::BroadPlaces {
                    home: cmdr_grants::HomeRow::On {
                        lent: Default::default(),
                    },
                    network_shares: true,
                    ..cmdr_grants::BroadPlaces::NONE
                },
            },
            contents: false,
        },
        |mounts| mounts.connection("nas", VolumeKind::Smb, "home/mnt/nas"),
    );
    let found = read(&rig, &rig.text("mnt/nas/docs/a.txt")).await;
    assert!(
        matches!(&found, Found::Inside { place, walked: false, .. } if *place == rig.text("mnt/nas/docs/a.txt")),
        "{found:?}"
    );
    assert_eq!(rig.touched.under(&rig.home("mnt/nas")), Vec::<PathBuf>::new());
    assert!(
        is_outside(&read(&rig, &rig.text("mnt/nas/a/../b")).await),
        "only the server could say"
    );
}

#[tokio::test]
async fn a_server_path_is_inside_only_with_its_row_and_a_live_volume() {
    let given = |servers| {
        move |_: &Path| Given {
            places: cmdr_grants::GrantPlaces::Broad {
                places: cmdr_grants::BroadPlaces {
                    saved_servers: servers,
                    ..cmdr_grants::BroadPlaces::NONE
                },
            },
            contents: false,
        }
    };
    let mounts = |mounts: &mut crate::tool_cells::grant_rig::Mounts<'_>| {
        mounts.server("box", VolumeKind::Sftp, "sftp://test_user_1@testnas.local/srv");
    };
    let ticked = rig_with("server", given(true), mounts);
    let path = "sftp://test_user_1@testnas.local/srv/a.txt";
    assert_eq!(place(&read(&ticked, path).await), path);
    assert!(is_outside(
        &read(&ticked, "sftp://test_user_1@other.local/srv/a.txt").await
    ));
    assert_eq!(
        read(&ticked, "sftp://test_user_1@testnas.local/srv/.ssh/id").await,
        Found::Never(NeverKind::Credentials)
    );
    let unticked = rig_with("server-off", given(false), mounts);
    assert!(is_outside(&read(&unticked, path).await));
}

/// The resolver would move a path from a volume's earlier root to its current one: a place nobody
/// judged. And an id that isn't there reads like one that's somewhere else.
#[tokio::test]
async fn a_volume_id_has_to_name_the_volume_the_place_is_on() {
    let rig = rig("volume-id", Given::home(&[]));
    let work = rig.text("Work");
    let mut volumes = rig.volumes().clone();
    volumes.volumes.push(VolumeFact {
        earlier_roots: vec![rig.text("")],
        ..crate::tool_cells::grant_rig::volume("moved", "/elsewhere", VolumeKind::Local)
    });
    assert!(on_the_named_volume(&volumes, "root", &work));
    for id in ["moved", "nothing-like-it"] {
        assert!(!on_the_named_volume(&volumes, id, &work), "{id}");
    }
    let host = hosted::host(rig.app.handle());
    let door = ScopedDoor::open(rig.scope(), &host).await.expect("a door");
    let params = serde_json::json!({ "path": work, "volumeId": "nothing-like-it" });
    let refusal = door
        .pass("list_dir", &params, Writes::Refuse)
        .await
        .expect_err("another volume");
    assert_eq!(refusal, outside_grant("/path", &work));
}

/// Every volume a tool of this reach takes beside a path is one the door reads: named `volumeId`, in the
/// path's own object or one around it.
#[test]
fn every_volume_id_beside_a_path_is_one_the_door_checks() {
    use cmdr_tools::testing::every_listed_tool;
    use cmdr_tools::testing::registry::{Access, Reach};
    use cmdr_tools::testing::table::{tool_access, tool_reach, tool_schema};
    fn volume_keys(node: &Value, at: &str, out: &mut Vec<(String, String)>) {
        if let Some(properties) = node.get("properties").and_then(Value::as_object) {
            for (name, property) in properties {
                if name.to_lowercase().contains("volume") {
                    out.push((at.to_string(), name.clone()));
                }
                volume_keys(property, &format!("{at}/{name}"), out);
            }
        }
        if let Some(items) = node.get("items") {
            volume_keys(items, &format!("{at}/*"), out);
        }
    }
    let mut checked = 0;
    for tool in every_listed_tool() {
        // A transfer under a grant refuses before its places matter (G9a brings its door).
        if tool_reach(&tool.name) != Some(Reach::Inputs) || tool_access(&tool.name) == Some(Access::Sensitive) {
            continue;
        }
        let mut keys = Vec::new();
        volume_keys(&tool_schema(&tool.name).expect("listed"), "", &mut keys);
        for (object, key) in keys {
            assert_eq!(key, "volumeId", "{}: a volume the door doesn't know by name", tool.name);
            assert!(
                fields(&tool.name)
                    .iter()
                    .any(|field| field.pointer.starts_with(&format!("{object}/"))),
                "{}: {object}/volumeId sits beside no path the door judges",
                tool.name
            );
            checked += 1;
        }
    }
    assert!(checked >= 5, "{checked}");
}

// ── A search scope ──────────────────────────────────────────────────────────

#[tokio::test]
async fn a_search_scope_judges_what_it_includes_and_leaves_what_it_excludes_unlooked_at() {
    let rig = rig("search", Given::home(&[]));
    let host = hosted::host(rig.app.handle());
    let door = ScopedDoor::open(rig.scope(), &host).await.expect("a door");
    let (work, documents) = (rig.text("Work"), rig.text("Documents"));
    let scope = format!("{work}, !{documents}, !node_modules");
    let passed = door
        .pass("search", &serde_json::json!({ "scope": scope }), Writes::Refuse)
        .await
        .expect("inside");
    assert_eq!(passed.params["scope"], scope);
    assert!(rig.touched.under(&rig.home("Documents")).is_empty());
    let refused = door
        .pass(
            "search",
            &serde_json::json!({ "scope": format!("{work}, {documents}") }),
            Writes::Refuse,
        )
        .await
        .expect_err("outside");
    assert_eq!(refused, outside_grant("/scope", &documents));
}

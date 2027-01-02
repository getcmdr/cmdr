//! The operations of `share_links_tests.rs` on real shares a real mount serves, so nothing about
//! the server or the mount is played.
//!
//! `SMB_MOUNTED_SHARES` names them as `port/share=/path/of/the/mount`, separated by `;`: guest
//! shares over `/share` in a local container (`crates/cmdr-smb/DETAILS.md` § "Which servers name a
//! link" has the recipe), mounted by GVFS, `cifs`, or macOS. Unset, the cells skip themselves.

#![allow(clippy::print_stdout, reason = "what each server did is the point of a run by hand")]

use super::*;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::VolumeId;

/// One real share, mounted, with `{elsewhere, picked/link -> ../elsewhere}` in a folder of its own.
struct Mounted {
    port: String,
    dir: String,
    engine: TestOperations,
    at: PathBuf,
    disk: TestDir,
}

fn docker(args: &[&str]) -> String {
    let out = std::process::Command::new("docker")
        .args(args)
        .output()
        .expect("this cell needs the `docker` CLI");
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

impl Mounted {
    fn named() -> Vec<(String, PathBuf)> {
        let named = std::env::var("SMB_MOUNTED_SHARES").unwrap_or_default();
        let one = |entry: &str| {
            let (server, mount) = entry.split_once('=').expect("port/share=/path");
            (server.to_string(), PathBuf::from(mount))
        };
        named.split(';').filter(|entry| !entry.is_empty()).map(one).collect()
    }

    /// `why` keeps the share on its mount.
    async fn new(name: &str, mount: &Path, what: &str, why: Option<LinkDoubt>) -> Self {
        let (port, share) = name.split_once('/').expect("port/share");
        let number: u16 = port.parse().expect("a port");
        let disk = TestDir::new(&format!("share-links-mounted-{what}"));
        let dir = format!("cmdr-{}", disk.file_name().expect("named").to_string_lossy());
        let engine = TestOperations::new();
        engine.register_local_root();
        let mounted = Arc::new(cmdr_local::LocalVolume::local_folder(
            share,
            mount.to_path_buf(),
            crate::host::testing::pane_order_host(),
        ));
        engine.volumes().register(&test_volume_id(SHARE), mounted);
        let direct = match why {
            Some(why) => Err(why),
            None => {
                let direct = cmdr_smb::volume::connect_smb_volume(
                    share,
                    cmdr_smb::volume::MountAnchor::at_share_root(mount.to_path_buf()),
                    &cmdr_fs::volume::smb_volume_id("127.0.0.1", number, share),
                    cmdr_smb::volume::SmbConnectionParams::new("127.0.0.1", share, number, None, None),
                    cmdr_fs::volume::host::VolumeHost::detached(),
                )
                .await
                .expect("the server answers");
                Ok(Arc::new(direct) as Arc<dyn Volume>)
            }
        };
        engine
            .volumes()
            .play_share(&test_volume_id(SHARE), &app_path_of(mount), direct);
        let this = Self {
            port: port.to_string(),
            at: mount.join(&dir),
            dir,
            engine,
            disk,
        };
        this.on_server(
            "mkdir -p elsewhere/deep picked/sub target/picked/link && echo keep > elsewhere/keep.txt \
             && echo below > elsewhere/deep/below.txt && echo own > picked/own.txt \
             && echo more > picked/sub/more.txt && ln -s ../elsewhere picked/link && chmod -R a+rwX .",
        );
        this
    }

    fn on_server(&self, script: &str) -> String {
        let container = docker(&[
            "ps",
            "--filter",
            &format!("publish={}", self.port),
            "--format",
            "{{.Names}}",
        ]);
        let at = format!("/share/{}", self.dir);
        docker(&[
            "exec",
            container.trim(),
            "sh",
            "-c",
            &format!("mkdir -p {at} && cd {at} && {script}"),
        ])
    }

    fn target_is_whole(&self) -> bool {
        self.on_server("cat elsewhere/keep.txt elsewhere/deep/below.txt 2>/dev/null; ls elsewhere 2>/dev/null | wc -l")
            == "keep\nbelow\n2\n"
    }

    async fn run(&self, what: &str, accept: bool) -> Result<(), WriteOperationError> {
        let events = Arc::new(CollectorEventSink::new());
        let sink = Arc::clone(&events) as Arc<dyn crate::event_sinks::OperationEventSink>;
        let picked = self.at.join("picked");
        let delete = |path: PathBuf| {
            let config = WriteOperationConfig {
                accept_hidden_links: accept,
                ..WriteOperationConfig::default()
            };
            let on = Some(SHARE.to_string());
            self.engine.delete_files_start(
                Arc::clone(&sink),
                vec![app_path_of(&path)],
                config,
                on.map(VolumeId::from_wire),
                Initiator::User,
                None,
            )
        };
        let config = VolumeCopyConfig {
            accept_hidden_links: accept,
            ..VolumeCopyConfig::default()
        };
        let (share, root) = (SHARE.to_string(), "root".to_string());
        let wire = |path: &Path| app_path_of(path).wire().into_owned();
        let started = match what {
            "delete" => delete(picked).await,
            "delete the link" => delete(picked.join("link")).await,
            "delete the plain folder" => delete(picked.join("sub")).await,
            "move away" => {
                let (from, to) = (vec![app_path_of(&picked)], wire(&self.disk));
                self.engine
                    .start_volume_move(
                        sink,
                        test_volume_id(&share),
                        from,
                        test_volume_id(&root),
                        to,
                        config,
                        Initiator::User,
                        None,
                    )
                    .await
            }
            "merge" => {
                let (from, to) = (vec![app_path_of(&picked)], wire(&self.at.join("target")));
                self.engine
                    .start_volume_move(
                        sink,
                        test_volume_id(&share),
                        from,
                        test_volume_id(&share),
                        to,
                        config,
                        Initiator::User,
                        None,
                    )
                    .await
            }
            "overwrite" => {
                let file = self.disk.join("picked");
                std::fs::write(&file, b"a file now").expect("write");
                let (from, to) = (vec![app_path_of(&file)], wire(&self.at));
                self.engine
                    .start_volume_copy(
                        sink,
                        test_volume_id(&root),
                        from,
                        test_volume_id(&share),
                        to,
                        config,
                        Initiator::User,
                        None,
                    )
                    .await
            }
            other => panic!("no such operation: {other}"),
        };
        if let Ok(started) = &started {
            let id = OperationId::from_wire(&started.operation_id);
            let mut answered = 0;
            wait_until_async(WAIT, "the clashes to be answered", || {
                let conflicts = events.conflicts.lock_ignore_poison();
                let asked: Vec<_> = conflicts.iter().skip(answered).map(|clash| clash.conflict_id).collect();
                drop(conflicts);
                for clash in asked {
                    self.engine
                        .resolve_write_conflict(&id, clash, ConflictResolution::Overwrite, false);
                    answered += 1;
                }
                !events.settled.lock_ignore_poison().is_empty()
            })
            .await;
        }
        Rig::outcome(&events, started).await
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        self.on_server("rm -rf ./* && rmdir $PWD");
    }
}

const OPERATIONS: [&str; 5] = ["delete", "delete the link", "move away", "merge", "overwrite"];

/// Without the person's word, no operation takes a file a link leads to, whatever the server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires Samba containers with their shares mounted, named in SMB_MOUNTED_SHARES"]
async fn smb_integration_no_operation_on_a_real_mount_takes_a_links_target_unasked() {
    for (name, mount) in Mounted::named() {
        for what in OPERATIONS {
            let rig = Mounted::new(&name, &mount, "allowed", None).await;
            let first = rig.run(what, false).await;
            assert!(rig.target_is_whole(), "{name}: {what}: {first:?}");
            // 4.20 and 4.21 act on a link's target over the connection too, and the words say so.
            assert!(
                !matches!(&first, Err(WriteOperationError::PermissionDenied { .. })),
                "{name}: {what}: {first:?}"
            );
            let asked = matches!(&first, Err(WriteOperationError::FoldersMayBeLinks { .. }));
            println!(
                "{name}: {what}: {}",
                if asked { "asks".into() } else { format!("{first:?}") }
            );
            if asked {
                let second = rig.run(what, true).await;
                println!(
                    "{name}: {what}, going on: {second:?}, target whole: {}",
                    rig.target_is_whole()
                );
            }
        }
    }
}

/// Switched off, every one of them refuses and leaves everything as it was, accepted or not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires Samba containers with their shares mounted, named in SMB_MOUNTED_SHARES"]
async fn smb_integration_a_switched_off_share_on_a_real_mount_refuses_everything() {
    for (name, mount) in Mounted::named() {
        for what in OPERATIONS {
            let off = LinkDoubt::SwitchedOffForShare;
            let rig = Mounted::new(&name, &mount, "off", Some(off)).await;
            assert_eq!(doubt_of(rig.run(what, true).await, what), off, "{name}");
            assert!(rig.target_is_whole(), "{name}: {what}");
            assert!(rig.at.join("picked").join("own.txt").exists(), "{name}: {what}");
            assert!(
                rig.at.join("picked").join("sub").join("more.txt").exists(),
                "{name}: {what}"
            );
        }
    }
}

/// A picked or replaced file that is a link, without a connection. Where the mount gives it away
/// (macOS, on a share with named streams), everything stays and the person hears why; elsewhere it
/// goes as ever. A real file beside it, with attributes of its own, is never taken for a link.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires Samba containers with their shares mounted, named in SMB_MOUNTED_SHARES"]
async fn smb_integration_a_link_the_mount_gives_away_is_left_alone() {
    let gives_away = cmdr_fs::dir_read::hidden_loops::gives_away_a_link;
    for (name, mount) in Mounted::named() {
        for (what, through) in ["delete", "move on the share", "move away", "copy over", "move over"]
            .into_iter()
            .flat_map(|what| [(what, SHARE), (what, "root")])
        {
            let off = LinkDoubt::SwitchedOffForShare;
            let rig = Mounted::new(&name, &mount, "given", Some(off)).await;
            rig.on_server(
                "ln -s ../elsewhere/keep.txt picked/file.txt && dd if=/dev/zero of=big bs=1M count=64 \
                 2>/dev/null && ln -s ../big picked/big && chmod -R a+rwX .",
            );
            let at = |file: &str| rig.at.join("picked").join(file);
            #[cfg(target_os = "macos")]
            {
                let set = std::process::Command::new("xattr")
                    .args(["-w", "user.own", "of its own"])
                    .arg(at("own.txt"))
                    .status();
                assert!(set.expect("the `xattr` tool").success(), "{name}");
            }
            assert!(
                !gives_away(&at("own.txt")) && !gives_away(&rig.at.join("elsewhere")),
                "{name}"
            );
            assert!(!gives_away(&mount), "{name}: the top of the share");
            let started = std::time::Instant::now();
            let given = gives_away(&at("big"));
            let took = started.elapsed();
            assert_eq!(given, gives_away(&at("file.txt")), "{name}: whatever the size");
            assert_eq!(given, gives_away(&at("link")), "{name}: a folder too");

            let link = rig.run_on(what, through, "file.txt").await;
            println!("{name}: {what} through {through}: given away {given} ({took:?}), {link:?}");
            if given {
                assert!(
                    matches!(&link, Err(WriteOperationError::LinkOnMount { why, .. }) if *why == off),
                    "{name}: {what}: {link:?}"
                );
                assert!(rig.target_is_whole(), "{name}: {what} through {through}");
                assert_eq!(rig.on_server("readlink picked/file.txt"), "../elsewhere/keep.txt\n");
            } else {
                println!("    target whole: {}", rig.target_is_whole());
            }
            match rig.run_on(what, through, "own.txt").await {
                Ok(()) if what.ends_with("over") => {
                    assert_eq!(std::fs::read(at("own.txt")).expect("landed"), b"new", "{name}: {what}");
                }
                Ok(()) => {}
                // Without named streams, macOS calls a folder unwritable that takes files all the same.
                Err(WriteOperationError::PermissionDenied { .. }) if !given => {}
                Err(e) => panic!("{name}: {what} through {through}: a real file goes as ever: {e:?}"),
            }
        }
    }
}

/// Over the direct connection, a plain folder goes without a word on every server that tells, 4.18
/// to 4.20 among them, and of two that are one folder, both are named (#2439).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires Samba containers with their shares mounted, named in SMB_MOUNTED_SHARES"]
async fn smb_integration_only_a_folder_listed_twice_is_asked_about() {
    for (name, mount) in Mounted::named() {
        let rig = Mounted::new(&name, &mount, "twice", None).await;
        rig.on_server(
            "mkdir photos && echo photo > photos/one.jpg && ln -s photos 'photos link' && chmod -R a+rwX photos",
        );
        let guard = async |folder: &str| {
            let picked = [app_path_of(&rig.at.join(folder))];
            match rig.engine.hidden_links_guard(&test_volume_id(SHARE), &picked).await {
                Some(WriteOperationError::FoldersMayBeLinks { why, same_as, .. }) => Some((why, same_as)),
                None => None,
                other => panic!("{name}: {folder}: {other:?}"),
            }
        };
        let (real, link) = (guard("photos").await, guard("photos link").await);
        println!("{name}: photos: {real:?}, photos link: {link:?}");
        for (asked, other) in [(&real, "photos link"), (&link, "photos")] {
            if let Some((why, same_as)) = asked {
                assert_eq!(*why, LinkDoubt::SameFolder, "{name}");
                assert_eq!(same_as.as_deref(), Some(other), "{name}");
            }
        }
        assert_eq!(real.is_some(), link.is_some(), "{name}: the two are doubted together");
        for plain in ["picked", "picked/sub", "elsewhere"] {
            assert_eq!(guard(plain).await, None, "{name}: {plain}");
        }
        let sub = rig.at.join("picked").join("sub");
        rig.run("delete the plain folder", false).await.expect("no question");
        assert!(!sub.exists() && rig.target_is_whole(), "{name}");
        assert_eq!(rig.on_server("cat photos/one.jpg"), "photo\n", "{name}");
    }
}

impl Mounted {
    /// `what` on `picked/<file>`, or with a new file of its name on top of it.
    async fn run_on(&self, what: &str, through: &str, file: &str) -> Result<(), WriteOperationError> {
        let events = Arc::new(CollectorEventSink::new());
        let sink = Arc::clone(&events) as Arc<dyn crate::event_sinks::OperationEventSink>;
        let (picked, on) = (self.at.join("picked").join(file), through.to_string());
        let wire = |path: &Path| app_path_of(path).wire().into_owned();
        let (user, root) = (Initiator::User, "root".to_string());
        let config = VolumeCopyConfig {
            conflict_resolution: ConflictResolution::Overwrite,
            ..VolumeCopyConfig::default()
        };
        let started = match what {
            "delete" => {
                let sources = vec![app_path_of(&picked)];
                self.engine
                    .delete_files_start(
                        sink,
                        sources,
                        WriteOperationConfig::default(),
                        Some(test_volume_id(&on)),
                        user,
                        None,
                    )
                    .await
            }
            "move on the share" | "move away" => {
                let (to, dest) = match what {
                    "move away" => (root, wire(&self.disk)),
                    _ => (on.clone(), wire(&self.at.join("target"))),
                };
                let from = vec![app_path_of(&picked)];
                self.engine
                    .start_volume_move(
                        sink,
                        test_volume_id(&on),
                        from,
                        test_volume_id(&to),
                        dest,
                        config,
                        user,
                        None,
                    )
                    .await
            }
            _ => {
                let new = self.disk.join(file);
                std::fs::write(&new, b"new").expect("write");
                let (from, dest) = (vec![app_path_of(&new)], wire(&self.at.join("picked")));
                match what {
                    "move over" => {
                        self.engine
                            .start_volume_move(
                                sink,
                                test_volume_id(&root),
                                from,
                                test_volume_id(&on),
                                dest,
                                config,
                                user,
                                None,
                            )
                            .await
                    }
                    _ => {
                        self.engine
                            .start_volume_copy(
                                sink,
                                test_volume_id(&root),
                                from,
                                test_volume_id(&on),
                                dest,
                                config,
                                user,
                                None,
                            )
                            .await
                    }
                }
            }
        };
        Rig::outcome(&events, started).await
    }
}

/// Each call that would act on what a link leads to refuses by itself, whoever makes it, and takes a
/// real file beside it as ever.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "Requires Samba containers with their shares mounted, named in SMB_MOUNTED_SHARES"]
async fn smb_integration_no_single_call_through_a_real_mount_reaches_a_links_target() {
    let gives_away = cmdr_fs::dir_read::hidden_loops::gives_away_a_link;
    for (name, mount) in Mounted::named() {
        let rig = Mounted::new(&name, &mount, "calls", Some(LinkDoubt::SwitchedOffForShare)).await;
        rig.on_server(
            "ln -s ../elsewhere/keep.txt picked/file.txt && : > elsewhere/deep/none && mkdir elsewhere/deep/empty \
             && ln -s ../elsewhere/deep/none picked/none && ln -s ../elsewhere/deep/empty picked/empty \
             && echo a > picked/a && echo b > picked/b && chmod -R a+rwX .",
        );
        let at = |file: &str| rig.at.join("picked").join(file);
        let link = at("file.txt");
        // The target's size changed behind the mount's back.
        let _ = std::fs::symlink_metadata(at("none"));
        rig.on_server("echo filled > elsewhere/deep/none");
        let given = gives_away(&link);
        println!("{name}: given away: {given}");
        assert_eq!(
            given,
            gives_away(&at("none")),
            "{name}: a size the mount doesn't know yet"
        );
        rig.on_server(": > elsewhere/deep/none");
        assert_eq!(
            given,
            gives_away(&at("none")),
            "{name}: an empty file whose size it has wrong"
        );
        assert_eq!(given, gives_away(&at("empty")), "{name}: an empty folder");
        if !given {
            continue;
        }
        let refused = |what: &str, done: std::io::Result<()>| {
            let error = done.expect_err(what);
            assert!(
                cmdr_fs::link_refusal::is_acts_on_target(&error),
                "{name}: {what}: {error:?}"
            );
            assert!(rig.target_is_whole(), "{name}: {what}");
        };
        use cmdr_fs::disk;
        refused("a removal", disk::remove_file(&link));
        refused("a folder's removal", cmdr_fs::dir_read::remove_empty_dir(&at("empty")));
        refused("a rename", disk::rename(&link, at("elsewhere")));
        refused("a replace", disk::rename(at("a"), &link));
        refused(
            "a mode",
            disk::set_permissions(&link, std::fs::metadata(at("a")).expect("stat").permissions()),
        );
        refused(
            "an exclusive rename",
            cmdr_local::rename_local_exclusive(&link, &at("elsewhere")),
        );
        refused(
            "a tree's removal",
            cmdr_fs::dir_read::remove_dir_all(rig.at.join("picked")),
        );
        assert!(
            !at("own.txt").exists() && !at("sub").exists(),
            "{name}: the rest of the tree goes"
        );
        // Fresh names: the mount remembers for a while that the old ones are gone.
        rig.on_server("cd picked && echo c > c && echo d > d && chmod a+rw c d");

        let host = crate::host::testing::pane_order_host();
        let volume = cmdr_local::LocalVolume::local_folder("pub", mount.clone(), host);
        let (link, plain) = (app_path_of(&link), app_path_of(&at("c")));
        for (what, done) in [
            ("a tag", volume.write_xattr(&link, "user.tag", b"value").await),
            ("a tag taken off", volume.remove_xattr(&link, "user.tag").await),
            ("a delete", volume.delete(&link).await),
            ("a forced rename onto it", volume.rename(&plain, &link, true).await),
        ] {
            assert!(
                matches!(done, Err(VolumeError::LinkActsOnTarget(_))),
                "{name}: {what}: {done:?}"
            );
            assert!(rig.target_is_whole(), "{name}: {what}");
        }
        volume
            .write_xattr(&plain, "user.tag", b"value")
            .await
            .expect("a real file is tagged");
        volume
            .rename(&plain, &app_path_of(&at("d")), true)
            .await
            .expect("and replaces another");
        volume.delete(&app_path_of(&at("d"))).await.expect("and goes");
    }
}

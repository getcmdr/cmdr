//! Unit tests for `smb_upgrade.rs`.
//!
//! A sibling file rather than an inline `mod tests`: the suite is bigger than
//! the module it covers, and keeping them in one file pushed it past the
//! `file-length` threshold. Declared as a child module of `smb_upgrade`, so
//! `use super::*` still reaches its private items.

use super::*;
use cmdr_fs::app_path;
use cmdr_fs::testing::test_volume_id;
use std::time::Duration;

/// What the OS records about an ordinary mount of `share`, at the share root.
fn mount_of(server: &str, share: &str, port: u16) -> SmbMountInfo {
    SmbMountInfo {
        server: server.to_string(),
        share: share.to_string(),
        subpath: None,
        username: None,
        port,
    }
}

/// The auto-upgrade paths read a mount's identity off `statfs`, which on a mount
/// whose server went quiet waits 30-120 s and parks a tokio worker for all of it.
/// The read is bounded, and a mount that doesn't answer is reported as such.
#[tokio::test]
async fn a_mount_that_doesnt_answer_its_identity_read_is_not_waited_on() {
    // Stands in for a `statfs` on a hung mount: it returns only once the test lets it.
    let (release, hung) = std::sync::mpsc::channel::<()>();

    let read = tokio::time::timeout(
        Duration::from_secs(3),
        read_identity_within("/Volumes/hung", Duration::from_millis(200), move |_| {
            let _ = hung.recv();
            None
        }),
    )
    .await;
    // Frees the blocking thread whichever way it went.
    let _ = release.send(());

    match read {
        Ok(IdentityRead::NotResponding) => {}
        Ok(other) => panic!("a mount that doesn't answer must read as NotResponding, got {other:?}"),
        Err(_) => panic!("the identity read isn't bounded: still waiting after 3 s"),
    }
}

/// A mount that answers keeps its answer, `None` included: that's every GVFS mount
/// on Linux, and the caller falls back to the requested share's id for it.
#[tokio::test]
async fn a_mount_that_answers_its_identity_read_keeps_the_answer() {
    let read = read_identity_within("/Volumes/data", Duration::from_secs(2), |_| {
        Some(MountIdentity {
            volume_id: test_volume_id("smb-nas-445-data"),
            share_root: "sub".to_string(),
        })
    })
    .await;
    let IdentityRead::Answered(Some(identity)) = read else {
        panic!("a mount that answered must keep its identity, got {read:?}");
    };
    assert_eq!(identity.volume_id, test_volume_id("smb-nas-445-data"));
    assert_eq!(identity.share_root, "sub");

    let read = read_identity_within("/run/user/1000/gvfs/x", Duration::from_secs(2), |_| None).await;
    assert!(matches!(read, IdentityRead::Answered(None)), "got {read:?}");
}

// ── register_replacing_predecessor ─────────────────────────────────

/// A minimal `Volume` impl that records its lifecycle hooks and, like a
/// real `SmbVolume`, stops serving requests once its session is torn down.
/// Used to verify `register_replacing_predecessor` retires the displaced
/// volume without breaking the holders still using it.
mod tracking {
    use crate::file_system::volume::{SpaceInfo, Volume, VolumeError};
    use cmdr_fs::app_path::{AppPath, AppPathBuf};
    use cmdr_fs::entry::FileEntry;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    pub(super) struct TrackingVolume {
        pub(super) on_unmount_called: Arc<AtomicBool>,
        pub(super) on_superseded_called: Arc<AtomicBool>,
        root: AppPathBuf,
        smb_state: Option<crate::file_system::volume::ConnectionState>,
        session: Arc<Session>,
    }

    /// The part of it a person's switch closes.
    #[derive(Default)]
    struct Session {
        switched_off: AtomicBool,
    }

    impl cmdr_fs::volume::SwitchesOff for Session {
        fn switch_off<'a>(&'a self) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
            self.switched_off.store(true, Ordering::Relaxed);
            Box::pin(async {})
        }
    }

    /// The hook flags of one `TrackingVolume`, for assertions.
    pub(super) struct Hooks {
        pub(super) unmounted: Arc<AtomicBool>,
        pub(super) superseded: Arc<AtomicBool>,
    }

    impl TrackingVolume {
        /// A volume that isn't an SMB volume at all (no session, and
        /// `backend_kind()` is `Local`), which is what an OS-mounted share looks
        /// like before its upgrade.
        pub(super) fn create(label: &str) -> (Arc<dyn Volume>, Hooks) {
            Self::create_with_smb_state(label, None)
        }

        /// A volume that reports an SMB connection state, for the
        /// "is this already upgraded?" checks.
        pub(super) fn create_with_smb_state(
            label: &str,
            smb_state: Option<crate::file_system::volume::ConnectionState>,
        ) -> (Arc<dyn Volume>, Hooks) {
            Self::create_at(&format!("/tmp/tracking-{label}"), smb_state)
        }

        /// A volume rooted at an explicit mount path. A replace happens at ONE
        /// root (the upgrade swaps the backend serving a mount, never the mount
        /// itself), and the registry keeps the incumbent when two roots claim
        /// one ID, so a pair standing in for a replace has to share this.
        pub(super) fn create_at(
            root: &str,
            smb_state: Option<crate::file_system::volume::ConnectionState>,
        ) -> (Arc<dyn Volume>, Hooks) {
            let unmounted = Arc::new(AtomicBool::new(false));
            let superseded = Arc::new(AtomicBool::new(false));
            let vol = Arc::new(Self {
                on_unmount_called: Arc::clone(&unmounted),
                on_superseded_called: Arc::clone(&superseded),
                root: AppPath::from_normalized(root)
                    .expect("a canonical mount path")
                    .to_owned(),
                smb_state,
                session: Arc::default(),
            }) as Arc<dyn Volume>;
            (vol, Hooks { unmounted, superseded })
        }
    }

    impl Volume for TrackingVolume {
        fn name(&self) -> &str {
            "tracking"
        }
        fn root(&self) -> &AppPath {
            &self.root
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn list_directory<'a>(
            &'a self,
            _path: &'a AppPath,
            _on_progress: Option<&'a (dyn Fn(crate::file_system::volume::ListingProgress) + Sync + 'a)>,
        ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
            Box::pin(async { Err(VolumeError::NotSupported) })
        }
        fn get_metadata<'a>(
            &'a self,
            _path: &'a AppPath,
        ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
            Box::pin(async { Err(VolumeError::NotSupported) })
        }
        fn exists<'a>(&'a self, _path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
            Box::pin(async { false })
        }
        /// Stands in for any real request on a held volume reference: it
        /// succeeds while the session is up and reports the session gone
        /// once `on_unmount` has torn it down, exactly like `SmbVolume`'s
        /// `check_connection` gate.
        fn is_directory<'a>(
            &'a self,
            _path: &'a AppPath,
        ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
            let torn_down = self.on_unmount_called.load(Ordering::Relaxed);
            Box::pin(async move {
                if torn_down {
                    Err(VolumeError::DeviceDisconnected("session torn down".into()))
                } else {
                    Ok(true)
                }
            })
        }
        fn get_space_info<'a>(&'a self) -> Pin<Box<dyn Future<Output = Result<SpaceInfo, VolumeError>> + Send + 'a>> {
            Box::pin(async { Err(VolumeError::NotSupported) })
        }
        fn connection_state(&self) -> Option<crate::file_system::volume::ConnectionState> {
            match self.session.switched_off.load(Ordering::Relaxed) {
                true => Some(crate::file_system::volume::ConnectionState::SwitchedOff),
                false => self.smb_state,
            }
        }
        fn off_switch(&self) -> Option<cmdr_fs::volume::OffSwitch> {
            let session: std::sync::Weak<Session> = Arc::downgrade(&self.session);
            self.smb_state.map(|_| cmdr_fs::volume::OffSwitch::new(session))
        }
        /// ❗ Paired with `smb_state`: a state without the kind is a volume the
        /// upgrade's `is_already_direct` sees as some other backend's live session,
        /// which is exactly the confusion the kind exists to prevent.
        fn backend_kind(&self) -> crate::file_system::volume::BackendKind {
            match self.smb_state {
                Some(_) => crate::file_system::volume::BackendKind::Smb,
                None => crate::file_system::volume::BackendKind::Local,
            }
        }
        /// Like `SmbVolume`: a session at an in-app-only root has no OS mount under it.
        fn paths_are_os_visible(&self) -> bool {
            !crate::network::smb_in_app_only::is_in_app_root(&self.root.wire())
        }
        fn on_unmount(&self) {
            self.on_unmount_called.store(true, Ordering::Relaxed);
        }
        /// Retires without tearing the session down, so holders keep working.
        fn on_superseded(&self) {
            self.on_superseded_called.store(true, Ordering::Relaxed);
        }
    }
}

/// `register_replacing_predecessor` must retire the displaced volume via
/// `on_superseded`, NOT `on_unmount`. The device is still there and the
/// predecessor may still be serving in-flight work; unmounting it tears a
/// live session out from under those holders.
#[tokio::test]
async fn predecessor_is_superseded_not_unmounted() {
    use std::sync::atomic::Ordering;

    let volume_id = "test-register-replacing-predecessor-replace";
    let manager = crate::file_system::volume::manager::get_volume_manager();

    // Both at the SAME mount root: an upgrade replaces the backend serving a
    // mount, so this is not an identity conflict and the swap goes through.
    let (old_volume, old_hooks) = tracking::TrackingVolume::create_at("/Volumes/testshare", None);
    let (new_volume, new_hooks) = tracking::TrackingVolume::create_at("/Volumes/testshare", None);

    manager.register(&test_volume_id(volume_id), old_volume);
    assert!(!old_hooks.superseded.load(Ordering::Relaxed));

    register_replacing_predecessor(&test_volume_id(volume_id), std::sync::Arc::clone(&new_volume)).await;

    assert!(
        old_hooks.superseded.load(Ordering::Relaxed),
        "displaced volume's on_superseded must have been called"
    );
    assert!(
        !old_hooks.unmounted.load(Ordering::Relaxed),
        "displaced volume must NOT be unmounted: the device is still there and in-flight work still holds it"
    );
    assert!(
        !new_hooks.superseded.load(Ordering::Relaxed) && !new_hooks.unmounted.load(Ordering::Relaxed),
        "new volume gets no lifecycle hook"
    );

    let current = manager.get(volume_id).expect("new volume should be registered");
    assert!(
        std::sync::Arc::ptr_eq(&current, &new_volume),
        "new volume should be the one registered under volume_id"
    );

    manager.unregister(volume_id);
}

/// The registry KEEPS the incumbent when a second mount root claims one ID, so
/// retiring the incumbent first leaves that ID pointing at a volume whose watcher
/// has been stopped: the share stays registered but stops seeing its own changes.
///
/// Real incident: `localhost:11480` mounting twice 7 ms apart produced this on every
/// cycle, 320 times across a week on one machine.
#[tokio::test]
async fn a_registration_the_registry_refuses_leaves_the_incumbent_untouched() {
    use std::sync::atomic::Ordering;

    let volume_id = "test-register-replacing-predecessor-conflict";
    let manager = crate::file_system::volume::manager::get_volume_manager();

    // A SECOND live mount of the same filesystem, which macOS suffixes.
    let (incumbent, incumbent_hooks) = tracking::TrackingVolume::create_at("/Volumes/testshare", None);
    let (second_mount, second_hooks) = tracking::TrackingVolume::create_at("/Volumes/testshare-1", None);

    manager.register(&test_volume_id(volume_id), std::sync::Arc::clone(&incumbent));

    register_replacing_predecessor(&test_volume_id(volume_id), std::sync::Arc::clone(&second_mount)).await;

    assert!(
        !incumbent_hooks.superseded.load(Ordering::Relaxed),
        "the incumbent stays the registered volume, so it must NOT be retired: a superseded volume has no watcher"
    );
    assert!(
        !incumbent_hooks.unmounted.load(Ordering::Relaxed),
        "the incumbent's mount is still there"
    );
    assert!(
        !second_hooks.superseded.load(Ordering::Relaxed) && !second_hooks.unmounted.load(Ordering::Relaxed),
        "the refused volume gets no lifecycle hook either"
    );

    let current = manager
        .get(volume_id)
        .expect("the incumbent should still be registered");
    assert!(
        std::sync::Arc::ptr_eq(&current, &incumbent),
        "the incumbent stays active; the registry only records the second root"
    );
    assert!(
        manager
            .known_roots(volume_id)
            .iter()
            .any(|r| &*r.wire() == "/Volumes/testshare-1"),
        "the second mount root is recorded as a fallback"
    );

    manager.unregister(volume_id);
}

/// The lifecycle invariant behind the whole swap: an operation that grabbed
/// an `Arc` to the volume before an upgrade keeps working on it afterwards.
///
/// This is the real-world failure it pins. A copy to a NAS held `src_vol` /
/// `dst_vol` clones (`volume/copy.rs`) while a redundant SMB upgrade
/// replaced the volume; the swap called `on_unmount` on the predecessor,
/// which dropped the smb2 session, and the running copy died with
/// `DeviceDisconnected` on a connection that was demonstrably healthy.
#[tokio::test]
async fn a_held_volume_reference_keeps_working_across_a_replace() {
    let volume_id = "test-register-replacing-predecessor-held-reference";
    let manager = crate::file_system::volume::manager::get_volume_manager();
    manager.unregister(volume_id);

    let (old_volume, _) = tracking::TrackingVolume::create_at("/Volumes/testshare", None);
    manager.register(&test_volume_id(volume_id), old_volume);

    // What a running transfer holds: an `Arc` clone taken before the swap.
    let held = manager.get(volume_id).expect("registered above");
    assert!(
        held.is_directory(app_path!("/anything")).await.is_ok(),
        "the held reference works before the swap"
    );

    let (new_volume, _) = tracking::TrackingVolume::create_at("/Volumes/testshare", None);
    register_replacing_predecessor(&test_volume_id(volume_id), new_volume).await;

    assert!(
        held.is_directory(app_path!("/anything")).await.is_ok(),
        "the held reference must survive the swap: an upgrade is not a disconnect"
    );

    manager.unregister(volume_id);
}

// ── Connect retry ──────────────────────────────────────────────────

fn io_error(kind: std::io::ErrorKind) -> smb2::Error {
    smb2::Error::Io(std::io::Error::new(kind, "test"))
}

/// The first direct connect to a LAN address right after launch routinely
/// comes back `EHOSTUNREACH` while the route and the macOS Local Network
/// permission settle; the identical attempt moments later succeeds. That
/// class of failure is worth one more try.
#[tokio::test]
async fn a_connect_that_never_reached_the_server_is_retried() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let attempts = AtomicUsize::new(0);

    let result = connect_with_retry(|| async {
        if attempts.fetch_add(1, Ordering::Relaxed) == 0 {
            Err(io_error(std::io::ErrorKind::HostUnreachable))
        } else {
            Ok("connected")
        }
    })
    .await;

    assert_eq!(result.ok(), Some("connected"));
    assert_eq!(attempts.load(Ordering::Relaxed), 2, "one retry, then success");
}

/// Retrying a rejected password is pointless and risks locking the account.
/// The "Sign in" flow owns that recovery.
#[tokio::test]
async fn a_rejected_credential_is_never_retried() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let attempts = AtomicUsize::new(0);

    let result: Result<&str, _> = connect_with_retry(|| async {
        attempts.fetch_add(1, Ordering::Relaxed);
        Err(smb2::Error::Auth {
            message: "bad password".to_string(),
        })
    })
    .await;

    assert!(result.is_err());
    assert_eq!(attempts.load(Ordering::Relaxed), 1, "auth failures are final");
}

/// A server that's genuinely gone must still fail promptly: the retries are
/// capped in count, not just in delay.
#[tokio::test]
async fn retries_are_bounded_so_a_dead_server_fails_fast() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let attempts = AtomicUsize::new(0);

    let started = std::time::Instant::now();
    let result: Result<&str, _> = connect_with_retry(|| async {
        attempts.fetch_add(1, Ordering::Relaxed);
        Err(io_error(std::io::ErrorKind::HostUnreachable))
    })
    .await;
    let elapsed = started.elapsed();

    assert!(result.is_err());
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        CONNECT_RETRY_BACKOFF.len() + 1,
        "one initial attempt plus one per backoff step, then give up"
    );
    assert!(
        elapsed < Duration::from_secs(3),
        "someone is watching a 'Connecting directly…' toast; took {:?}",
        elapsed
    );
}

/// An attempt that burned the whole connect timeout has already answered the
/// question. Retrying it would stack another 10 s onto a user's wait, so the
/// budget stops the loop even though the failure kind looks retryable.
#[tokio::test]
async fn a_slow_first_attempt_spends_the_retry_budget() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let attempts = AtomicUsize::new(0);

    let result: Result<&str, _> = connect_with_retry(|| async {
        attempts.fetch_add(1, Ordering::Relaxed);
        // allowed-test-sleep: the slow attempt IS the subject — it's what spends the retry budget.
        tokio::time::sleep(CONNECT_RETRY_BUDGET + Duration::from_millis(50)).await;
        Err(io_error(std::io::ErrorKind::HostUnreachable))
    })
    .await;

    assert!(result.is_err());
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        1,
        "a slow attempt spends the budget; don't stack another"
    );
    let dial = result.expect_err("the attempt failed");
    assert!(
        dial.slowest_attempt >= CONNECT_RETRY_BUDGET,
        "the slow attempt is what the dial reports, got {:?}",
        dial.slowest_attempt
    );
}

/// The failed dial reports its slowest ATTEMPT, ❌ never the time since the first
/// one: the backoff sleeps between retries are Cmdr waiting, not the route
/// answering, and counting them would hide the 1–3 ms refusals ERR-XGS9X showed.
#[tokio::test]
async fn a_failed_dial_reports_its_slowest_attempt_without_the_backoff() {
    let result: Result<&str, _> =
        connect_with_retry(|| async { Err(io_error(std::io::ErrorKind::HostUnreachable)) }).await;

    let dial = result.expect_err("every attempt failed");
    assert!(
        dial.slowest_attempt < Duration::from_millis(250),
        "instant failures stay instant across {:?} of backoff, got {:?}",
        CONNECT_RETRY_BACKOFF,
        dial.slowest_attempt
    );
}

// ── Upgrade idempotence and pass coalescing ────────────────────────

/// An upgrade of a volume that is ALREADY a healthy direct smb2 connection
/// must cost nothing: no TCP connect, no negotiate, no session setup, and
/// above all no swap of a perfectly good volume.
///
/// The startup pass used to snapshot its eligibility list up to 15 s before
/// acting, so it happily re-upgraded volumes another path had already
/// upgraded in the meantime. It replaced one volume three times in 15
/// seconds, and the third replacement landed mid-copy.
#[tokio::test]
async fn upgrading_an_already_direct_volume_costs_nothing() {
    use crate::file_system::volume::{ConnectionState, smb_volume_id};

    // TEST-NET-2 (RFC 5737): reserved, never routed. If the upgrade doesn't
    // short-circuit, it tries to connect here and fails.
    let server = "198.51.100.7";
    let share = "unreachable";
    let volume_id = smb_volume_id(server, 445, share);
    let manager = crate::file_system::volume::manager::get_volume_manager();

    let (direct, _) = tracking::TrackingVolume::create_with_smb_state("already-direct", Some(ConnectionState::Direct));
    manager.register(&volume_id, std::sync::Arc::clone(&direct));

    let result = try_smb_upgrade(
        &mount_of(server, share, 445),
        AskedBy::person(),
        "/Volumes/unreachable",
        None,
        None,
        &volume_id,
    )
    .await;

    assert!(
        result.is_ok(),
        "an already-direct volume is the desired end state, so the upgrade succeeds trivially"
    );
    let current = manager.get(volume_id.as_str()).expect("still registered");
    assert!(
        std::sync::Arc::ptr_eq(&current, &direct),
        "the healthy volume must not be swapped out from under its holders"
    );

    manager.unregister(volume_id.as_str());
}

/// The same short-circuit on the auto-upgrade path (startup and mount-time),
/// which is the one that fired the redundant upgrades.
#[tokio::test]
async fn the_auto_upgrade_path_skips_an_already_direct_volume() {
    use crate::file_system::volume::{ConnectionState, smb_volume_id};

    let server = "198.51.100.8";
    let share = "unreachable";
    let volume_id = smb_volume_id(server, 445, share);
    let manager = crate::file_system::volume::manager::get_volume_manager();

    let (direct, _) =
        tracking::TrackingVolume::create_with_smb_state("already-direct-auto", Some(ConnectionState::Direct));
    manager.register(&volume_id, std::sync::Arc::clone(&direct));

    let start = std::time::Instant::now();
    register_smb_volume(
        server,
        share,
        "/Volumes/unreachable",
        None,
        None,
        445,
        FallbackNotice::Announce,
    )
    .await;
    let elapsed = start.elapsed();

    assert!(
        elapsed < Duration::from_millis(200),
        "must short-circuit before any connect attempt; took {:?}",
        elapsed
    );
    let current = manager.get(volume_id.as_str()).expect("still registered");
    assert!(
        std::sync::Arc::ptr_eq(&current, &direct),
        "the healthy volume must not be swapped"
    );

    manager.unregister(volume_id.as_str());
}

/// Only a HEALTHY direct volume is "nothing left to do". A DISCONNECTED
/// `SmbVolume` still wants the work: that's the manual "Connect directly"
/// recovery path after a share dropped. Skipping it there would dead-end the
/// user on a broken volume.
#[test]
fn only_a_healthy_direct_volume_short_circuits_the_upgrade() {
    use crate::file_system::volume::ConnectionState;
    let manager = crate::file_system::volume::manager::get_volume_manager();

    for (label, state, expected) in [
        ("direct", Some(ConnectionState::Direct), true),
        ("disconnected", Some(ConnectionState::Disconnected), false),
        ("os-mount-state", Some(ConnectionState::OsMount), false),
        ("plain-local", None, false),
    ] {
        let volume_id = format!("test-already-direct-{label}");
        let (vol, _) = tracking::TrackingVolume::create_with_smb_state(label, state);
        manager.register(&test_volume_id(&volume_id), vol);
        assert_eq!(is_already_direct(&volume_id), expected, "{label} volume");
        manager.unregister(&volume_id);
    }
}

/// `note_network_action` runs on every user networking action,
/// and each upgrade pass waits up to 15 s for mDNS before acting. Two clicks
/// nine seconds apart stacked two passes, both firing blind. Only one pass
/// may be in flight.
#[test]
fn a_second_upgrade_pass_is_dropped_while_one_is_pending() {
    let first = UpgradePass::begin().expect("the first pass runs");
    assert!(
        UpgradePass::begin().is_none(),
        "a second pass while one is still pending must be dropped, not stacked"
    );
    drop(first);
    assert!(
        UpgradePass::begin().is_some(),
        "once the pass finishes, the next networking action starts a new one"
    );
}

// ── Which mounts an adopter pass picks up ─────────────────────────────────────

/// The launch race (issue #123): the registry fills on a background thread that
/// `statfs`es every mount, so the adopter pass used to ask it before the smbfs rows
/// landed and read "no SMB mounts" with four of them up. The pass reads the kernel's
/// table now, so a share the registry hasn't heard of yet is still picked up.
#[test]
fn a_share_the_registry_has_not_caught_up_with_is_still_adopted() {
    let kernel = vec![
        (
            "/Volumes/testshare".to_string(),
            mount_of("192.168.50.10", "testshare", 445),
        ),
        (
            "/Volumes/Multimedia".to_string(),
            mount_of("192.168.50.10", "Multimedia", 445),
        ),
    ];
    // An empty registry: nothing is served by an `SmbVolume`, nothing is registered at all.
    let picked = shares_to_adopt(kernel, |_| false);
    let paths: Vec<&str> = picked.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, ["/Volumes/testshare", "/Volumes/Multimedia"]);
}

/// A share an `SmbVolume` already serves is left alone, whatever its state: a
/// `Disconnected` one owns its own recovery through `attempt_reconnect`.
#[test]
fn a_share_with_a_session_is_not_adopted_again() {
    use crate::file_system::volume::smb_volume_id;
    let kernel = vec![
        (
            "/Volumes/testshare".to_string(),
            mount_of("192.168.50.10", "testshare", 445),
        ),
        (
            "/Volumes/testshare2".to_string(),
            mount_of("192.168.50.30", "testshare2", 445),
        ),
    ];
    let direct = smb_volume_id("192.168.50.10", 445, "testshare").into_unswept();
    let picked = shares_to_adopt(kernel, |id| id == direct);
    let paths: Vec<&str> = picked.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, ["/Volumes/testshare2"]);
}

/// Two mounts of one share (macOS follows a DFS referral with a second mount inside
/// the namespace root) are one volume, so one attempt, from the share-root mount.
/// Two would dial twice when the first fails.
#[test]
fn two_mounts_of_one_share_are_adopted_once_from_the_share_root() {
    let mut inner = mount_of("dc.example.com", "SYSVOL", 445);
    inner.subpath = Some("example.com".to_string());
    let kernel = vec![
        ("/Volumes/SYSVOL/example.com".to_string(), inner),
        ("/Volumes/SYSVOL".to_string(), mount_of("dc.example.com", "SYSVOL", 445)),
    ];
    let picked = shares_to_adopt(kernel, |_| false);
    let paths: Vec<&str> = picked.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, ["/Volumes/SYSVOL"]);
}

/// The adopter pass runs on every Servers visit. A share whose upgrade failed used to
/// be re-dialed (and its Keychain entry re-read) on each one: 24 rounds, 123 guest
/// refusals, and 276 Keychain lookups in one QA session. Each share gets ONE try from
/// the pass per run; retries belong to the person opening it, a remount, "Connect
/// directly", or the per-share switch.
#[test]
fn the_adopter_pass_tries_each_share_once_per_run() {
    let mounts = || {
        vec![
            (
                "/Volumes/testshare".to_string(),
                mount_of("192.168.50.10", "testshare", 445),
            ),
            (
                "/Volumes/testshare2".to_string(),
                mount_of("192.168.50.30", "testshare2", 445),
            ),
        ]
    };
    let paths = |picked: &[(String, SmbMountInfo)]| picked.iter().map(|(p, _)| p.clone()).collect::<Vec<_>>();
    let mut tries = AdopterTries::default();

    // Asking without claiming (the pass's cheap pre-gate) spends nothing.
    assert_eq!(
        paths(&tries.untried(mounts())),
        ["/Volumes/testshare", "/Volumes/testshare2"]
    );
    assert_eq!(
        paths(&tries.claim(mounts())),
        ["/Volumes/testshare", "/Volumes/testshare2"]
    );

    // The next visit finds both still on the OS mount, and leaves them alone.
    assert!(tries.untried(mounts()).is_empty());
    assert!(tries.claim(mounts()).is_empty());

    // A share mounted since then is new to the pass, and gets its one try.
    let mut later = mounts();
    later.push((
        "/Volumes/testshare3".to_string(),
        mount_of("192.168.50.40", "testshare3", 445),
    ));
    assert_eq!(paths(&tries.claim(later)), ["/Volumes/testshare3"]);
}

/// When no predecessor exists, `register_replacing_predecessor` just
/// registers — no lifecycle hook (there's nothing to call it on), no panic.
#[tokio::test]
async fn register_with_no_predecessor_just_registers() {
    use std::sync::atomic::Ordering;

    let volume_id = "test-register-replacing-predecessor-fresh";
    let manager = crate::file_system::volume::manager::get_volume_manager();
    manager.unregister(volume_id); // belt-and-suspenders in case a prior test leaked.

    let (new_volume, new_hooks) = tracking::TrackingVolume::create("fresh");
    register_replacing_predecessor(&test_volume_id(volume_id), std::sync::Arc::clone(&new_volume)).await;

    assert!(!new_hooks.superseded.load(Ordering::Relaxed));
    assert!(!new_hooks.unmounted.load(Ordering::Relaxed));
    assert!(manager.get(volume_id).is_some());

    manager.unregister(volume_id);
}

/// Two upgrade attempts on one volume must not overlap.
///
/// The bug this guards (ERR-ABXW4): the mount-time and startup paths both fired on
/// one mount 20 ms apart, both passed the `is_already_direct` check, and both
/// connected. The one that failed announced a kernel-mount fallback that the other
/// one's session had already disproved, and a notice can't be retracted once the
/// frontend has it.
#[tokio::test]
async fn one_volume_upgrades_one_at_a_time() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let in_flight = Arc::new(AtomicUsize::new(0));
    let overlapped = Arc::new(AtomicUsize::new(0));

    let attempt = |id: &'static str, in_flight: Arc<AtomicUsize>, overlapped: Arc<AtomicUsize>| async move {
        let _guard = lock_volume_upgrade(id).await;
        if in_flight.fetch_add(1, Ordering::AcqRel) != 0 {
            overlapped.fetch_add(1, Ordering::AcqRel);
        }
        // Long enough that a second attempt would land inside this window if the
        // lock weren't holding it out.
        // allowed-test-sleep: the window IS the subject — it stands in for an attempt's
        // connect, and overlap can only be observed while one is still in flight.
        tokio::time::sleep(Duration::from_millis(50)).await;
        in_flight.fetch_sub(1, Ordering::AcqRel);
    };

    let a = tokio::spawn(attempt("smb-same-volume", in_flight.clone(), overlapped.clone()));
    let b = tokio::spawn(attempt("smb-same-volume", in_flight.clone(), overlapped.clone()));
    let (a, b) = tokio::join!(a, b);
    a.unwrap();
    b.unwrap();

    assert_eq!(
        overlapped.load(Ordering::Acquire),
        0,
        "two attempts on the same volume id overlapped"
    );
}

/// The lock is per volume, so an upgrade on one share can't stall an unrelated one.
/// A single global lock would serialize every share on a NAS that remounts them all
/// at login, turning a parallel warm-up into a queue.
#[tokio::test]
async fn different_volumes_upgrade_concurrently() {
    let first = lock_volume_upgrade("smb-volume-one").await;
    // Would deadlock on a shared lock; must return promptly on a per-volume one.
    let second = tokio::time::timeout(Duration::from_secs(5), lock_volume_upgrade("smb-volume-two")).await;
    assert!(second.is_ok(), "an unrelated volume's upgrade was blocked");
    drop(first);
}

// ── "Connect directly to SMB shares", the setting for every share ─────────────

/// A mount from the Servers list or a saved share dialed a direct session with the setting off:
/// only the watcher's own upgrade asked it. This is the one door every such dial goes through.
#[tokio::test]
async fn no_mount_gets_a_direct_session_while_the_setting_is_off() {
    use crate::file_system::{is_direct_smb_enabled, set_direct_smb_enabled};

    let server = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port to be dialed on");
    let port = server.local_addr().expect("the port it got").port();
    let was_on = is_direct_smb_enabled();
    set_direct_smb_enabled(false);

    let dialed = tokio::select! {
        _ = server.accept() => true,
        () = register_smb_volume(
            "127.0.0.1",
            "setting-off",
            "/Volumes/setting-off",
            None,
            None,
            port,
            FallbackNotice::Announce,
        ) => false,
    };

    set_direct_smb_enabled(was_on);
    assert!(!dialed, "the setting is off, so nothing may reach the server");
}

/// Switched off, the setting only stopped NEW sessions: a share that was already direct stayed
/// so, and reconnected directly after every sleep. The flip gives each one to its OS mount, and an
/// in-app-only share, which has none, is disconnected. What that does to the sessions themselves
/// is `smb_switched_off_test.rs`'s.
#[tokio::test]
async fn switching_the_setting_off_leaves_no_share_on_a_direct_session() {
    use crate::file_system::set_direct_smb_enabled;
    use crate::file_system::volume::{BackendKind, ConnectionState};
    use crate::network::smb_direct_switch::set_direct_connections_enabled;
    use std::sync::atomic::Ordering;

    let manager = crate::file_system::volume::manager::get_volume_manager();
    let shares = [
        (
            "test-setting-off-up",
            "/Volumes/setting-off-up",
            ConnectionState::Direct,
        ),
        // Asleep: left alone, its own reconnect would open a direct session again.
        (
            "test-setting-off-asleep",
            "/Volumes/setting-off-asleep",
            ConnectionState::Disconnected,
        ),
    ];
    let mut hooks = Vec::new();
    for (id, root, state) in shares {
        let (volume, hook) = tracking::TrackingVolume::create_at(root, Some(state));
        note_session(id, &["198.51.100.32"], "setting-off", volume.off_switch());
        manager.register(&test_volume_id(id), volume);
        hooks.push(hook);
        // Every real session was opened under this lock.
        drop(lock_volume_upgrade(id).await);
    }
    let in_app = "test-setting-off-in-app";
    let (volume, _) = tracking::TrackingVolume::create_at("smb-in-app://nas:445/data", Some(ConnectionState::Direct));
    note_session(in_app, &["198.51.100.32"], "data", volume.off_switch());
    manager.register(&test_volume_id(in_app), volume);
    drop(lock_volume_upgrade(in_app).await);

    set_direct_smb_enabled(true);
    set_direct_connections_enabled(false);
    let kind_of = |id: &str| manager.get(id).map(|v| v.backend_kind());
    crate::test_support::wait_until_async(Duration::from_secs(5), "both shares go back to their OS mount", || {
        shares.iter().all(|(id, ..)| kind_of(id) == Some(BackendKind::Local))
    })
    .await;
    crate::test_support::wait_until_async(Duration::from_secs(5), "the in-app-only share goes", || {
        kind_of(in_app).is_none()
    })
    .await;

    set_direct_smb_enabled(true);
    for (id, ..) in shares {
        manager.unregister(id);
    }
    for hook in &hooks {
        assert!(hook.superseded.load(Ordering::Relaxed), "the volume is superseded");
        assert!(!hook.unmounted.load(Ordering::Relaxed), "the share itself went nowhere");
    }
}

// ── The per-share "Use Cmdr's fast direct connection" switch ──────────────────

/// A share the user switched off never gets a session nobody asked for: the auto
/// path reads the switch at act time and leaves the share on the macOS mount
/// without dialing, so there's no failure either, and no fallback notice.
#[tokio::test]
async fn the_auto_upgrade_path_leaves_a_switched_off_share_on_the_os_mount() {
    use crate::file_system::volume::smb_volume_id;

    // TEST-NET-2: a dial would burn the connect retries before failing.
    let server = "198.51.100.31";
    let share = "stays-on-os-mount";
    let volume_id = smb_volume_id(server, 445, share);
    crate::network::known_shares::set_direct_connection_enabled(server, share, false);

    let start = std::time::Instant::now();
    register_smb_volume(
        server,
        share,
        "/Volumes/stays-on-os-mount",
        None,
        None,
        445,
        FallbackNotice::Announce,
    )
    .await;
    let elapsed = start.elapsed();

    crate::network::known_shares::set_direct_connection_enabled(server, share, true);
    assert!(
        elapsed < Duration::from_millis(200),
        "must return before any connect attempt; took {elapsed:?}"
    );
    assert!(
        crate::file_system::volume::manager::get_volume_manager()
            .get(volume_id.as_str())
            .is_none(),
        "nothing may be registered for a share that stays on the OS mount"
    );
}

/// A switched-off share goes to the macOS mount it rides on, at the same root and under the
/// same id, so a pane on it stays where it is.
#[tokio::test]
async fn returning_a_direct_share_to_the_os_mount_supersedes_its_session() {
    use crate::file_system::volume::{BackendKind, ConnectionState};
    use crate::network::smb_direct_switch::{ServedBy, serve_without_direct_connection};
    use std::sync::atomic::Ordering;

    let volume_id = "test-return-to-os-mount-direct";
    let manager = crate::file_system::volume::manager::get_volume_manager();
    let (direct, hooks) = tracking::TrackingVolume::create_at("/Volumes/back-to-os", Some(ConnectionState::Direct));
    manager.register(&test_volume_id(volume_id), std::sync::Arc::clone(&direct));

    direct.off_switch().expect("SMB has a switch").switch_off().await;
    let served = serve_without_direct_connection(volume_id).await;

    let current = manager.get(volume_id).expect("the share stays registered");
    manager.unregister(volume_id);
    assert_eq!(served, ServedBy::OsMount);
    assert_eq!(current.backend_kind(), BackendKind::Local, "the OS mount serves it now");
    assert_eq!(current.root(), app_path!("/Volumes/back-to-os"), "at the same mount");
    assert!(hooks.superseded.load(Ordering::Relaxed), "the session is superseded");
    assert!(
        !hooks.unmounted.load(Ordering::Relaxed),
        "the share itself went nowhere"
    );
}

/// The switch flips while a share is being dialed, and the server doesn't answer. "You're on
/// the slow connection, connect directly?" would be about what the person just chose.
#[tokio::test]
async fn a_dial_that_ends_after_the_flip_raises_no_notice() {
    use crate::network::smb_direct_switch::set_direct_connections_enabled;

    // Bound and dropped, so nothing listens there: the dial is refused, and retried.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a free port")
        .port();
    let share = "nobody-answers";
    let dial = tokio::spawn(register_smb_volume(
        "127.0.0.1",
        share,
        "/Volumes/nobody-answers",
        None,
        None,
        port,
        FallbackNotice::Announce,
    ));
    let volume_id = crate::file_system::volume::smb_volume_id("127.0.0.1", port, share).to_string();
    crate::test_support::wait_until_async(Duration::from_secs(5), "the dial to start", || {
        tried_volume_ids().contains(&volume_id)
    })
    .await;
    set_direct_connections_enabled(false);
    dial.await.expect("no panic");
    set_direct_connections_enabled(true);

    assert!(!crate::network::os_mount_notice::server_is_told("127.0.0.1"));
}

/// A share already on the OS mount has nothing to hand back, and nothing is swapped.
#[tokio::test]
async fn a_share_already_on_the_os_mount_is_left_alone() {
    use crate::network::smb_direct_switch::{ServedBy, serve_without_direct_connection};

    let volume_id = "test-return-to-os-mount-already";
    let manager = crate::file_system::volume::manager::get_volume_manager();
    let (os_mount, _) = tracking::TrackingVolume::create_at("/Volumes/already-os", None);
    manager.register(&test_volume_id(volume_id), std::sync::Arc::clone(&os_mount));

    let served = serve_without_direct_connection(volume_id).await;

    let current = manager.get(volume_id).expect("still registered");
    manager.unregister(volume_id);
    assert_eq!(served, ServedBy::AsBefore);
    assert!(std::sync::Arc::ptr_eq(&current, &os_mount), "nothing was swapped");
}

/// The flip closes the sessions there were, so a live one is newer than it: a person clicked
/// "Connect directly", or switched direct connections back on. It stays.
#[tokio::test]
async fn a_live_session_is_a_newer_choice_and_stays() {
    use crate::file_system::volume::ConnectionState;
    use crate::network::smb_direct_switch::{ServedBy, serve_without_direct_connection};

    let volume_id = "test-switched-on-again";
    let manager = crate::file_system::volume::manager::get_volume_manager();
    let (direct, _) = tracking::TrackingVolume::create_at("/Volumes/on-again", Some(ConnectionState::Direct));
    manager.register(&test_volume_id(volume_id), std::sync::Arc::clone(&direct));

    let served = serve_without_direct_connection(volume_id).await;

    let current = manager.get(volume_id).expect("still registered");
    manager.unregister(volume_id);
    assert_eq!(served, ServedBy::AsBefore);
    assert!(std::sync::Arc::ptr_eq(&current, &direct));
}

// ── Refusals from a real server ───────────────────────────────────────────────

/// The `both` fixture's port: what the Rust integration lane sets, else smb2's default.
fn both_fixture_port() -> u16 {
    std::env::var("SMB_CONSUMER_BOTH_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10482)
}

/// A guest the SHARE turns away is refused at the share, not at sign-in.
///
/// ERR-SHUSC's shape: a Samba server that signs guests in, and a share that won't let
/// them open it. Read as a sign-in refusal, the log said guest access was turned off.
/// The `both` fixture reproduces it: `map to guest = Bad User`, and a `private` share
/// with `valid users = testuser`. Nothing is mounted at the path, and a refused
/// attempt registers nothing, so there's nothing to clean up.
#[tokio::test]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_upgrade_reads_a_guest_refused_at_the_share() {
    use crate::network::smb_connect_failure::{Refusal, RefusedAt, SignInIdentity};

    let port = both_fixture_port();
    let volume_id = crate::file_system::volume::smb_volume_id("127.0.0.1", port, "private");
    let result = try_smb_upgrade(
        &mount_of("127.0.0.1", "private", port),
        AskedBy::person(),
        "/Volumes/never-mounted",
        None,
        None,
        &volume_id,
    )
    .await;

    assert!(
        matches!(
            result,
            Err(UpgradeError::Refused(Refusal {
                identity: SignInIdentity::Guest,
                at: RefusedAt::Share,
            }))
        ),
        "a guest `private` turns away signed in, so the share refused it, got {result:?}"
    );
}

/// The other step: a wrong password never gets as far as the share. No fixture has a
/// second account, so an ACCOUNT refused at the share is unit-tested only
/// (`smb_connect_failure_test.rs`).
#[tokio::test]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_upgrade_reads_a_wrong_password_as_refused_at_sign_in() {
    use crate::network::smb_connect_failure::{Refusal, RefusedAt, SignInIdentity};

    let port = both_fixture_port();
    let volume_id = crate::file_system::volume::smb_volume_id("127.0.0.1", port, "private");
    let result = try_smb_upgrade(
        &mount_of("127.0.0.1", "private", port),
        AskedBy::person(),
        "/Volumes/never-mounted",
        Some("testuser"),
        Some("not-the-password"),
        &volume_id,
    )
    .await;

    assert!(
        matches!(
            result,
            Err(UpgradeError::Refused(Refusal {
                identity: SignInIdentity::Account,
                at: RefusedAt::SignIn,
            }))
        ),
        "got {result:?}"
    );
}

// ── In-app-only connects (no system mount) ────────────────────────────────────

/// The `guest` fixture's port: what the Rust integration lane sets, else smb2's default.
fn guest_fixture_port() -> u16 {
    std::env::var("SMB_CONSUMER_GUEST_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10480)
}

/// An in-app-only connect dials the share's session and registers it at its
/// synthetic root: no mount path is involved at any step, the volume lists
/// through that root, and its paths honestly say no other app can open them.
#[tokio::test]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_an_in_app_only_connect_lists_through_its_synthetic_root() {
    use crate::file_system::volume::BackendKind;

    let port = guest_fixture_port();
    let result =
        crate::network::smb_in_app_only::register_smb_volume_in_app_only("127.0.0.1", "public", None, None, port).await;
    let (volume_id, root) = result.expect("the guest fixture's public share connects in-app-only");
    assert!(
        root.starts_with("smb-in-app://127.0.0.1:"),
        "the pane lands on the synthetic root, got {root}"
    );

    let manager = crate::file_system::volume::manager::get_volume_manager();
    let volume = manager
        .get(volume_id.as_str())
        .expect("the in-app volume is registered");
    assert_eq!(volume.backend_kind(), BackendKind::Smb);
    assert_eq!(volume.root().wire(), root);
    assert!(
        !volume.paths_are_os_visible(),
        "no system mount stands behind the synthetic root"
    );
    let entries = volume
        .list_directory(volume.root(), None)
        .await
        .expect("the share lists through its synthetic root");
    assert!(
        entries.iter().any(|entry| entry.name == "welcome.txt"),
        "the guest fixture's public share lists its files, got {} entries",
        entries.len()
    );

    assert!(
        crate::network::smb_in_app_only::disconnect_volume(volume_id.as_str()).await,
        "disconnect drops the in-app session"
    );
    assert!(manager.get(volume_id.as_str()).is_none(), "and unregisters it");
}

/// A guest the share turns away answers `AuthRequired` in-app-only too (the
/// sign-in ladder's retry-on-stored-password key), and registers nothing.
#[tokio::test]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_an_in_app_only_guest_refusal_asks_for_sign_in() {
    use crate::network::os_mount::MountError;

    let port = both_fixture_port();
    let volume_id = crate::file_system::volume::smb_volume_id("127.0.0.1", port, "private");
    let result =
        crate::network::smb_in_app_only::register_smb_volume_in_app_only("127.0.0.1", "private", None, None, port)
            .await;

    assert!(
        matches!(result, Err(MountError::AuthRequired { .. })),
        "a guest at the share is a sign-in question, got {result:?}"
    );
    assert!(
        crate::file_system::volume::manager::get_volume_manager()
            .get(volume_id.as_str())
            .is_none(),
        "a refused in-app dial registers nothing"
    );
}

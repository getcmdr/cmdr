//! SMB upgrade helpers: establish direct smb2 connections for OS-mounted SMB volumes.
//!
//! Shared across four upgrade paths:
//! 1. **Startup** (`file_system::upgrade_existing_smb_mounts`): scans existing mounts
//! 2. **Mount-time** (`volumes::lifecycle::try_upgrade_smb_mount`; GVFS shares on Linux:
//!    `volumes/platform/linux/gvfs_watcher.rs`): the mount watcher hears of a new mount
//! 3. **Pane-open** (`smb_pane_upgrade::upgrade_on_pane_open`): a pane lands on an OS-mounted share
//! 4. **Manual** (`smb_connect_directly`): user clicks "Connect directly"
//!
//! The auto paths (and Cmdr's own `mount_network_share`) dial through
//! [`register_smb_volume`], which honors the per-share "Use Cmdr's fast direct
//! connection" switch; [`return_to_os_mount`] is the way back when it goes off.
//!
//! Who a mount's server is (what to dial, what to call it, which saved credentials
//! go with it) is `smb_server_address`'s question.

use crate::ignore_poison::IgnorePoison;
use crate::network::os_mount_notice::FallbackNotice;
use crate::network::smb_connect_failure::CredentialsNeededReason;
use crate::network::smb_connect_failure::{
    DirectConnectOutcome, FailedDial, MountEvidence, SecurityRecord, UpgradeError, UpgradeFailure, dial_detail,
    log_direct_connect_failure, record_security_refusal,
};
use crate::network::smb_server_address::{
    AutoSignIn, ServerAddress, auto_sign_in, dialable_name, discover_server, friendly_server_name,
    get_keychain_password, resolve_server_address,
};
use crate::volumes::SmbMountInfo;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::VolumeId;

#[cfg(test)]
use crate::network::smb_mount_identity::MountIdentity;
use crate::network::smb_mount_identity::{IdentityRead, identity_from_statfs, read_identity_within};
pub(crate) use crate::network::smb_mount_identity::{MOUNT_READ_LIMIT, mounted_volume_id};

/// Delays between direct-connect attempts.
///
/// The first connect to a private LAN address shortly after launch routinely
/// comes back `EHOSTUNREACH` while the route and the macOS Local Network
/// permission settle, and the identical attempt moments later succeeds (three
/// times in one session on 2026-08-01, each followed by a clean connect).
/// Deliberately short: someone is watching a "Connecting directly…" toast.
const CONNECT_RETRY_BACKOFF: [std::time::Duration; 2] = [
    std::time::Duration::from_millis(300),
    std::time::Duration::from_millis(1200),
];

/// How long the attempts themselves may have taken before we stop retrying.
///
/// This is what keeps a genuinely-down server failing promptly. An `EHOSTUNREACH`
/// comes back instantly, so a real blip gets its retries; an attempt that ate the
/// 10 s connect timeout already answered the question, and stacking another would
/// triple a user's wait for nothing.
const CONNECT_RETRY_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

/// Runs `connect` and retries a failure that never reached the server.
///
/// Retries only when the attempts have been cheap AND the failure is one a
/// moment's wait can fix. An auth rejection is final (retrying risks locking the
/// account; the "Sign in" flow owns that recovery), and so is anything the
/// server itself answered with.
///
/// A failure comes back with its slowest attempt, which `UpgradeFailure::of_dial`
/// reads: only once the retries are spent does an instant `EHOSTUNREACH` say
/// something other than "the route is still settling".
pub(crate) async fn connect_with_retry<T, F, Fut>(mut connect: F) -> Result<T, FailedDial>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, smb2::Error>>,
{
    let started = std::time::Instant::now();
    let mut slowest_attempt = std::time::Duration::ZERO;
    let mut attempt = || {
        let attempt_started = std::time::Instant::now();
        let fut = connect();
        async move {
            let result = fut.await;
            (result, attempt_started.elapsed())
        }
    };
    for delay in CONNECT_RETRY_BACKOFF {
        let (result, took) = attempt().await;
        slowest_attempt = slowest_attempt.max(took);
        match result {
            Ok(value) => return Ok(value),
            Err(error) => {
                if UpgradeFailure::from_smb_error(&error) != UpgradeFailure::Unreachable
                    || started.elapsed() >= CONNECT_RETRY_BUDGET
                {
                    return Err(FailedDial { error, slowest_attempt });
                }
                log::debug!(
                    "Direct connect didn't reach the server: backend=smb2, error_kind={:?}, nt_status={:?}, {}, took={took:?}, detail={:?}; retrying in {delay:?}",
                    error.kind(),
                    error.status(),
                    dial_detail(&error),
                    cmdr_fs::log_detail::LogDetail(&error.to_string())
                );
                tokio::time::sleep(delay).await;
            }
        }
    }
    let (result, took) = attempt().await;
    result.map_err(|error| FailedDial {
        error,
        slowest_attempt: slowest_attempt.max(took),
    })
}

/// Whether `volume_id` already resolves to a HEALTHY direct smb2 volume, in
/// which case an upgrade has nothing to do.
///
/// Every upgrade path checks this immediately before connecting, not just at
/// entry: all three paths wait up to 1.5 s for mDNS first, and the startup pass
/// waits up to 15 s, so another path can finish the job during the wait. Without
/// the re-check we paid a TCP connect, a negotiate, and a session setup to
/// replace a perfectly good volume.
///
/// `Disconnected` deliberately does NOT count. That's the manual "Connect
/// directly" recovery path after a share dropped; short-circuiting it would
/// dead-end the user on a broken volume.
pub(crate) fn is_already_direct(volume_id: &str) -> bool {
    use crate::file_system::volume::{BackendKind, ConnectionState};
    // ❗ Both halves: a live SFTP or WebDAV session also reports `Direct`, and
    // treating one as an upgraded share would skip the mount this function guards.
    crate::file_system::volume::manager::get_volume_manager()
        .get(volume_id)
        .is_some_and(|v| v.backend_kind() == BackendKind::Smb && v.connection_state() == Some(ConnectionState::Direct))
}

/// One lock per volume id, so only one upgrade attempt for a given share is ever
/// in flight.
///
/// The map holds a small entry per SMB volume this run has tried to upgrade (a
/// handful), and the lock inside it is what the attempt actually waits on.
static VOLUME_UPGRADE_LOCKS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>,
> = std::sync::LazyLock::new(Default::default);

/// Takes the upgrade lock for `volume_id`, waiting for any attempt already
/// running on it.
///
/// **Why a lock and not another `is_already_direct` check.** Every path already
/// re-checks `is_already_direct` immediately before connecting, but that is a
/// check-then-act: two paths can both look, both see "not direct", and both
/// connect. They did, 20 ms apart, on the mount in ERR-ABXW4. The loser then
/// announced a kernel-mount fallback that the winner's session had already
/// disproved, and nothing retracts a notice once the frontend has it: the user
/// was told they were on the slow path while a direct session served their files.
///
/// Holding this across the connect turns the check into lock-check-act. The
/// second path waits, then sees the first path's `Direct` volume and skips, so
/// the false notice can't be raised and the redundant session, auth round-trip,
/// and volume replacement never happen either.
///
/// Held across the whole attempt (up to the 10 s connect timeout plus retries),
/// which is the point: a manual "Connect directly" that lands mid-attempt waits
/// for the real answer instead of racing to a second one.
pub(crate) async fn lock_volume_upgrade(volume_id: &str) -> tokio::sync::OwnedMutexGuard<()> {
    let lock = {
        let mut locks = VOLUME_UPGRADE_LOCKS.lock_ignore_poison();
        std::sync::Arc::clone(locks.entry(volume_id.to_string()).or_default())
    };
    lock.lock_owned().await
}

/// Every volume an upgrade was tried on this run. Each direct session was opened under
/// [`lock_volume_upgrade`], so this holds the id of every one, a dial still in flight included.
pub(crate) fn tried_volume_ids() -> Vec<String> {
    VOLUME_UPGRADE_LOCKS.lock_ignore_poison().keys().cloned().collect()
}

/// Whether an existing-mount upgrade pass is in flight.
static UPGRADE_PASS_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A single in-flight run of `file_system::upgrade_existing_smb_mounts`.
///
/// `note_network_action` fires on EVERY user networking action
/// (opening Network, "Connect to server…", clicking "Connect directly"), and
/// each pass waits up to 15 s for mDNS before it does anything. Two clicks nine
/// seconds apart stacked two passes that both fired blind. Holding this guard
/// for the lifetime of the pass means extra triggers are dropped instead of
/// queued; the running pass re-scans after its wait, so it still picks up
/// anything that mounted in the meantime.
pub(crate) struct UpgradePass;

impl UpgradePass {
    /// `Some` if no pass is in flight, `None` if one already is.
    pub(crate) fn begin() -> Option<Self> {
        use std::sync::atomic::Ordering;
        UPGRADE_PASS_PENDING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self)
    }
}

impl Drop for UpgradePass {
    fn drop(&mut self) {
        UPGRADE_PASS_PENDING.store(false, std::sync::atomic::Ordering::Release);
    }
}

/// The shares the adopter pass has dialed this run, by volume id: each gets ONE try
/// from the pass per app run.
///
/// The pass runs on every networking intent, and every Servers visit is one. Without
/// this, a share whose upgrade failed (a guest refusal, a missing password) was
/// re-dialed and its Keychain entry re-read on each visit: 24 rounds, 123 guest
/// refusals, and 276 Keychain lookups in one QA session. Retries belong to paths
/// where someone is looking at the share: the pane-open upgrade (its own cooldown),
/// the mount watcher on a remount, "Connect directly", and the per-share switch.
#[derive(Default)]
pub(crate) struct AdopterTries {
    tried: std::collections::HashSet<VolumeId>,
}

impl AdopterTries {
    /// The shares in `mounts` the pass hasn't tried yet, recording nothing: the
    /// pass's cheap pre-gate, which must not spend a try it may never make.
    pub(crate) fn untried(&self, mounts: Vec<(String, SmbMountInfo)>) -> Vec<(String, SmbMountInfo)> {
        mounts
            .into_iter()
            .filter(|(_, info)| !self.tried.contains(&adopter_volume_id(info)))
            .collect()
    }

    /// The shares in `mounts` the pass hasn't tried yet, each recorded as tried now.
    pub(crate) fn claim(&mut self, mounts: Vec<(String, SmbMountInfo)>) -> Vec<(String, SmbMountInfo)> {
        mounts
            .into_iter()
            .filter(|(_, info)| self.tried.insert(adopter_volume_id(info)))
            .collect()
    }
}

fn adopter_volume_id(info: &SmbMountInfo) -> VolumeId {
    crate::file_system::volume::smb_volume_id(&info.server, info.port, &info.share)
}

/// This run's [`AdopterTries`].
pub(crate) static ADOPTER_TRIES: std::sync::LazyLock<std::sync::Mutex<AdopterTries>> =
    std::sync::LazyLock::new(std::sync::Mutex::default);

/// Which of the kernel's SMB mounts an adopter pass should upgrade: every one whose
/// share `served_by_smb_volume` says has no session yet, once per share.
///
/// `kernel_smb_mounts` comes from the mount table, not the registry (see
/// `file_system::os_mounted_smb_shares`). Two mounts of one share (a DFS referral's
/// second mount inside the namespace root) are one volume, so they get one attempt,
/// from the share-root mount when there is one: two would dial twice whenever the
/// first attempt fails.
pub(crate) fn shares_to_adopt(
    kernel_smb_mounts: Vec<(String, SmbMountInfo)>,
    served_by_smb_volume: impl Fn(&str) -> bool,
) -> Vec<(String, SmbMountInfo)> {
    let mut picked: Vec<(VolumeId, String, SmbMountInfo)> = Vec::new();
    for (mount_path, info) in kernel_smb_mounts {
        let volume_id = crate::file_system::volume::smb_volume_id(&info.server, info.port, &info.share);
        if served_by_smb_volume(volume_id.as_str()) {
            continue;
        }
        match picked.iter_mut().find(|(id, _, _)| *id == volume_id) {
            Some(slot) if slot.2.subpath.is_some() && info.subpath.is_none() => *slot = (volume_id, mount_path, info),
            Some(_) => {}
            None => picked.push((volume_id, mount_path, info)),
        }
    }
    picked.into_iter().map(|(_, path, info)| (path, info)).collect()
}

/// Register `new_volume` under `volume_id`, retiring any predecessor first.
///
/// **The predecessor is superseded, never unmounted.** A re-register (a manual
/// "Connect directly", an `NSWorkspaceDidMountNotification`, a redundant
/// upgrade pass) means a newer instance owns the id, NOT that the device went
/// away. Anything that grabbed an `Arc` before the swap is still using the old
/// instance: a running transfer holds `src_vol` / `dst_vol` clones for its whole
/// duration (`cmdr_operations::transfer::volume::copy`), a viewer holds a read
/// stream, the indexer holds a scan session. `on_unmount` here dropped the smb2
/// session under all of them and killed a live copy with `DeviceDisconnected` on
/// a healthy connection. `Volume::on_superseded` retires the id-scoped parts
/// (watcher, scan pool, state events) and leaves the session to be released when
/// the last `Arc` drops.
///
/// `SmbVolume::on_superseded` is lock-free, but the trait's DEFAULT delegates to
/// `on_unmount`, which uses `blocking_write()` / `blocking_lock()` (designed for
/// the sync FSEvents thread) and panics inside a tokio runtime. `spawn_blocking`
/// keeps that default legal for any backend. Awaited so the retirement completes
/// before `register` swaps the new volume in.
pub(crate) async fn register_replacing_predecessor(
    volume_id: &VolumeId,
    new_volume: std::sync::Arc<dyn crate::file_system::volume::Volume>,
) {
    let manager = crate::file_system::volume::manager::get_volume_manager();
    // Ask BEFORE retiring anyone. When a second mount root claims this ID (macOS
    // suffixes the later mount of one share), the registry keeps the incumbent and
    // only records the new root, so retiring the incumbent here would leave the ID
    // pointing at a volume whose watcher we just stopped: the share stays listed
    // and silently stops seeing its own changes.
    let refused = manager.would_keep_incumbent(volume_id.as_str(), new_volume.root());
    // Carry the mount roots across before anyone is retired. The registry keeps
    // the roots it has for this ID either way, so whichever instance ends up
    // holding it has to know where each of them sits inside the share, or a later
    // promotion has to refuse a root that is perfectly good.
    carry_mount_roots(manager.get(volume_id.as_str()).as_deref(), new_volume.as_ref());
    if !refused && let Some(prev) = manager.get(volume_id.as_str()) {
        log::debug!("Replacing existing volume at id={volume_id}; retiring the predecessor (session stays up)");
        let _ = tokio::task::spawn_blocking(move || prev.on_superseded()).await;
    }
    manager.register(volume_id, new_volume);
    // The panes open on this share were read by the backend just replaced, the
    // kernel mount's paths decompose every name, and the direct connection matches
    // names byte-for-byte: re-read them through the new one, in its spelling.
    if !refused {
        crate::listing_host::listings().respell_on_volume(volume_id.as_str());
    }

    // Tell the frontend the volume's connection state changed (os_mount → direct).
    // The auto-upgrade paths often coincide with an FSEvents mount event that triggers
    // a broadcast anyway, but the after-sign-in and already-mounted paths have no
    // mount event at all: without this, the picker keeps the stale os_mount dot.
    crate::volume_broadcast::emit_volumes_changed();
}

/// Hands the incoming SMB volume every mount root the outgoing one knew about,
/// and tells the outgoing one where the incoming root sits inside the share.
///
/// A no-op unless both sides are `SmbVolume`s. The registry deals in
/// `dyn Volume`, and a mount anchor is a notion only this backend has. Why the
/// exchange goes both ways: `SmbVolume::exchange_mount_roots_with`.
fn carry_mount_roots(
    incumbent: Option<&dyn crate::file_system::volume::Volume>,
    newcomer: &dyn crate::file_system::volume::Volume,
) {
    use cmdr_smb::volume::SmbVolume;

    let (Some(incumbent), Some(newcomer)) = (
        incumbent.and_then(|v| v.as_any().downcast_ref::<SmbVolume>()),
        newcomer.as_any().downcast_ref::<SmbVolume>(),
    ) else {
        return;
    };
    newcomer.exchange_mount_roots_with(incumbent);
}

/// Tries to establish a direct smb2 connection and register as `SmbVolume`.
///
/// Best-effort: logs a warning on failure, and raises the kernel-mount notice when
/// `notice` says someone is watching. The FSEvents watcher will register a
/// `LocalPosixVolume` as fallback.
pub(crate) async fn register_smb_volume(
    server: &str,
    share: &str,
    mount_path: &str,
    username: Option<&str>,
    password: Option<&str>,
    port: u16,
    notice: FallbackNotice,
) {
    use cmdr_smb::volume::connect_smb_volume;
    use std::sync::Arc;

    // Resolve mDNS service names (like "Testnas._smb._tcp.local") to an IP.
    // Nothing to dial means nothing to do THIS pass: dialing the service name
    // anyway can only burn the resolver timeout and report a failure that isn't
    // one. The pass that runs once discovery goes active resolves it and connects.
    let ServerAddress::Connectable(resolved_server) = resolve_server_address(server) else {
        log::debug!(
            "Leaving {mount_path} on the kernel mount for now: server={server:?} isn't discovered yet",
            mount_path = LogPrivate::dir_path(mount_path),
            server = LogPrivate::host(server),
        );
        return;
    };

    // Derive the volume ID before connect so SmbVolume's internal ID, the
    // ID we pass to `connect_smb_volume`, and the ID the OS-event watcher
    // computes via `volume_id_for_mount` all agree. Statfs is the canonical
    // source — `server` as passed in may be an mDNS service name or display
    // string that wouldn't match what the watcher later sees.
    //
    // A mount that doesn't answer stays on the kernel mount, and nothing is
    // announced: its identity is what keys the volume, so a guess could file it
    // under another share's id, and the notice's retry would meet the same silent
    // mount. The next mount event or upgrade pass asks again.
    let identity = match read_identity_within(mount_path, MOUNT_READ_LIMIT, identity_from_statfs).await {
        IdentityRead::Answered(identity) => identity,
        IdentityRead::NotResponding => {
            log::warn!(
                "Leaving {mount_path} on the kernel mount: it didn't answer a status read within {MOUNT_READ_LIMIT:?}, so there's no telling which volume it is",
                mount_path = LogPrivate::dir_path(mount_path),
            );
            return;
        }
    };
    // An SMB mount that answered is what vouches for the server if the dial is
    // refused on the way: the Mac reaches it, so a refusal is this Mac's own.
    let mount = if identity.is_some() {
        MountEvidence::Answered
    } else {
        MountEvidence::NoAnswer
    };
    let share_root = identity.as_ref().map(|i| i.share_root.clone()).unwrap_or_default();
    let volume_id = identity
        .map(|i| i.volume_id)
        .unwrap_or_else(|| crate::file_system::volume::smb_volume_id(server, port, share));

    // Serialize against any other attempt on this same volume, then re-check under
    // the lock. Another path (a manual "Connect directly", the mount-time upgrade,
    // an earlier pass) may have finished the job while we waited on mDNS or on the
    // lock itself. Replacing a healthy direct volume costs a whole session setup
    // and hands every in-flight holder to a superseded instance for no reason.
    let _upgrade_guard = lock_volume_upgrade(volume_id.as_str()).await;
    if is_already_direct(volume_id.as_str()) {
        log::debug!("{volume_id} is already a direct smb2 connection; skipping the upgrade");
        return;
    }
    // "Connect directly to SMB shares" off means no share does, whoever mounted it: a mount
    // from the Servers list and a saved share's both arrive here without having asked.
    if !crate::file_system::is_direct_smb_enabled() {
        log::debug!("Direct SMB is switched off, so not upgrading {volume_id} from the OS mount");
        return;
    }
    // The user's per-share switch, read at act time for the same reason: a toggle
    // flipped during the mDNS wait still counts. Both spellings go in, because the
    // statfs name and the address it resolved to are one server and either may be
    // the one the choice was saved under. A share that stays on the OS mount never
    // dials, so it never fails, and never raises a fallback notice either.
    if !crate::network::known_shares::direct_connection_enabled(&[server, &resolved_server], share) {
        log::debug!(
            "share={share:?} on server={server:?} is set to stay on the macOS mount; not upgrading {volume_id}",
            share = LogPrivate::volume(share),
            server = LogPrivate::host(server),
        );
        return;
    }

    // Checked here, after the act-time checks, so a share that wouldn't dial never waits on a lookup.
    let Ok(resolved_server) = dialable_name(&resolved_server).await else {
        log::warn!(
            target: "smb_fallback",
            "Leaving {mount_path} on the kernel mount: nothing resolves server={server:?}, so there's no address to dial",
            mount_path = LogPrivate::dir_path(mount_path),
            server = LogPrivate::host(&resolved_server),
        );
        let reason = UpgradeFailure::Unreachable;
        crate::network::os_mount_notice::announce_os_mount_fallback(
            server,
            volume_id.as_str(),
            share,
            reason,
            None,
            notice,
        );
        return;
    };

    log::debug!(
        "Establishing smb2 connection for SmbVolume: host={:?}, port={}, share={:?}",
        LogPrivate::host(&resolved_server),
        port,
        LogPrivate::volume(share)
    );

    let params = cmdr_smb::volume::SmbConnectionParams::new(&resolved_server, share, port, username, password);
    match connect_with_retry(|| {
        connect_smb_volume(
            share,
            cmdr_smb::volume::MountAnchor::new(mount_path, &share_root),
            &volume_id,
            params.clone(),
            crate::volume_host::host(),
        )
    })
    .await
    {
        Ok(volume) => {
            crate::network::smb_server_guid::record_session_guid(&volume, volume_id.as_str(), share, username).await;
            // Overwrite-with-retire so SmbVolume always wins over any
            // LocalPosixVolume the watcher may have registered in the race
            // window, and any prior SmbVolume is retired (not torn down) before
            // we replace it.
            register_replacing_predecessor(&volume_id, Arc::new(volume)).await;
            log::info!(
                "Registered SmbVolume for {} (id={})",
                LogPrivate::dir_path(mount_path),
                volume_id
            );
            // This server is off the slow path, so the next genuine fallback on it is
            // news again rather than a repeat.
            crate::network::os_mount_notice::clear_os_mount_notice(server);
            // The session is installed and Direct. If the user had indexing
            // enabled for this volume (a persisted index DB with a completed
            // scan), resume it — the backend-autonomous recovery that keeps a NAS
            // index from silently going dark after a disconnect/restart. No-op for
            // a never-enabled share.
            crate::index_host::index().resume_after_reconnect(volume_id.to_string());
        }
        Err(dial) => {
            let security = record_security_refusal(volume_id.as_str(), &dial);
            let reason = UpgradeFailure::of_dial(&dial, mount);
            // A refusal says the share needs an account, which the notice offers to sign in with.
            let sign_in = CredentialsNeededReason::of_refused_dial(&dial.error, username);
            // The raw error belongs in the log, where it's the diagnostic. The volume
            // stays on the OS mount, which still works, at a fraction of the speed.
            log_direct_connect_failure(
                server,
                share,
                &dial,
                reason,
                DirectConnectOutcome::StaysOnKernelMount,
                username,
            );
            // And tell the person, once per server, if the caller says someone is
            // watching: this is the only path that leaves someone on the slow
            // connection with nothing but a small yellow dot to notice it by. The
            // reason rides along so the notice can drop its retry button for the one
            // failure repeating it cannot fix.
            //
            // Except when the share isn't on the kernel mount either: under "Always require
            // SMB encryption" an unencrypted mount is refused too, so "you're still connected
            // through macOS" would be untrue. The pane's own refusal says why and offers the
            // setting (`smb_mount_gate`, #966).
            //
            // Or when the security notice already speaks for it: a sign-in reply refused for its
            // signature raises `SmbDirectSignatureRefused`, and this one's "Try connecting
            // directly" would only be refused again (#1013).
            if security == SecurityRecord::RaisesNotice {
                log::debug!(
                    "Not announcing the kernel-mount fallback for share={:?}: the security notice speaks for it",
                    LogPrivate::volume(share)
                );
            } else if reason == UpgradeFailure::EncryptionRequired
                && crate::network::smb_mount_gate::refuses(volume_id.as_str()).await
            {
                log::debug!(
                    "Not announcing the kernel-mount fallback for share={:?}: the mount is refused for encryption too",
                    LogPrivate::volume(share)
                );
            } else {
                crate::network::os_mount_notice::announce_os_mount_fallback(
                    server,
                    volume_id.as_str(),
                    share,
                    reason,
                    sign_in,
                    notice,
                );
            }
        }
    }
}

/// Resolve the mount's hostname (with mDNS wait), look up stored Keychain
/// credentials, and register the OS-mounted SMB share as a direct smb2 volume.
///
/// Single entry point for the three fire-and-forget auto-upgrade paths: startup
/// (`file_system::upgrade_existing_smb_mounts`), mount-time
/// (`volumes::lifecycle::try_upgrade_smb_mount`, Linux's `gvfs_watcher.rs`), and pane-open
/// (`smb_pane_upgrade::upgrade_on_pane_open`). A private copy that used the one-shot
/// `resolve_ip_to_hostname` looked up creds by LAN IP and missed hostname-keyed
/// creds → guest → `STATUS_LOGON_FAILURE`. Keeping every caller here means the
/// resolver choice can't drift between them. (The manual "Connect directly" path uses
/// `try_smb_upgrade` instead, because it surfaces `CredentialsNeeded` to prompt.)
///
/// Uses `discover_server` (holds the mDNS browse and polls the host cache up to
/// 1500 ms), not the one-shot resolver: macOS auto-remounts give us the LAN IP
/// via statfs, but stored creds are keyed by the mDNS hostname (e.g.
/// `smb://testnas/share`), and a service-name mount needs an address. A no-wait
/// lookup races mDNS and misses. Fails open: if mDNS never warms, the IP-keyed
/// lookup still runs, then guest, but only for a mount that is a guest's too
/// (`mount_account`, [`auto_sign_in`]). The browse stays held until the dial is done, so
/// every identity answer on the way reads fresh evidence.
///
/// `notice` is the caller's answer to "is anyone watching this share?"
/// ([`FallbackNotice`]): the startup pass says no, the mount watcher and the
/// pane-open upgrade say yes.
/// `lookup` says whether a person started it ([`CredentialLookup`](super::smb_server_address::CredentialLookup)): only then is the
/// Keychain read (network `DETAILS.md` § "The OS-mount upgrade reads the Keychain only for a person").
pub(crate) async fn resolve_and_register_smb_volume(
    server: &str,
    share: &str,
    mount_path: &str,
    port: u16,
    mount_account: Option<&str>,
    notice: FallbackNotice,
    lookup: crate::network::smb_server_address::CredentialLookup,
) {
    let discovered = discover_server(server, std::time::Duration::from_millis(1500)).await;
    let creds = get_keychain_password(server, discovered.hostname.as_deref(), port, share, mount_path, lookup).await;
    let notice = crate::network::os_mount_notice::notice_for_lookup(notice, lookup, creds.is_some());
    match auto_sign_in(mount_account, creds) {
        AutoSignIn::Saved { username, password } => {
            register_smb_volume(
                server,
                share,
                mount_path,
                Some(&username),
                Some(&password),
                port,
                notice,
            )
            .await;
        }
        AutoSignIn::Guest => register_smb_volume(server, share, mount_path, None, None, port, notice).await,
        AutoSignIn::StayOnMount { account } => log::info!(
            target: "smb_fallback",
            "server={server:?}, share={share:?} is mounted as user={account:?}, and Cmdr has no saved password for it, so it stays on the kernel mount rather than connecting as a guest with fewer rights. \"Connect directly\" asks for the password.",
            server = LogPrivate::host(server),
            share = LogPrivate::volume(share),
            account = LogPrivate::user(&account),
        ),
    }
    crate::volumes::let_go_if_unmounted(mount_path);
}

/// Hands the share under `volume_id` back to the macOS mount it rides on, when a
/// direct smb2 session serves it. Returns whether there was a session to hand back.
///
/// The reverse of an upgrade, and built from the same parts: under the same
/// per-volume lock (so it can't interleave with an attempt in flight), and through
/// [`register_replacing_predecessor`], so the session is superseded, never
/// unmounted, and a copy running on it finishes on the session it started on. The
/// OS mount never went anywhere (the direct session is a "sneaky mount" beside it),
/// so a `LocalPosixVolume` at the same root serves the share from here on.
///
/// A share with no OS mount under its session keeps the session, since nothing else could
/// serve it: one connected in-app-only, or one whose mount went away.
pub(crate) async fn return_to_os_mount(volume_id: &str) -> bool {
    use crate::file_system::volume::BackendKind;

    let _upgrade_guard = lock_volume_upgrade(volume_id).await;
    let manager = crate::file_system::volume::manager::get_volume_manager();
    let Some((volume_id, current)) = manager.registered(volume_id) else {
        return false;
    };
    if current.backend_kind() != BackendKind::Smb || !current.paths_are_os_visible() {
        return false;
    }
    // Behind the encryption gate while "Always require SMB encryption" is on.
    // The OS path the registry read the mount's root from.
    let Ok(mount_root) = current.root().to_native_row() else {
        return false;
    };
    let Some(os_mount) = crate::network::smb_mount_gate::os_mount_volume(current.name(), &mount_root) else {
        return false;
    };
    register_replacing_predecessor(&volume_id, os_mount).await;
    // The session's watcher stopped with it, and nothing on the OS mount sees another
    // machine's changes, so an index of this share can't go on reading as fresh.
    crate::index_host::index().on_watch_gap(
        cmdr_index::WatchScope::Volume(volume_id.as_str()),
        cmdr_index::WatchGap::WatcherStopped,
    );
    log::info!(
        "Handed {volume_id} back to the macOS mount at {}",
        LogPrivate::dir_path(&mount_root)
    );
    true
}

/// Attempts the smb2 connection for the mount `info` describes, and registers the
/// volume. Returns `Ok(())` on success.
///
/// `info` is the caller's read of the mount, anchor included, so this never reads
/// it again: a second `statfs` would be one more unbounded wait on a mount that may
/// have just stopped answering.
pub(crate) async fn try_smb_upgrade(
    info: &SmbMountInfo,
    mount_path: &str,
    username: Option<&str>,
    password: Option<&str>,
    volume_id: &VolumeId,
) -> Result<(), UpgradeError> {
    upgrade_asked_by(WhoAsked::APerson, info, mount_path, username, password, volume_id).await
}

/// [`try_smb_upgrade`] for an operation that needs the direct connection, ❌ never past a switch
/// the person turned off: read again under the upgrade lock, right before the dial.
pub(crate) async fn upgrade_unless_switched_off(
    info: &SmbMountInfo,
    mount_path: &str,
    username: Option<&str>,
    password: Option<&str>,
    volume_id: &VolumeId,
) -> Result<(), UpgradeError> {
    upgrade_asked_by(WhoAsked::AnOperation, info, mount_path, username, password, volume_id).await
}

/// Whose wish an upgrade is: a press on "Connect directly" is consent, an operation's need isn't.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WhoAsked {
    APerson,
    AnOperation,
}

async fn upgrade_asked_by(
    who: WhoAsked,
    info: &SmbMountInfo,
    mount_path: &str,
    username: Option<&str>,
    password: Option<&str>,
    volume_id: &VolumeId,
) -> Result<(), UpgradeError> {
    use cmdr_smb::volume::connect_smb_volume;
    use std::sync::Arc;

    let (server, share, port) = (info.server.as_str(), info.share.as_str(), info.port);

    // Resolve mDNS service names to connectable addresses
    let display = friendly_server_name(server);
    // The user asked for this one, so answer rather than go quiet — but answer
    // now. Dialing an undiscovered service name spends the resolver's timeout to
    // reach the same place, and `Unreachable` is what it means: we can't find
    // this server on the network right now.
    let ServerAddress::Connectable(resolved_server) = resolve_server_address(server) else {
        log::info!(
            target: "smb_fallback",
            "server={server:?}, share={share:?} can't be dialed: mDNS hasn't discovered it, so there's no address for it yet.",
            server = LogPrivate::host(server),
            share = LogPrivate::volume(share),
        );
        return Err(UpgradeError::Network {
            reason: UpgradeFailure::Unreachable,
            display_name: display,
        });
    };

    // Same lock and re-check as the auto path: the 1.5 s mDNS wait upstream is
    // enough time for another path to have upgraded this volume already, and if one
    // is mid-attempt we want its answer rather than a second connection racing it.
    let _upgrade_guard = lock_volume_upgrade(volume_id.as_str()).await;
    if is_already_direct(volume_id.as_str()) {
        log::debug!("{volume_id} is already a direct smb2 connection; nothing to upgrade");
        return Ok(());
    }
    if who == WhoAsked::AnOperation
        && !(crate::file_system::is_direct_smb_enabled()
            && crate::network::known_shares::direct_connection_enabled(&[server, &resolved_server], share))
    {
        log::info!("{volume_id} was switched to stay on the OS mount; not dialing");
        return Err(UpgradeError::Network {
            reason: UpgradeFailure::Unexpected,
            display_name: display,
        });
    }
    // Unreachable, like an undiscovered service name above (`NameNotFound` says why).
    let Ok(resolved_server) = dialable_name(&resolved_server).await else {
        log::info!(
            target: "smb_fallback",
            "server={server:?}, share={share:?} can't be dialed: nothing resolves its name.",
            server = LogPrivate::host(server),
            share = LogPrivate::volume(share),
        );
        return Err(UpgradeError::Network {
            reason: UpgradeFailure::Unreachable,
            display_name: display,
        });
    };

    let params = cmdr_smb::volume::SmbConnectionParams::new(&resolved_server, share, port, username, password);
    let share_root = info.subpath.clone().unwrap_or_default();
    match connect_with_retry(|| {
        connect_smb_volume(
            share,
            cmdr_smb::volume::MountAnchor::new(mount_path, &share_root),
            volume_id,
            params.clone(),
            crate::volume_host::host(),
        )
    })
    .await
    {
        Ok(volume) => {
            crate::network::smb_server_guid::record_session_guid(&volume, volume_id.as_str(), share, username).await;
            register_replacing_predecessor(volume_id, Arc::new(volume)).await;
            log::info!(
                "Registered SmbVolume for {} (id={})",
                LogPrivate::dir_path(mount_path),
                volume_id
            );
            // Same as the auto path: the server is off the kernel mount, so a later
            // fallback on it is worth a fresh notice.
            crate::network::os_mount_notice::clear_os_mount_notice(server);
            // Manual "Connect directly" also installs a Direct session; resume the
            // drive index the same way the auto-upgrade path does (no-op unless the
            // user had it enabled), so the two install paths stay consistent.
            crate::index_host::index().resume_after_reconnect(volume_id.to_string());
            Ok(())
        }
        Err(dial) => {
            // Its `SecurityRecord` goes unread: the manual path has no fallback notice to quiet,
            // and the caller surfaces the typed `UpgradeError` itself.
            record_security_refusal(volume_id.as_str(), &dial);
            // `info` IS the caller's answered read of the mount, under
            // `MOUNT_READ_LIMIT`: there's no `SmbMountInfo` without one.
            let mount = MountEvidence::Answered;
            // The raw error stays in the log where it's useful; the caller gets the
            // typed reason and the frontend writes the sentence.
            log_direct_connect_failure(
                &resolved_server,
                share,
                &dial,
                UpgradeFailure::of_dial(&dial, mount),
                DirectConnectOutcome::SurfacedToCaller,
                username,
            );
            Err(UpgradeError::from_failed_dial(&dial, mount, username, display))
        }
    }
}

#[cfg(test)]
#[path = "smb_upgrade_test.rs"]
mod tests;

#[cfg(test)]
#[path = "smb_upgrade_respell_test.rs"]
mod respell_tests;

//! Giving the SMB shares the OS has mounted already their direct connection, at launch and on each
//! visit to the Servers list. `file_system/volume/backends/DETAILS.md` § "SMB auto-upgrade
//! lifecycle".

use crate::ignore_poison::IgnorePoison;
use crate::network::from_app::FromApp;
use crate::network::os_mount_notice::FallbackNotice;
use crate::network::smb_server_address::CredentialLookup;
use crate::network::smb_switches::is_direct_smb_enabled;
use crate::network::smb_upgrade;
use crate::network::{DiscoveryState, discovery_gate, get_discovery_state_value, is_network_enabled};
use crate::volumes::{SmbMountInfo, smb_mounts};
use cmdr_fs::volume::VolumeId;
use cmdr_volumes::VolumeManager;

/// The target these lines have always had: filters and past reports know it.
const LOG_TARGET: &str = "cmdr_lib::file_system";

/// Upgrades all existing SMB mounts to direct smb2 connections (background task).
///
/// Reads the kernel's mount table for SMB shares no `SmbVolume` serves yet
/// ([`os_mounted_smb_shares`]), and tries to establish a parallel smb2 session for
/// each. Non-blocking: failures are logged and skipped.
///
/// If any SMB mounts are found, holds the mDNS browse for the pass so the
/// upgrade's credential lookup (keyed by hostname, not IP) can find a password this
/// session already read. ❗ Memory only (`CredentialLookup::SessionOnly`): this pass
/// never reads the Keychain, so a share whose password nobody read yet stays on the
/// macOS mount until a pane opens it (#1515).
/// This mirrors the manual "Connect directly" and mount-time auto-upgrade paths,
/// so existing OS-mounted SMB shares get the same treatment as new ones — see
/// "SMB upgrade waits briefly for mDNS to warm" in `network/DETAILS.md`.
/// Starting the browse will pop the macOS Local Network prompt
/// once per app on first launch; that's the trade-off for not requiring users
/// to click "Connect directly" on every relaunch when they have direct-SMB on
/// and an existing mount.
///
/// Returns silently when:
/// - the run may not adopt pre-existing network mounts (an E2E run: the only
///   mounts here are the developer's own — see
///   `test_mode::may_adopt_preexisting_network_mounts`),
/// - direct-SMB is disabled (`network.directSmbConnection`),
/// - or the mount table lists no SMB share left to upgrade (no scan cost, no prompt),
///   counting a share this pass already tried this run as done: each gets one try
///   from here per run ([`AdopterTries`]).
///
/// `let_go_if_unmounted` is `smb_upgrade::resolve_and_register_smb_volume`'s.
pub fn upgrade_existing_smb_mounts(app: &FromApp, let_go_if_unmounted: fn(&str)) {
    // Before the scan, not after: an E2E run must not so much as look at what the
    // developer has mounted, let alone connect to it or speak about it.
    if !crate::test_mode::may_adopt_preexisting_network_mounts() {
        log::debug!(target: LOG_TARGET, "Under an E2E run; not adopting the machine's pre-existing SMB mounts");
        return;
    }

    if !is_direct_smb_enabled() {
        log::debug!(target: LOG_TARGET, "Direct SMB connections disabled, skipping startup upgrade");
        return;
    }

    // Cheap gate only: is there anything here at all? Kicking off mDNS pops the
    // macOS Local Network prompt, so a machine with no SMB mounts must not reach
    // it. The list this returns is NOT what we act on (see below).
    //
    // Only shares this pass hasn't tried yet this run ([`AdopterTries`]):
    // the pass runs on every Servers visit, and re-dialing a share whose try failed
    // costs a dial each time. The pane-open upgrade owns the retries.
    let tries = &ADOPTER_TRIES;
    let mounted = os_mounted_smb_shares(app.live.registry);
    if tries.lock_ignore_poison().untried(mounted).is_empty() {
        log::debug!(target: LOG_TARGET, "No SMB mounts left for the adopter pass to try");
        return;
    }

    // One pass at a time. `note_network_action` calls us on every
    // user networking action, and each pass then sits in `wait_for_mdns_ready`
    // for up to 15 s: two clicks nine seconds apart used to stack two passes
    // that both fired blind, replacing an already-healthy volume twice.
    let Some(pass) = UpgradePass::begin() else {
        log::debug!(target: LOG_TARGET, "An SMB upgrade pass is already in flight; not starting another");
        return;
    };

    // Hold the mDNS browse for the whole pass so the per-volume hostname resolution
    // can find the host. Without it, the credential lookup misses on auth-required
    // shares (creds are keyed by hostname like `smb://testnas/share`, not by IP).
    // Each volume's own `discover_server` holds it too; this one covers the wait
    // below. `None` with networking off, and the pass goes ahead on IPs alone.
    let browse = is_network_enabled().then(discovery_gate::hold);

    // On the runtime handed in, ❌ never `tokio::spawn`: this runs during `setup()`, on a thread
    // with no runtime of its own.
    // Wait for mDNS discovery to reach Active state (initial burst complete) so hostname
    // resolution is available for the credential lookup.
    let runtime = app.host.runtime();
    let app = app.clone();
    runtime.spawn(async move {
        let _pass = pass; // released when this task ends, whatever the outcome
        let _browse = browse;
        if _browse.is_some() {
            wait_for_mdns_ready().await;
        }

        // Scan AFTER the wait, never before. The wait is up to 15 s long, and in
        // that window another path (a manual "Connect directly", the FSEvents
        // mount-time upgrade) can have made these volumes direct already, while
        // a share mounted during the wait wouldn't be in a pre-scan at all. Both
        // halves of that were real: acting on a 15-second-old list is what
        // replaced a healthy volume out from under a running copy.
        let mounted = os_mounted_smb_shares(app.live.registry);
        let volumes_to_upgrade = tries.lock_ignore_poison().claim(mounted);
        if volumes_to_upgrade.is_empty() {
            log::debug!(target: LOG_TARGET, "Nothing left to upgrade once mDNS settled");
            return;
        }

        log::info!(
            target: LOG_TARGET,
            "Upgrading {} SMB mount(s) to direct connections",
            volumes_to_upgrade.len()
        );

        for (mount_path, info) in volumes_to_upgrade {
            // Shared with the mount-time auto-upgrade path. Uses the mDNS
            // host-cache wait so creds keyed by hostname (the common case) are
            // found instead of falling back to guest. Re-checks freshness once
            // more just before connecting (`smb_upgrade::is_already_direct`),
            // since each volume's own 1.5 s mDNS wait reopens the window.
            //
            // Quiet: nobody asked about these shares, and a notice arriving
            // unprompted at launch reads as something going wrong. The yellow dot
            // still marks a share left on the kernel mount.
            smb_upgrade::resolve_and_register_smb_volume(
                &app,
                &info,
                &mount_path,
                FallbackNotice::StayQuiet,
                CredentialLookup::SessionOnly,
                let_go_if_unmounted,
            )
            .await;
        }

        // Notify frontend to refresh volume list so indicators update from yellow to green
        app.live.news.volumes_changed();
    });
}

/// The OS-mounted SMB shares that don't have a Cmdr smb2 session yet, as
/// `(mount_path, mount_info)`.
///
/// Read off the kernel's mount table (`getfsstat(MNT_NOWAIT)` / `/proc/mounts`), ❌
/// never the volume registry: that fills on a background thread that `statfs`es
/// every mount, so at launch it lags the kernel by seconds, and asking it is how
/// the launch pass read "no SMB mounts" with four of them up (issue #123). The
/// table is non-blocking and local, so the cheap gate can't stall on a hung share
/// or reach the network.
///
/// A share an `SmbVolume` serves (whatever its connection state) is excluded: it
/// already has a session, and a `Disconnected` one owns its own recovery through
/// `attempt_reconnect` rather than through a replacement. An unreadable table
/// reads as nothing to do: the next pass asks again.
fn os_mounted_smb_shares(volumes: &VolumeManager) -> Vec<(String, SmbMountInfo)> {
    let Some(kernel_smb_mounts) = smb_mounts() else {
        log::debug!(target: LOG_TARGET, "The mount table wouldn't answer; no SMB mounts to upgrade this pass");
        return Vec::new();
    };
    shares_to_adopt(kernel_smb_mounts, |volume_id| {
        volumes
            .get(volume_id)
            .is_some_and(|v| v.backend_kind() == cmdr_fs::volume::BackendKind::Smb)
    })
}

/// Waits until mDNS discovery reaches the `Active` state (initial burst complete).
///
/// Polls every 500ms for up to 15 seconds. If discovery never reaches Active,
/// proceeds anyway: the upgrade will try without hostname resolution and may
/// fall back to guest access.
async fn wait_for_mdns_ready() {
    for _ in 0..30 {
        match get_discovery_state_value() {
            DiscoveryState::Active => {
                log::debug!(target: LOG_TARGET, "mDNS discovery is Active, proceeding with SMB upgrades");
                return;
            }
            _ => tokio::time::sleep(std::time::Duration::from_millis(500)).await,
        }
    }
    log::debug!(target: LOG_TARGET, "mDNS discovery didn't reach Active within 15s, proceeding anyway");
}

/// Whether an existing-mount upgrade pass is in flight.
static UPGRADE_PASS_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A single in-flight run of [`upgrade_existing_smb_mounts`].
///
/// `note_network_action` fires on EVERY user networking action
/// (opening Network, "Connect to server…", clicking "Connect directly"), and
/// each pass waits up to 15 s for mDNS before it does anything. Two clicks nine
/// seconds apart stacked two passes that both fired blind. Holding this guard
/// for the lifetime of the pass means extra triggers are dropped instead of
/// queued; the running pass re-scans after its wait, so it still picks up
/// anything that mounted in the meantime.
struct UpgradePass;

impl UpgradePass {
    /// `Some` if no pass is in flight, `None` if one already is.
    fn begin() -> Option<Self> {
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
struct AdopterTries {
    tried: std::collections::HashSet<VolumeId>,
}

impl AdopterTries {
    /// The shares in `mounts` the pass hasn't tried yet, recording nothing: the
    /// pass's cheap pre-gate, which must not spend a try it may never make.
    fn untried(&self, mounts: Vec<(String, SmbMountInfo)>) -> Vec<(String, SmbMountInfo)> {
        mounts
            .into_iter()
            .filter(|(_, info)| !self.tried.contains(&adopter_volume_id(info)))
            .collect()
    }

    /// The shares in `mounts` the pass hasn't tried yet, each recorded as tried now.
    fn claim(&mut self, mounts: Vec<(String, SmbMountInfo)>) -> Vec<(String, SmbMountInfo)> {
        mounts
            .into_iter()
            .filter(|(_, info)| self.tried.insert(adopter_volume_id(info)))
            .collect()
    }
}

fn adopter_volume_id(info: &SmbMountInfo) -> VolumeId {
    cmdr_fs::volume::smb_volume_id(&info.server, info.port, &info.share)
}

/// This run's [`AdopterTries`].
static ADOPTER_TRIES: std::sync::LazyLock<std::sync::Mutex<AdopterTries>> =
    std::sync::LazyLock::new(std::sync::Mutex::default);

/// Which of the kernel's SMB mounts an adopter pass should upgrade: every one whose
/// share `served_by_smb_volume` says has no session yet, once per share.
///
/// `kernel_smb_mounts` comes from the mount table, not the registry (see
/// [`os_mounted_smb_shares`]). Two mounts of one share (a DFS referral's
/// second mount inside the namespace root) are one volume, so they get one attempt,
/// from the share-root mount when there is one: two would dial twice whenever the
/// first attempt fails.
fn shares_to_adopt(
    kernel_smb_mounts: Vec<(String, SmbMountInfo)>,
    served_by_smb_volume: impl Fn(&str) -> bool,
) -> Vec<(String, SmbMountInfo)> {
    let mut picked: Vec<(VolumeId, String, SmbMountInfo)> = Vec::new();
    for (mount_path, info) in kernel_smb_mounts {
        let volume_id = cmdr_fs::volume::smb_volume_id(&info.server, info.port, &info.share);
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

#[cfg(test)]
#[path = "smb_launch_upgrade_test.rs"]
mod tests;

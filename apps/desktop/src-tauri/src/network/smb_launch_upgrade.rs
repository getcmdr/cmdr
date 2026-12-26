//! Giving the SMB shares the OS has mounted already their direct connection, at launch and on each
//! visit to the Servers list. `file_system/volume/backends/DETAILS.md` § "SMB auto-upgrade
//! lifecycle".

use crate::ignore_poison::IgnorePoison;
use crate::network::os_mount_notice::FallbackNotice;
use crate::network::smb_server_address::CredentialLookup;
use crate::network::smb_switches::is_direct_smb_enabled;
use crate::network::smb_upgrade::{self, UpgradePass};
use crate::network::{DiscoveryState, discovery_gate, get_discovery_state_value, is_network_enabled};
use crate::volume_registry::get_volume_manager;
use crate::volumes::{SmbMountInfo, smb_mounts};
use cmdr_fs::rt::Runtime;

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
///   from here per run (`smb_upgrade::AdopterTries`).
///
/// `let_go_if_unmounted` is `smb_upgrade::resolve_and_register_smb_volume`'s.
pub fn upgrade_existing_smb_mounts(let_go_if_unmounted: fn(&str), runtime: &Runtime) {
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
    // Only shares this pass hasn't tried yet this run (`smb_upgrade::AdopterTries`):
    // the pass runs on every Servers visit, and re-dialing a share whose try failed
    // costs a dial each time. The pane-open upgrade owns the retries.
    let tries = &smb_upgrade::ADOPTER_TRIES;
    let mounted = os_mounted_smb_shares();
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
        let mounted = os_mounted_smb_shares();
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
                &info,
                &mount_path,
                FallbackNotice::StayQuiet,
                CredentialLookup::SessionOnly,
                let_go_if_unmounted,
            )
            .await;
        }

        // Notify frontend to refresh volume list so indicators update from yellow to green
        crate::volume_broadcast::emit_volumes_changed();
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
fn os_mounted_smb_shares() -> Vec<(String, SmbMountInfo)> {
    let Some(kernel_smb_mounts) = smb_mounts() else {
        log::debug!(target: LOG_TARGET, "The mount table wouldn't answer; no SMB mounts to upgrade this pass");
        return Vec::new();
    };
    let manager = get_volume_manager();
    smb_upgrade::shares_to_adopt(kernel_smb_mounts, |volume_id| {
        manager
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

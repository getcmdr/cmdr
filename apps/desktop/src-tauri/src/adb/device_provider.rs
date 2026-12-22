//! The cached ADB device state and the `DeviceVolumeProvider` built on it.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, RwLock};
use std::time::Duration;

use cmdr_adb::{AdbDevice, AdbDeviceState, AdbEndpoint, AdbVolume};
use cmdr_fs::ignore_poison::RwLockIgnorePoison;
use cmdr_fs::volume::{DeviceReadiness, DeviceUnavailableReason, Volume};

use crate::device_volumes::{DeviceVolumeEntry, DeviceVolumeProvider, ProviderFuture, notify_devices_changed};
use crate::file_system::volume::manager::get_volume_manager;

/// What the app knows about ADB devices without asking the server: the list
/// the tracker last pushed, and the volumes that have been dialed.
#[derive(Default)]
pub(crate) struct AdbDevices {
    /// The device list as `host:track-devices` last delivered it.
    devices: Vec<AdbDevice>,
    /// The connected volumes, by serial.
    volumes: HashMap<String, Arc<AdbVolume>>,
}

static STATE: LazyLock<RwLock<AdbDevices>> = LazyLock::new(|| RwLock::new(AdbDevices::default()));

/// The cached device list.
pub(crate) fn cached_devices() -> Vec<AdbDevice> {
    STATE.read_ignore_poison().devices.clone()
}

/// The connected volume for `serial`, if it has been dialed.
pub(crate) fn connected_volume(serial: &str) -> Option<Arc<AdbVolume>> {
    STATE.read_ignore_poison().volumes.get(serial).cloned()
}

/// What installing a freshly dialed volume came to.
pub(crate) enum Installed {
    /// Registered, and remembered under its serial.
    Registered,
    /// The registry already held a volume under this id and kept it, so nothing
    /// was remembered: the provider only ever names the volume the registry holds.
    KeptIncumbent,
    /// The phone left the cached list while it was being dialed: nothing
    /// registered, nothing remembered.
    DeviceGone,
}

/// Registers a freshly dialed `volume` and remembers the SAME `Arc` under
/// `serial`, but only while the cached list still carries the phone.
///
/// ❗ One write lock covers the look, the registration, and the remembering, and
/// it's the lock [`apply_device_list`] stores a push under. So a push that drops
/// the phone lands either first (this registers nothing) or after (it finds the
/// volume and retires it). ❌ Never look outside the lock: a push in the gap finds
/// nothing to retire, the dial registers a volume for a phone that's gone, and
/// the next plug-in is handed that dead volume without a dial.
///
/// Holding it across `register_if_absent` can't deadlock: the registry takes only
/// its own lock, and an arrival listener must return immediately
/// (`VolumeManager::on_volume_arrival`), so nothing on that path reads this state.
/// `register_if_absent`, never `register`: an ADB device has no OS mount, so
/// nothing else can pre-register its id, and a connect must not retire a volume a
/// pane is using.
pub(crate) fn install_if_listed(serial: &str, volume: Arc<AdbVolume>) -> Installed {
    let mut state = STATE.write_ignore_poison();
    if !state.devices.iter().any(|d| d.serial == serial) {
        return Installed::DeviceGone;
    }
    let volume_id = cmdr_fs::volume::VolumeId::from_unswept(volume.volume_id());
    if !get_volume_manager().register_if_absent(&volume_id, Arc::clone(&volume) as Arc<dyn Volume>) {
        return Installed::KeptIncumbent;
    }
    state.volumes.insert(serial.to_string(), volume);
    Installed::Registered
}

/// Forgets the volume for `serial`, handing it back so the caller can retire it.
pub(crate) fn forget_volume(serial: &str) -> Option<Arc<AdbVolume>> {
    STATE.write_ignore_poison().volumes.remove(serial)
}

/// Stores a tracker push and retires the volume of every serial that left.
///
/// ❗ Synchronous on purpose: it runs inside the tracker's callback, and the
/// registry is sync. A volume that lost its device is told so
/// (`note_device_gone`) and unregistered, which is what retires it.
pub(crate) fn apply_device_list(devices: Vec<AdbDevice>) {
    let gone: Vec<(String, Arc<AdbVolume>)> = {
        let mut state = STATE.write_ignore_poison();
        state.devices = devices;
        let still_here: Vec<&str> = state.devices.iter().map(|d| d.serial.as_str()).collect();
        let gone_serials: Vec<String> = state
            .volumes
            .keys()
            .filter(|serial| !still_here.contains(&serial.as_str()))
            .cloned()
            .collect();
        gone_serials
            .into_iter()
            .filter_map(|serial| state.volumes.remove(&serial).map(|v| (serial, v)))
            .collect()
    };
    for (serial, volume) in gone {
        log::info!(target: "volume", "adb device {serial} left; retiring its volume");
        volume.note_device_gone();
        get_volume_manager().unregister(volume.volume_id());
    }
    notify_devices_changed("adb");
}

/// The `adb://<serial>` root a pane navigates to: the dialed volume's own
/// `root()`, minted in one place so the row and the volume can't disagree.
pub(crate) fn device_path(serial: &str) -> String {
    cmdr_fs::volume::adb_app_root(serial)
}

/// The serial an `adb://<serial>[/…]` path names.
pub(crate) fn serial_of_path(path: &str) -> Option<&str> {
    cmdr_fs::volume::adb_serial_of_path(path)
}

/// How ready a device in `state` is, or `None` for one that has no filesystem
/// to offer and must not become a row at all.
///
/// ❗ `recovery`, `bootloader`, and `sideload` are a phone that isn't running
/// Android, and `Unknown` is a state word this crate can't read: listing either
/// would put a row on screen that can never open. Everything else IS listed,
/// because the states that need the user (the "Allow USB debugging?" tap) are
/// exactly the ones a hidden row would leave silent.
fn readiness_of(state: AdbDeviceState) -> Option<DeviceReadiness> {
    match state {
        AdbDeviceState::Ready => Some(DeviceReadiness::Ready),
        // A TCP device mid-handshake and an RSA handshake in flight both end at
        // the same place the user is looking: the phone's own prompt.
        AdbDeviceState::Unauthorized | AdbDeviceState::Authorizing | AdbDeviceState::Connecting => {
            Some(DeviceReadiness::WaitingForAuthorization)
        }
        AdbDeviceState::Offline => Some(DeviceReadiness::Unavailable {
            reason: DeviceUnavailableReason::Offline,
        }),
        AdbDeviceState::NoPermissions => Some(DeviceReadiness::Unavailable {
            reason: DeviceUnavailableReason::NoPermissions,
        }),
        AdbDeviceState::Recovery | AdbDeviceState::Bootloader | AdbDeviceState::Sideload | AdbDeviceState::Unknown => {
            None
        }
    }
}

/// One entry per device that has a filesystem to offer, dialed or not.
///
/// Pure on purpose: the provider's own state is process-wide, and the mapping
/// is what the cells assert on.
fn entries_for(devices: &[AdbDevice]) -> Vec<DeviceVolumeEntry> {
    devices
        .iter()
        .filter_map(|d| {
            Some(DeviceVolumeEntry {
                id: cmdr_fs::volume::adb_volume_id(&d.serial).into_unswept(),
                name: d.display_name(),
                path: device_path(&d.serial),
                fs_type: "adb",
                mount_is_read_only: false,
                device_readiness: Some(readiness_of(d.state)?),
                usb_speed: None,
                device_serial: Some(d.serial.clone()),
            })
        })
        .collect()
}

/// How long a row waits on a phone it hasn't dialed. `df` answers in a fraction of a
/// second; a phone that doesn't is a row with no figure, and its socket goes with this.
const UNDIALED_SPACE_TIMEOUT: Duration = Duration::from_secs(2);

/// `(total, available)` bytes of a listed, ready phone nobody has dialed. A phone that
/// isn't ready can't answer, so it isn't asked.
async fn undialed_space(serial: &str) -> Option<(u64, u64)> {
    if !cached_devices().iter().any(|d| d.serial == serial && d.is_ready()) {
        return None;
    }
    let endpoint = AdbEndpoint::default_local();
    let asking = cmdr_adb::shell::shared_storage_space(&endpoint, serial);
    let parts = match tokio::time::timeout(UNDIALED_SPACE_TIMEOUT, asking).await {
        Ok(Ok(parts)) => parts?,
        Ok(Err(err)) => {
            log::debug!(target: "volume", "no space figure from undialed adb device {serial}: {err}");
            return None;
        }
        Err(_) => {
            log::debug!(target: "volume", "undialed adb device {serial} didn't answer for space in time");
            return None;
        }
    };
    Some((parts.total_bytes, parts.available_bytes))
}

/// ADB's answer to `device_volumes::DeviceVolumeProvider`.
pub(crate) struct AdbDeviceProvider;

impl DeviceVolumeProvider for AdbDeviceProvider {
    fn id(&self) -> &'static str {
        "adb"
    }

    /// One entry per device with a filesystem to offer, dialed or not and
    /// whatever it is waiting for: a device with no volume yet is listed so the
    /// user can click it, and the pane that opens it dials it
    /// (`src/lib/file-explorer/pane/connect/device-connect.svelte.ts`). [`readiness_of`]
    /// says which states are listed.
    ///
    /// Follow-up: an " (ADB)" suffix when an MTP entry shares the name.
    fn entries(&self) -> ProviderFuture<'_, Vec<DeviceVolumeEntry>> {
        Box::pin(async { entries_for(&cached_devices()) })
    }

    fn owns_volume_id<'a>(&'a self, volume_id: &'a str) -> ProviderFuture<'a, bool> {
        Box::pin(async move {
            cached_devices()
                .iter()
                .any(|d| cmdr_fs::volume::adb_volume_id(&d.serial).into_unswept() == volume_id)
        })
    }

    /// The phone's figure (its shared storage, like MTP's per-storage figure) for
    /// any path on it. A phone no pane has dialed answers too, through one `df` that
    /// dials nothing (only the pane dials): the switcher's row asks before anyone
    /// opens it. `None` for a phone that isn't ready. The pane's indicator and the
    /// poller read this, so ❌ don't make it per path: two panes on one phone would
    /// flip the shared, volume-keyed readout.
    fn space_for_path<'a>(&'a self, path: &'a str) -> ProviderFuture<'a, Option<(u64, u64)>> {
        Box::pin(async move {
            let serial = serial_of_path(path)?;
            if let Some(volume) = connected_volume(serial) {
                let space = volume.get_space_info().await.ok()?;
                return Some((space.total_bytes()?, space.available_bytes()?));
            }
            undialed_space(serial).await
        })
    }

    /// Retires the volume. ❗ Nothing is detached: `adb` has no per-client
    /// detach, so the device stays in the server's list and is listed again on
    /// the next `volumes-changed`.
    fn eject<'a>(&'a self, volume_id: &'a str) -> ProviderFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let serial = cached_devices()
                .into_iter()
                .find(|d| cmdr_fs::volume::adb_volume_id(&d.serial).into_unswept() == volume_id)
                .map(|d| d.serial)
                .ok_or_else(|| format!("no adb device owns volume {volume_id}"))?;
            forget_volume(&serial);
            // ❗ Whether or not the provider remembered one: a volume the registry
            // holds that nothing unregisters keeps answering for a phone the user
            // let go of.
            get_volume_manager().unregister(volume_id);
            notify_devices_changed("adb");
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(serial: &str, state: AdbDeviceState) -> AdbDevice {
        AdbDevice {
            serial: serial.to_string(),
            state,
            product: None,
            model: None,
            device: None,
            transport_id: None,
        }
    }

    #[test]
    fn a_ready_device_is_listed_ready() {
        let entries = entries_for(&[device("R58M1", AdbDeviceState::Ready)]);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].device_readiness, Some(DeviceReadiness::Ready));
        assert_eq!(entries[0].path, "adb://R58M1");
        assert_eq!(entries[0].id, cmdr_fs::volume::adb_volume_id("R58M1").into_unswept());
    }

    #[test]
    fn a_phone_still_owing_its_allow_tap_is_listed_and_waiting() {
        for state in [
            AdbDeviceState::Unauthorized,
            AdbDeviceState::Authorizing,
            AdbDeviceState::Connecting,
        ] {
            let entries = entries_for(&[device("R58M1", state)]);
            assert_eq!(
                entries.first().map(|e| e.device_readiness),
                Some(Some(DeviceReadiness::WaitingForAuthorization)),
                "{state:?} is the moment the user has to act, so the row has to be there"
            );
        }
    }

    #[test]
    fn a_device_the_daemon_cant_use_is_listed_with_its_reason() {
        let offline = entries_for(&[device("R58M1", AdbDeviceState::Offline)]);
        assert_eq!(
            offline.first().map(|e| e.device_readiness),
            Some(Some(DeviceReadiness::Unavailable {
                reason: DeviceUnavailableReason::Offline
            }))
        );
        let no_permissions = entries_for(&[device("R58M1", AdbDeviceState::NoPermissions)]);
        assert_eq!(
            no_permissions.first().map(|e| e.device_readiness),
            Some(Some(DeviceReadiness::Unavailable {
                reason: DeviceUnavailableReason::NoPermissions
            }))
        );
    }

    #[test]
    fn a_phone_that_is_not_running_android_is_not_a_row() {
        for state in [
            AdbDeviceState::Recovery,
            AdbDeviceState::Bootloader,
            AdbDeviceState::Sideload,
            AdbDeviceState::Unknown,
        ] {
            assert!(
                entries_for(&[device("R58M1", state)]).is_empty(),
                "{state:?} has no filesystem to offer, so it must not become a row"
            );
        }
    }

    /// ❗ Eject retires whatever the registry holds under the phone's id, even a
    /// volume the provider never remembered: a registered volume nothing can
    /// unregister keeps answering for a phone the user let go of.
    #[tokio::test]
    async fn eject_unregisters_a_registered_volume_the_provider_does_not_remember() {
        const SERIAL: &str = "R58M-Unremembered-Eject";
        let id = cmdr_fs::volume::adb_volume_id(SERIAL).into_unswept();
        apply_device_list(vec![device(SERIAL, AdbDeviceState::Ready)]);
        let phone: Arc<dyn Volume> = Arc::new(cmdr_fs::volume::InMemoryVolume::new("Phone"));
        assert!(
            get_volume_manager().register_if_absent(&cmdr_fs::testing::test_volume_id(&id), phone),
            "precondition: registered"
        );
        assert!(connected_volume(SERIAL).is_none(), "precondition: not remembered");

        AdbDeviceProvider.eject(&id).await.expect("the listed phone ejects");

        assert!(
            get_volume_manager().get(&id).is_none(),
            "the registry no longer holds a volume for the ejected phone"
        );
        apply_device_list(Vec::new());
    }

    /// Points `AdbEndpoint::default_local`, which the provider asks through, at `fake`.
    fn aim_at(fake: &cmdr_adb::testing::FakeAdbServer) {
        // SAFETY: `std::env::set_var` is unsound only under concurrent env access. Each nextest
        // test runs in its own process, and this runs on the test's one thread before anything
        // in it reads the variable.
        unsafe {
            std::env::set_var("ANDROID_ADB_SERVER_PORT", fake.addr().port().to_string());
        }
    }

    /// ❗ A row's figure on a phone no pane opened. Asking must not dial: only the pane dials, or
    /// a look at the list would register a volume for every plugged-in phone.
    #[tokio::test]
    async fn a_ready_phone_nobody_dialed_answers_its_space_without_being_dialed() {
        const SERIAL: &str = "R58M-Undialed-Space";
        let fake = crate::adb::test_support::a_fake_phone(SERIAL).await;
        aim_at(&fake);

        let space = AdbDeviceProvider.space_for_path(&device_path(SERIAL)).await;

        let (total, available) = space.expect("a ready phone has a figure before anyone opens it");
        assert!(
            total > 0 && available <= total,
            "got {total} total, {available} available"
        );
        assert!(connected_volume(SERIAL).is_none(), "the figure dialed nothing");
        assert!(
            get_volume_manager()
                .get(&cmdr_fs::volume::adb_volume_id(SERIAL).into_unswept())
                .is_none(),
            "the figure registered nothing"
        );
        apply_device_list(Vec::new());
    }

    /// A phone still owing its Allow tap can't answer, and asking it anyway only costs a socket.
    #[tokio::test]
    async fn a_phone_that_is_not_ready_has_no_space_to_ask_about() {
        const SERIAL: &str = "R58M-Waiting-Space";
        let fake = crate::adb::test_support::a_fake_phone(SERIAL).await;
        aim_at(&fake);
        apply_device_list(vec![device(SERIAL, AdbDeviceState::Unauthorized)]);

        assert_eq!(AdbDeviceProvider.space_for_path(&device_path(SERIAL)).await, None);
        apply_device_list(Vec::new());
    }

    /// A phone that left has no figure, though the server behind it would still answer.
    #[tokio::test]
    async fn a_phone_not_in_the_list_has_no_space_to_ask_about() {
        const SERIAL: &str = "R58M-Gone-Space";
        let fake = crate::adb::test_support::a_fake_phone(SERIAL).await;
        aim_at(&fake);
        apply_device_list(Vec::new());

        assert_eq!(AdbDeviceProvider.space_for_path(&device_path(SERIAL)).await, None);
    }

    #[test]
    fn serial_of_path_reads_the_host_segment_only() {
        assert_eq!(serial_of_path("adb://ZY22ABC"), Some("ZY22ABC"));
        assert_eq!(serial_of_path("adb://ZY22ABC/sdcard/DCIM"), Some("ZY22ABC"));
        assert_eq!(serial_of_path("adb://"), None);
        assert_eq!(serial_of_path("mtp://dev/1"), None);
    }
}

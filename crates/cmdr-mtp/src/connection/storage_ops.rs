//! One storage area of a connected device: it arrives late, it's removed, its cached handle is
//! dropped, or somebody asks how much room is left.

use super::connect::probe_write_capability;
use super::events::MtpDeviceEvent;
use super::{MtpConnectionManager, acquire_device_lock};
use crate::types::MtpStorageInfo;
use cmdr_fs::ignore_poison::RwLockIgnorePoison;
use cmdr_fs::log_private::LogPrivate;
use log::{debug, info, warn};

impl MtpConnectionManager {
    /// Handles a StoreAdded event: queries the new storage, registers its volume,
    /// and broadcasts the change so the frontend picks it up.
    pub(crate) async fn handle_storage_added(&self, device_id: &str, storage_id: u32) {
        let device_arc = {
            let devices = self.devices.lock().await;
            match devices.get(device_id) {
                Some(entry) => {
                    // Skip if we already know about this storage (duplicate event)
                    if entry.storages.iter().any(|s| s.id == storage_id) {
                        debug!(
                            target: "cmdr_mtp::connection",
                            "handle_storage_added: storage {} already registered for {}",
                            storage_id, device_id
                        );
                        return;
                    }
                    entry.device.clone()
                }
                None => {
                    warn!(target: "cmdr_mtp::connection", "handle_storage_added: device {} not in registry", device_id);
                    return;
                }
            }
        };

        // Query the new storage from the device
        let device = match acquire_device_lock(&device_arc, device_id, "handle_storage_added").await {
            Ok(d) => d,
            Err(e) => {
                warn!(target: "cmdr_mtp::connection", "handle_storage_added: failed to acquire lock: {:?}", e);
                return;
            }
        };

        let mtp_storage_id = mtp_rs::StorageId(u64::from(storage_id));
        let storage = match device.storage(mtp_storage_id).await {
            Ok(s) => s,
            Err(e) => {
                warn!(target: "cmdr_mtp::connection", "handle_storage_added: failed to query storage {}: {:?}", storage_id, e);
                return;
            }
        };

        let info = storage.info();
        let caps = device.capabilities();
        let device_supports_write = caps.can_upload;
        let storage_reports_read_only = !info.is_writable;

        let is_read_only = if !device_supports_write || storage_reports_read_only {
            true
        } else {
            let probe_ok = probe_write_capability(&storage, &info.description).await;
            if !probe_ok {
                info!(
                    target: "cmdr_mtp::connection",
                    "Storage '{}' claims write support but probe failed - marking read-only",
                    info.description
                );
            }
            !probe_ok
        };

        let storage_info = MtpStorageInfo {
            id: storage_id,
            name: info.description.clone(),
            total_bytes: info.total_capacity,
            available_bytes: info.free_space,
            storage_type: Some(format!("{:?}", info.storage_type)),
            is_read_only,
        };
        self.note_saves(device_id, &storage_info, caps);

        info!(
            target: "cmdr_mtp::connection",
            "Registering late-arriving storage '{}' (id={}) for device {}",
            LogPrivate::volume(&storage_info.name),
            storage_id,
            device_id
        );

        // Release device lock before updating registry
        drop(device);

        // Attach the volume
        self.attach_storage_volume(device_id, storage_id, &storage_info.name);

        // Update the DeviceEntry's storage list
        {
            let mut devices = self.devices.lock().await;
            if let Some(entry) = devices.get_mut(device_id) {
                entry.storages.push(storage_info.clone());
            }
        }

        // Report the new storage. An empty `device_name` is what marks this as an
        // addition to a device that is already up rather than a fresh connect.
        self.events.device_event(MtpDeviceEvent::Connected {
            device_id: device_id.to_string(),
            device_name: String::new(),
            storages: vec![storage_info],
        });
    }

    /// Drops the cached `mtp_rs::Storage` handle(s) for a device so the next
    /// bounded read re-resolves them: `Some(id)` for one storage, `None` for all
    /// of them.
    ///
    /// Call this whenever the device says its storage picture moved
    /// (`StorageInfoChanged`, `StoreRemoved`). A disconnect needs no call — the
    /// whole `DeviceEntry`, cache included, is removed from the registry.
    pub(crate) async fn invalidate_storage_cache(&self, device_id: &str, storage_id: Option<u32>) {
        let devices = self.devices.lock().await;
        if let Some(entry) = devices.get(device_id)
            && let Ok(mut cache) = entry.storage_cache.write()
        {
            match storage_id {
                Some(id) => {
                    cache.remove(&id);
                }
                None => cache.clear(),
            }
            debug!(target: "cmdr_mtp::connection", "Invalidated MTP storage cache for {device_id} (storage={storage_id:?})");
        }
    }

    /// Handles a StoreRemoved event: unregisters the volume and broadcasts the change.
    pub(crate) async fn handle_storage_removed(&self, device_id: &str, storage_id: u32) {
        // Remove from DeviceEntry
        {
            let mut devices = self.devices.lock().await;
            if let Some(entry) = devices.get_mut(device_id) {
                entry.storages.retain(|s| s.id != storage_id);
                if let Ok(mut cache) = entry.storage_cache.write() {
                    cache.remove(&storage_id);
                }
            }
        }

        // Detach the volume
        self.detach_storage_volume(device_id, storage_id);
        info!(target: "cmdr_mtp::connection", "MTP storage {storage_id} removed from {device_id}");

        // Report it; detaching the volume above is what takes its row off the list.
        self.events.device_event(MtpDeviceEvent::StorageRemoved {
            device_id: device_id.to_string(),
            storage_id,
        });
    }

    /// Whether a file on this storage can be replaced without ever being missing or half there:
    /// uploaded under another name, the original renamed aside, the new one renamed onto its name,
    /// the aside deleted. That takes a writable storage and a device that renames and deletes, which
    /// a phone does and many cameras don't.
    pub(crate) fn takes_saves(&self, device_id: &str, storage_id: u32) -> bool {
        let saves = self.takes_saves.read_ignore_poison();
        saves.contains(&(device_id.to_string(), storage_id))
    }

    /// Notes what [`takes_saves`](Self::takes_saves) answers for `storage`. ❗ Before its volume is
    /// attached, since attaching publishes what the volume can do.
    pub(super) fn note_saves(&self, device_id: &str, storage: &MtpStorageInfo, caps: &mtp_rs::Capabilities) {
        let key = (device_id.to_string(), storage.id);
        let mut saves = self.takes_saves.write_ignore_poison();
        if !storage.is_read_only && caps.can_upload && caps.can_rename && caps.can_delete {
            saves.insert(key);
        } else {
            saves.remove(&key);
        }
    }

    /// Queries live storage space from the device and updates the cache.
    ///
    /// Returns `(total_bytes, available_bytes)` freshly read from the device,
    /// or `None` if the device/storage is not found or the query fails.
    pub async fn get_live_storage_space(&self, device_id: &str, storage_id: u32) -> Option<(u64, u64)> {
        let device_arc = {
            let devices = self.devices.lock().await;
            devices.get(device_id)?.device.clone()
        };

        let device = match acquire_device_lock(&device_arc, device_id, "get_live_storage_space").await {
            Ok(d) => d,
            Err(e) => {
                warn!(target: "cmdr_mtp::connection", "get_live_storage_space: failed to acquire lock: {:?}", e);
                return None;
            }
        };

        let mtp_storage_id = mtp_rs::StorageId(u64::from(storage_id));
        let storage = match device.storage(mtp_storage_id).await {
            Ok(s) => s,
            Err(e) => {
                warn!(
                    target: "cmdr_mtp::connection",
                    "get_live_storage_space: failed to query storage {}: {:?}",
                    storage_id, e
                );
                return None;
            }
        };
        let info = storage.info();
        let total = info.total_capacity;
        let available = info.free_space;

        // Release the device lock before updating the cache
        drop(device);

        // Update cache so other consumers (e.g. volume breadcrumb) see fresh data too
        {
            let mut devices = self.devices.lock().await;
            if let Some(entry) = devices.get_mut(device_id)
                && let Some(cached) = entry.storages.iter_mut().find(|s| s.id == storage_id)
            {
                cached.total_bytes = total;
                cached.available_bytes = available;
            }
        }

        Some((total, available))
    }
}

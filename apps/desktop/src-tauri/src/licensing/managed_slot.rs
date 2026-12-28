//! What Cmdr remembers about the managed license in `license.json`, under one key of its own. ❗
//! The person's own verdict, validation time, clock guard, and reminder keys are never touched, so
//! their license comes back exactly as it was when the organization's goes.
//!
//! Written only by `managed_activation.rs`, one round at a time; everyone else reads.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Runtime};

use crate::licensing::key_storage::{self, save_license_file};
use crate::licensing::managed_key::KeyBinding;
use crate::licensing::offline_policy::CachedLicenseStatus;

const STORE_KEY: &str = "managed_license";

/// The managed license's memory. No secret: the binding is a hash.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ManagedRecord {
    /// [`KeyBinding`] of the value this is about.
    binding: String,
    /// Seeded as active when the key verified, then the server's last signed verdict.
    pub verdict: CachedLicenseStatus,
    /// When the server last answered. `None`: never.
    pub validated_at: Option<u64>,
    /// The clock guard of a time-limited managed license, its own for the reason above.
    pub clock_high_water: u64,
    /// The secret store holds the full key this short code stood for.
    pub exchanged: bool,
}

impl ManagedRecord {
    pub(super) fn new(binding: &KeyBinding, verdict: CachedLicenseStatus, now: u64, exchanged: bool) -> Self {
        Self {
            binding: binding.as_str().to_string(),
            verdict,
            validated_at: None,
            clock_high_water: now,
            exchanged,
        }
    }
}

fn read_any<R: Runtime>(app: &AppHandle<R>) -> Option<ManagedRecord> {
    let store = key_storage::license_store(app).ok()?;
    serde_json::from_value(store.get(STORE_KEY)?).ok()
}

/// The record about `binding`, never one about another key.
pub(super) fn read<R: Runtime>(app: &AppHandle<R>, binding: &KeyBinding) -> Option<ManagedRecord> {
    read_any(app).filter(|record| record.binding == binding.as_str())
}

pub(super) fn write<R: Runtime>(app: &AppHandle<R>, record: &ManagedRecord) {
    if let Ok(store) = key_storage::license_store(app) {
        store.set(STORE_KEY, serde_json::json!(record));
        save_license_file(&store);
    }
}

/// Drops the record unless it's about `keep`, and returns the dropped one.
pub(super) fn drop_unless<R: Runtime>(app: &AppHandle<R>, keep: Option<&KeyBinding>) -> Option<ManagedRecord> {
    let record = read_any(app)?;
    if keep.is_some_and(|keep| record.binding == keep.as_str()) {
        return None;
    }
    if let Ok(store) = key_storage::license_store(app) {
        store.delete(STORE_KEY);
        save_license_file(&store);
    }
    Some(record)
}

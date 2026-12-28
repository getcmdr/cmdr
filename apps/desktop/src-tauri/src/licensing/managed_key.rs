//! The license key the organization manages (`LicenseKey`, read by
//! `managed_policy/provisioning.rs`): what it is right now, verified, and bound to the exact value
//! it came from. A full key answers here and now, offline; a short code waits until
//! `managed_activation.rs` has the full key it stands for.
//!
//! ❗ [`current`] is on the status path, `setup()` included: no network, no secret store.

use std::sync::Mutex;

use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager, Runtime, State};
use tokio::sync::Notify;

use crate::ignore_poison::IgnorePoison;
use crate::licensing::license_key::LicenseInfo;
use crate::licensing::validation_client::is_short_code;
use crate::licensing::verification::validate_license_key;
use crate::managed_policy::{ManagedLicenseKey, ProvisionedLicense, managed_license};

/// Names one managed value without holding it. Everything Cmdr remembers about a managed license
/// (its verdict, the key a short code stood for) carries the binding, so a changed value never
/// inherits what was true of the old one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct KeyBinding(String);

impl KeyBinding {
    fn of(license: &ProvisionedLicense) -> Self {
        let bytes = match license {
            // A short code works in either case, so it's one value in either case.
            ProvisionedLicense::Key(key) if is_short_code(key.expose()) => key.expose().to_uppercase(),
            ProvisionedLicense::Key(key) => key.expose().to_string(),
            ProvisionedLicense::Unreadable => String::new(),
        };
        let digest = Sha256::digest(bytes.as_bytes());
        Self(digest.iter().map(|byte| format!("{byte:02x}")).collect())
    }

    pub(super) fn as_str(&self) -> &str {
        &self.0
    }
}

/// The managed license as it stands.
#[derive(Clone)]
pub(super) struct ManagedKey {
    pub binding: KeyBinding,
    pub state: KeyState,
}

#[derive(Clone)]
pub(super) enum KeyState {
    /// A short code whose full key Cmdr doesn't have yet.
    ShortCode(ManagedLicenseKey),
    /// Not a license this build can use: unreadable, badly signed, or a code the server doesn't know.
    Refused,
    Verified(ManagedLicense),
}

/// A managed key that verified.
#[derive(Clone)]
pub(super) struct ManagedLicense {
    /// For everyone who shows the license, windows included, so ❗ it holds no email, no short code,
    /// and no transaction id: none of them is the person's.
    pub info: LicenseInfo,
    /// What `/validate` is asked about.
    pub transaction_id: String,
}

/// What the app keeps of the managed key while it runs, as Tauri state.
#[derive(Default)]
pub(super) struct Memory {
    /// What the last value came to, so a status check doesn't verify a signature each time, and what
    /// an exchanged short code came to, which only the activation knows.
    settled: Mutex<Option<ManagedKey>>,
    /// Wakes the activation loop. A wake that comes while a round runs is kept for right after it.
    pub key_changed: Notify,
}

/// The app's [`Memory`], put in place by whoever asks first: the menu asks before the loop starts.
pub(super) fn memory<R: Runtime>(app: &AppHandle<R>) -> State<'_, Memory> {
    if app.try_state::<Memory>().is_none() {
        // `false` means another thread was first, and its memory is the one to use.
        let _ = app.manage(Memory::default());
    }
    app.state::<Memory>()
}

/// The managed license in force, or `None` when the person's own counts.
pub(super) fn current<R: Runtime>(app: &AppHandle<R>) -> Option<ManagedKey> {
    let license = managed_license()?;
    let binding = KeyBinding::of(&license);
    if let Some(settled) = memory(app).settled.lock_ignore_poison().as_ref()
        && settled.binding == binding
    {
        return Some(settled.clone());
    }
    let state = match license {
        ProvisionedLicense::Unreadable => KeyState::Refused,
        ProvisionedLicense::Key(key) if is_short_code(key.expose()) => {
            return Some(ManagedKey {
                binding,
                state: KeyState::ShortCode(key),
            });
        }
        ProvisionedLicense::Key(key) => verify(key.expose()),
    };
    let key = ManagedKey { binding, state };
    settle(app, key.clone());
    Some(key)
}

/// Whether the organization manages the license, whatever its key is worth.
pub(super) fn is_managed() -> bool {
    managed_license().is_some()
}

/// Whether `binding` is still the value in force. ❗ Asked after every wait: an answer about a key
/// that's gone or changed is dropped.
pub(super) fn is_current(binding: &KeyBinding) -> bool {
    managed_license().is_some_and(|license| KeyBinding::of(&license) == *binding)
}

/// Remembers what a value came to. Harmless for a value that's gone, since [`current`] compares the
/// binding first.
pub(super) fn settle<R: Runtime>(app: &AppHandle<R>, key: ManagedKey) {
    *memory(app).settled.lock_ignore_poison() = Some(key);
}

/// Checks a full key's signature. ❌ The log line names why, never the key.
pub(super) fn verify(full_key: &str) -> KeyState {
    match validate_license_key(full_key) {
        Ok(data) => KeyState::Verified(ManagedLicense {
            info: LicenseInfo {
                email: String::new(),
                transaction_id: String::new(),
                issued_at: data.issued_at,
                organization_name: data.organization_name,
                license_type: data.license_type,
                short_code: None,
                expires_at: data.expires_at,
            },
            transaction_id: data.transaction_id,
        }),
        Err(e) => {
            log::warn!("The license key the organization manages doesn't work: {e}");
            KeyState::Refused
        }
    }
}

#[cfg(all(test, debug_assertions))]
impl KeyBinding {
    pub(super) fn for_test(text: &str) -> Self {
        Self(text.to_string())
    }
}

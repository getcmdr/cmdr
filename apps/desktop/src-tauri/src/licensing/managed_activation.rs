//! Activates the organization's license key in the background: exchanges a short code, asks the
//! server for its verdict, and tries again later when it can't be reached. Never blocks the start,
//! never opens a dialog; Settings > License is where it shows.
//!
//! One loop per process, so one writer for the managed slot. It wakes when the key changes
//! (`policy_effects.rs`), when a retry is due, and at least daily.

use std::time::Duration;

use rand::RngExt;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Runtime};
use tauri_specta::Event;

use crate::licensing::app_status::{current_timestamp, refresh_window_title};
use crate::licensing::key_storage::{self, ExchangedKey};
use crate::licensing::managed_key::{self, KeyBinding, KeyState, ManagedKey, ManagedLicense};
use crate::licensing::managed_slot::{self, ManagedRecord};
use crate::licensing::offline_policy::{self, CachedLicenseStatus};
use crate::licensing::string_to_license_type;
use crate::licensing::validation_client::{ValidationOutcome, activate_short_code, validate_with_server};
use crate::licensing::verification::{LicenseActivationError, SignedValidationAnswer};
use crate::managed_policy::ManagedLicenseKey;

const DAY_SECS: u64 = 24 * 60 * 60;

/// How often the server is asked about a license it answered for, like the person's own. A public
/// promise (`apps/website/src/lib/trust.ts`), so a refused one gets no shorter term either.
const RECHECK_SECS: u64 = 7 * DAY_SECS;

/// The longest the loop sleeps, which also keeps a dated license's clock guard moving.
const LONGEST_WAIT: Duration = Duration::from_secs(DAY_SECS);

const FIRST_RETRY: Duration = Duration::from_secs(60);
const LONGEST_RETRY: Duration = Duration::from_secs(30 * 60);

/// The managed license came, went, or changed what it's worth. Carries nothing: a window asks for
/// the status again.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, specta::Type, Event)]
#[serde(rename_all = "camelCase")]
pub struct ManagedLicenseChanged {}

/// Starts the loop. From `setup()`, which it never holds up.
pub fn start_managed_activation<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(any(debug_assertions, feature = "playwright-e2e"))]
    if std::env::var("CMDR_MOCK_LICENSE").is_ok() {
        return;
    }
    tauri::async_runtime::spawn(run(app.clone()));
}

/// The effect of a changed `LicenseKey` (`policy_effects.rs`): everything that shows the license
/// follows at once, and the loop takes the new key up.
pub fn on_managed_key_changed<R: Runtime>(app: &AppHandle<R>) {
    announce(app);
    managed_key::memory(app).key_changed.notify_one();
}

fn announce<R: Runtime>(app: &AppHandle<R>) {
    refresh_window_title(app);
    if let Err(e) = (ManagedLicenseChanged {}).emit(app) {
        log::warn!("Couldn't tell the windows about the managed license: {e}");
    }
}

/// What a round leaves to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// Nothing, until the key changes.
    WhenKeyChanges,
    /// The key changed meanwhile, and the round's answer was dropped.
    StartOver,
    /// The server gave no answer that counts.
    Retry,
    /// All good until then.
    In(Duration),
}

async fn run<R: Runtime>(app: AppHandle<R>) {
    let memory = managed_key::memory(&app);
    let mut failures = 0;
    loop {
        let next = round(&app).await;
        failures = if next == Next::Retry { failures + 1 } else { 0 };
        let wait = match next {
            Next::StartOver => continue,
            Next::WhenKeyChanges => None,
            Next::Retry => Some(retry_delay(failures, rand::rng().random_range(0.0..0.25))),
            Next::In(wait) => Some(wait),
        };
        tokio::select! {
            () = memory.key_changed.notified() => failures = 0,
            () = sleep_or_wait_forever(wait) => {}
        }
    }
}

async fn sleep_or_wait_forever(wait: Option<Duration>) {
    match wait {
        Some(wait) => tokio::time::sleep(wait).await,
        None => std::future::pending().await,
    }
}

/// Doubles from a minute to half an hour. `spread` (a share of the delay) keeps a fleet that got
/// the same profile at the same moment from asking in step.
fn retry_delay(failures: u32, spread: f64) -> Duration {
    let doublings = failures.saturating_sub(1).min(16);
    FIRST_RETRY
        .saturating_mul(1 << doublings)
        .min(LONGEST_RETRY)
        .mul_f64(1.0 + spread)
}

/// Brings the managed license up to date once, and says when to look again.
async fn round<R: Runtime>(app: &AppHandle<R>) -> Next {
    let Some(key) = managed_key::current(app) else {
        forget_all_but(app, None).await;
        return Next::WhenKeyChanges;
    };
    forget_all_but(app, Some(&key.binding)).await;

    let (license, exchanged) = match key.state {
        KeyState::Verified(license) => {
            // A short code exchanged earlier in this session is verified too; its record knows.
            let exchanged = managed_slot::read(app, &key.binding).is_some_and(|record| record.exchanged);
            (license, exchanged)
        }
        KeyState::Refused => return Next::WhenKeyChanges,
        KeyState::ShortCode(code) => match exchange(&key.binding, &code).await {
            Ok((KeyState::Verified(license), stored)) => {
                managed_key::settle(
                    app,
                    ManagedKey {
                        binding: key.binding.clone(),
                        state: KeyState::Verified(license.clone()),
                    },
                );
                (license, stored)
            }
            Ok(_) => {
                managed_key::settle(
                    app,
                    ManagedKey {
                        binding: key.binding,
                        state: KeyState::Refused,
                    },
                );
                announce(app);
                return Next::WhenKeyChanges;
            }
            Err(next) => return next,
        },
    };

    let mut record = remember(app, &key.binding, &license, exchanged);
    announce(app);
    if let Some(wait) = until_due(&record, current_timestamp()) {
        return Next::In(wait);
    }
    match validate_with_server(&license.transaction_id).await {
        ValidationOutcome::Success(answer) => {
            if !managed_key::is_current(&key.binding) {
                return Next::StartOver;
            }
            take_verdict(&mut record, answer);
            managed_slot::write(app, &record);
            announce(app);
            Next::In(until_due(&record, current_timestamp()).unwrap_or(LONGEST_WAIT))
        }
        // `validation_client` logged why. ❗ None of these changes the verdict: an unreachable server
        // never downgrades a license.
        ValidationOutcome::NetworkError | ValidationOutcome::UpstreamError | ValidationOutcome::Unverified => {
            Next::Retry
        }
    }
}

/// Drops what Cmdr remembers about any other managed key, the exchanged one in the secret store
/// included: what the organization takes back goes.
async fn forget_all_but<R: Runtime>(app: &AppHandle<R>, keep: Option<&KeyBinding>) {
    if managed_slot::drop_unless(app, keep).is_some_and(|record| record.exchanged) {
        on_blocking_thread(|| key_storage::clear_exchanged(crate::secrets::store())).await;
    }
}

/// The full key a short code stands for: from the secret store when it was exchanged before, else
/// from the server. Says whether the secret store holds it now. `Err` is why there's none yet.
async fn exchange(binding: &KeyBinding, code: &ManagedLicenseKey) -> Result<(KeyState, bool), Next> {
    let bound_to = binding.as_str().to_string();
    let stored = on_blocking_thread(move || key_storage::load_exchanged(crate::secrets::store(), &bound_to)).await;
    if !managed_key::is_current(binding) {
        return Err(Next::StartOver);
    }
    if let Some(full_key) = stored.flatten()
        && let verified @ KeyState::Verified(_) = managed_key::verify(&full_key)
    {
        return Ok((verified, true));
    }

    let answer = activate_short_code(code.expose()).await;
    if !managed_key::is_current(binding) {
        return Err(Next::StartOver);
    }
    let full_key = match answer {
        Ok(full_key) => full_key,
        Err(e) if is_refusal(&e) => {
            log::warn!("The license server doesn't know the short code the organization manages");
            return Ok((KeyState::Refused, false));
        }
        // ❌ Never the detail: a garbled answer's parse message can quote the key in it.
        Err(_) => {
            log::info!("Couldn't exchange the managed short code yet, so trying again later");
            return Err(Next::Retry);
        }
    };
    let verified = managed_key::verify(&full_key);
    if matches!(verified, KeyState::Refused) {
        return Ok((verified, false));
    }
    let entry = ExchangedKey {
        binding: binding.as_str().to_string(),
        license_key: full_key,
    };
    let stored = on_blocking_thread(move || key_storage::save_exchanged(crate::secrets::store(), &entry)).await;
    let is_stored = match stored {
        Some(Ok(())) => true,
        // The license works for this session, and the next launch exchanges the code again.
        Some(Err(e)) => {
            log::warn!("Couldn't keep the managed license in the secret store: {e}");
            false
        }
        None => false,
    };
    Ok((verified, is_stored))
}

/// Whether the server knows the answer and it's no, as against not having answered. It has no "out
/// of activations" answer: any status it might add for one lands in the retry, which costs a request
/// every half hour and leaves Settings saying it's waiting.
fn is_refusal(error: &LicenseActivationError) -> bool {
    matches!(
        error,
        LicenseActivationError::ShortCodeNotFound | LicenseActivationError::InvalidFormat
    )
}

/// The record for this key, made on the first sight of it, with its clock guard moved up.
fn remember<R: Runtime>(
    app: &AppHandle<R>,
    binding: &KeyBinding,
    license: &ManagedLicense,
    exchanged: bool,
) -> ManagedRecord {
    let now = current_timestamp();
    let info = &license.info;
    let mut record = managed_slot::read(app, binding).unwrap_or_else(|| {
        let seed = CachedLicenseStatus {
            status: "active".to_string(),
            license_type: info.license_type.as_deref().and_then(string_to_license_type),
            organization_name: info.organization_name.clone(),
            expires_at: info.expires_at.clone(),
            cached_at: now,
        };
        ManagedRecord::new(binding, seed, now, exchanged)
    });
    record.exchanged = exchanged;
    record.clock_high_water = record.clock_high_water.max(now);
    managed_slot::write(app, &record);
    record
}

fn take_verdict(record: &mut ManagedRecord, answer: SignedValidationAnswer) {
    let now = current_timestamp();
    record.verdict = CachedLicenseStatus {
        status: answer.status,
        license_type: answer.license_type.as_deref().and_then(string_to_license_type),
        organization_name: answer.organization_name,
        expires_at: answer.expires_at,
        cached_at: now,
    };
    record.validated_at = Some(now);
    // The server's clock is the truth, which also corrects one that ran ahead.
    if let Some(server_now) = offline_policy::parse_timestamp(&answer.signed_at) {
        record.clock_high_water = server_now;
    }
}

/// How long until the server is asked again. `None`: now.
fn until_due(record: &ManagedRecord, now: u64) -> Option<Duration> {
    let left = RECHECK_SECS.saturating_sub(now.saturating_sub(record.validated_at?));
    (left > 0).then(|| Duration::from_secs(left).min(LONGEST_WAIT))
}

/// Runs a secret-store call off the async threads, since it can raise a consent dialog. `None`: it
/// panicked, which is logged.
async fn on_blocking_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    match tauri::async_runtime::spawn_blocking(work).await {
        Ok(done) => Some(done),
        Err(e) => {
            log::warn!("A secret store call for the managed license stopped: {e}");
            None
        }
    }
}

#[cfg(all(test, debug_assertions))]
#[path = "managed_activation_test.rs"]
mod tests;
